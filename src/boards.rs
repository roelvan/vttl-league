//! Scoreboards (Flippr / ESP32) over MQTT.
//!
//! Each club registers its boards (device id + alias). A captain links a board to one game of a
//! match with "Naar scorebord": the server sends the player names to the board (config topic),
//! starts a new board match with the away player serving (command topic)
//! and stores the link. Updates (`tabletennis/{device}/{boardMatch}/update`) count only for a
//! linked device; the first update after the link fixes the board's own match id, and updates
//! for any other board match are ignored. When the board match is finished, the server writes
//! the set scores into the match (the server then uploads it). For a short undo window after
//! the end (`UNDO_WINDOW_MS`), an undo on the board still opens the game again and a new end
//! writes the corrected set scores (see `effect`); after that window, or after a manual edit or
//! unlink, the server stops listening to the board for that game.
//! The last state of a linked board is also in the database, so a restart of the server keeps it.
//! Player 1 on the board = home side.

use crate::api::ApiError;
use crate::app::App;
use crate::auth::User;
use crate::db::{self, Db};
use crate::rules::{self, Slot, Won};
use crate::scoreboard::{self, MatchState, Timeout};
use crate::sheets::{Applied, Op};
use axum::Json;
use axum::http::StatusCode;
use axum::extract::{Query, State};
use rumqttc::v5::mqttbytes::QoS;
use rumqttc::v5::mqttbytes::v5::{Packet, PublishProperties};
use rumqttc::v5::{AsyncClient, Event, EventLoop, MqttOptions};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const MIGRATION: &str = "
    CREATE TABLE device(
        club        TEXT NOT NULL,
        id          TEXT NOT NULL,
        alias       TEXT NOT NULL,
        last_seen   INTEGER,
        PRIMARY KEY (club, id)
    );
    CREATE TABLE board_link(
        device      TEXT PRIMARY KEY,
        club        TEXT NOT NULL,
        sheet       TEXT NOT NULL,
        game        INTEGER NOT NULL,
        account     TEXT NOT NULL,
        board_match TEXT,
        linked_at   INTEGER NOT NULL
    );
    ALTER TABLE account ADD COLUMN can_upload INTEGER NOT NULL DEFAULT 0;";

/// The last state of a linked board (JSON of `BoardState`), so a restart keeps it.
pub const MIGRATION_STATE: &str = "ALTER TABLE board_link ADD COLUMN state TEXT;";

/// The board match of the link before this one: its updates are not for the new game.
pub const MIGRATION_OLD_MATCH: &str = "ALTER TABLE board_link ADD COLUMN old_match TEXT;";

/// Whether the link is active: unlinking keeps the row's `old_match` so late repeats of the old
/// board match are still ignored after the next "Naar scorebord".
pub const MIGRATION_ACTIVE: &str = "ALTER TABLE board_link ADD COLUMN active INTEGER NOT NULL DEFAULT 1;";

/// Pending automatic sends of the next game on a table after a board finishes a game.
pub const MIGRATION_AUTO_SEND: &str = "
    CREATE TABLE board_auto_send(
        device  TEXT PRIMARY KEY,
        club    TEXT NOT NULL,
        sheet   TEXT NOT NULL,
        game    INTEGER NOT NULL,
        account TEXT NOT NULL,
        send_at INTEGER NOT NULL
    );";

/// How long after a board finishes a game an undo on the board may still reopen or change it.
/// After this window the server stops listening to the board for that game.
pub const UNDO_WINDOW_MS: i64 = 30_000;

/// How long after a board finishes a game the server waits before automatically sending the next
/// game on that table to the board (3 minutes).
pub const AUTO_SEND_DELAY_MS: i64 = 180_000;

/// On server restart, a pending auto-send overdue by more than this is dropped as stale.
const AUTO_SEND_STALE_MS: i64 = 60_000;

/// Pending automatic send of the next game to a board (web/src/lib/boards.svelte.ts `AutoSend`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutoSend {
    pub device: String,
    pub sheet: String,
    pub game: i64,
    /// Epoch ms (server time) when the server will send this game to the board.
    pub send_at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AutoSendRow {
    pub club: String,
    pub account: String,
    pub info: AutoSend,
}

struct ScheduledAutoSend {
    token: u64,
    row: AutoSendRow,
    abort: Option<tokio::task::AbortHandle>,
}

/// What the browsers get for a board (web/src/lib/boards.svelte.ts `BoardState`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BoardState {
    pub device: String,
    pub sheet: Option<String>,
    pub game: Option<i64>,
    pub current: (u8, u8),
    pub games: Vec<(u8, u8)>,
    pub server: u8,
    /// Player (1 or 2) who served first in game 1.
    pub first_server: u8,
    /// Every point in order: '0' = home (player 1) won it, '1' = away.
    pub points: String,
    /// Match time on the board at the last update.
    pub duration_ms: u32,
    /// None = the board did not send timeout data.
    pub timeout: Option<Timeout>,
    pub finished: bool,
    /// Epoch ms (server time) of the last update.
    pub at: i64,
    /// Epoch ms (server time) when this board match finished (None while running).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub alias: String,
    /// Epoch ms of the last MQTT message.
    pub last_seen: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub device: String,
    pub club: String,
    pub sheet: String,
    pub game: i64,
    pub account: String,
    pub board_match: Option<String>,
    /// The board match of the link before this one (see `decide`).
    pub old_match: Option<String>,
}

/// The MQTT connection (None when MQTT_HOST is not set) and the last state per board.
pub struct Boards {
    client: Option<AsyncClient>,
    live: Mutex<HashMap<String, BoardState>>,
    auto_send: Mutex<HashMap<String, ScheduledAutoSend>>,
    auto_send_seq: AtomicU64,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

// ---------------------------------------------------------------- storage

impl Db {
    pub fn devices(&self, club: &str) -> anyhow::Result<Vec<Device>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT id, alias, last_seen FROM device WHERE club = ?1 ORDER BY alias, id")?;
        let rows = st.query_map(params![club], |r| Ok(Device { id: r.get(0)?, alias: r.get(1)?, last_seen: r.get(2)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn save_device(&self, club: &str, id: &str, alias: &str) -> anyhow::Result<()> {
        self.conn().execute(
            "INSERT INTO device(club, id, alias) VALUES (?1, ?2, ?3) ON CONFLICT(club, id) DO UPDATE SET alias = excluded.alias",
            params![club, id, alias],
        )?;
        Ok(())
    }

    pub fn delete_device(&self, club: &str, id: &str) -> anyhow::Result<()> {
        let c = self.conn();
        c.execute("DELETE FROM device WHERE club = ?1 AND id = ?2", params![club, id])?;
        c.execute("DELETE FROM board_link WHERE club = ?1 AND device = ?2", params![club, id])?;
        c.execute("DELETE FROM board_auto_send WHERE club = ?1 AND device = ?2", params![club, id])?;
        Ok(())
    }

    pub fn has_device(&self, club: &str, id: &str) -> anyhow::Result<bool> {
        Ok(self.conn().query_row("SELECT 1 FROM device WHERE club = ?1 AND id = ?2", params![club, id], |_| Ok(())).optional()?.is_some())
    }

    /// Records that a device sent something. Returns the clubs that know this device.
    pub fn touch_device(&self, id: &str, at: i64) -> anyhow::Result<Vec<String>> {
        let c = self.conn();
        c.execute("UPDATE device SET last_seen = ?2 WHERE id = ?1", params![id, at])?;
        let mut st = c.prepare("SELECT club FROM device WHERE id = ?1")?;
        let rows = st.query_map(params![id], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Links a device to a game. A device has one link at a time: the newest wins. The board
    /// match of the old link is kept as `old_match` (`l.old_match` is not used).
    pub fn link_board(&self, l: &Link) -> anyhow::Result<()> {
        self.conn().execute(
            "INSERT INTO board_link(device, club, sheet, game, account, board_match, linked_at, active) VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, 1)
             ON CONFLICT(device) DO UPDATE SET club = excluded.club, sheet = excluded.sheet, game = excluded.game,
               account = excluded.account, old_match = COALESCE(board_link.board_match, board_link.old_match),
               board_match = NULL, state = NULL, linked_at = excluded.linked_at, active = 1",
            params![l.device, l.club, l.sheet, l.game, l.account, db::now()],
        )?;
        Ok(())
    }

    pub fn board_link(&self, device: &str) -> anyhow::Result<Option<Link>> {
        Ok(self
            .conn()
            .query_row("SELECT device, club, sheet, game, account, board_match, old_match FROM board_link WHERE device = ?1 AND active = 1", params![device], |r| {
                Ok(Link { device: r.get(0)?, club: r.get(1)?, sheet: r.get(2)?, game: r.get(3)?, account: r.get(4)?, board_match: r.get(5)?, old_match: r.get(6)? })
            })
            .optional()?)
    }

    pub fn set_board_match(&self, device: &str, board_match: &str) -> anyhow::Result<()> {
        self.conn().execute("UPDATE board_link SET board_match = ?2 WHERE device = ?1 AND active = 1", params![device, board_match])?;
        Ok(())
    }

    /// Keeps the last state of a linked board. Does nothing when the board has no active link.
    pub fn save_board_state(&self, s: &BoardState) -> anyhow::Result<()> {
        self.conn().execute("UPDATE board_link SET state = ?2 WHERE device = ?1 AND active = 1", params![s.device, serde_json::to_string(s)?])?;
        Ok(())
    }

    /// The kept states of all active linked boards. A state that does not parse is skipped.
    pub fn board_states(&self) -> anyhow::Result<Vec<(String, BoardState)>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT club, state FROM board_link WHERE state IS NOT NULL AND active = 1")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        Ok(rows
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter_map(|(club, s)| serde_json::from_str(&s).ok().map(|st| (club, st)))
            .collect())
    }

    /// Deactivates the link of a board while keeping its last `board_match` as `old_match`, so
    /// late updates of that finished/aborted match are still ignored after the next link.
    pub fn unlink_board(&self, device: &str) -> anyhow::Result<()> {
        self.conn().execute(
            "UPDATE board_link SET active = 0, old_match = COALESCE(board_match, old_match), board_match = NULL, state = NULL WHERE device = ?1",
            params![device],
        )?;
        Ok(())
    }

    pub fn links_of(&self, club: &str) -> anyhow::Result<Vec<String>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT device FROM board_link WHERE club = ?1 AND active = 1")?;
        let rows = st.query_map(params![club], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Active linked boards for one game of a match.
    pub fn links_of_game(&self, club: &str, sheet: &str, game: i64) -> anyhow::Result<Vec<String>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT device FROM board_link WHERE club = ?1 AND sheet = ?2 AND game = ?3 AND active = 1")?;
        let rows = st.query_map(params![club, sheet, game], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn mark_can_upload(&self, account: &str) -> anyhow::Result<()> {
        self.conn().execute("UPDATE account SET can_upload = 1 WHERE account = ?1", params![account])?;
        Ok(())
    }

    pub fn save_auto_send(&self, row: &AutoSendRow) -> anyhow::Result<()> {
        self.conn().execute(
            "INSERT INTO board_auto_send(device, club, sheet, game, account, send_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(device) DO UPDATE SET club = excluded.club, sheet = excluded.sheet, game = excluded.game,
               account = excluded.account, send_at = excluded.send_at",
            params![row.info.device, row.club, row.info.sheet, row.info.game, row.account, row.info.send_at],
        )?;
        Ok(())
    }

    pub fn delete_auto_send(&self, device: &str) -> anyhow::Result<bool> {
        let n = self.conn().execute("DELETE FROM board_auto_send WHERE device = ?1", params![device])?;
        Ok(n > 0)
    }

    pub fn auto_sends(&self) -> anyhow::Result<Vec<AutoSendRow>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT device, club, sheet, game, account, send_at FROM board_auto_send")?;
        let rows = st.query_map([], |r| {
            Ok(AutoSendRow {
                club: r.get(1)?,
                account: r.get(4)?,
                info: AutoSend { device: r.get(0)?, sheet: r.get(2)?, game: r.get(3)?, send_at: r.get(5)? },
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn auto_sends_of(&self, club: &str) -> anyhow::Result<Vec<AutoSend>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT device, sheet, game, send_at FROM board_auto_send WHERE club = ?1")?;
        let rows = st.query_map(params![club], |r| {
            Ok(AutoSend { device: r.get(0)?, sheet: r.get(1)?, game: r.get(2)?, send_at: r.get(3)? })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

// ---------------------------------------------------------------- what an update means

/// What to do with one update message.
#[derive(Debug, PartialEq)]
pub enum Decision {
    /// No link, or the update belongs to another board match.
    Ignore,
    /// Show the state; `fix_match` = remember this board match for the link.
    Show { fix_match: bool },
}

/// `topic_match` = the board's own match id from the topic ("" when the topic has none).
/// Board player that serves first in a linked match: player 2 = the away player.
const AWAY_SERVES: u8 = 2;

/// Points of a set on the scoreboard: its table tennis rules count to 11 and nothing else.
const BOARD_SET_POINTS: u32 = 11;

/// A scoreboard can only count a match whose sets go to 11 points. The old match systems
/// (sets to 21) would get 11-point scores in a 21-point sheet, so they get no board.
/// A match without a known system is not refused: nothing says its sets are different.
pub fn board_can_count(doc: &Value) -> Result<(), String> {
    match doc["matchSystemId"].as_i64().and_then(crate::rules::system) {
        Some(sys) if sys.point_count != BOARD_SET_POINTS => Err(format!(
            "Het scorebord telt sets tot {BOARD_SET_POINTS} punten. Deze wedstrijd speelt sets tot {} punten: vul de uitslag met de hand in.",
            sys.point_count
        )),
        _ => Ok(()),
    }
}

/// Best-of of game `game` of a match: the league decides it, not the board. It is the number
/// of set boxes of the match system (3 sets to win = best of 5); a match without a known
/// system falls back to the boxes that are on the sheet, then to best of 5.
pub fn best_of(doc: &Value, game: i64) -> u8 {
    let boxes = doc["matchSystemId"]
        .as_i64()
        .and_then(crate::rules::system)
        .map(|s| s.boxes)
        .or_else(|| doc["results"][game as usize].as_array().map(|a| a.len()))
        .unwrap_or(5);
    if boxes % 2 == 1 && boxes <= 7 { boxes as u8 } else { 5 }
}

/// How long the broker keeps the retained names of a board (MQTT 5 Message Expiry Interval).
/// After this time a board that connects gets no names of a match that ended long ago.
const CONFIG_EXPIRY_SECS: u32 = 2 * 60 * 60;

/// The MQTT 5 properties of a config message.
fn config_properties() -> PublishProperties {
    PublishProperties { message_expiry_interval: Some(CONFIG_EXPIRY_SECS), ..Default::default() }
}

/// A new link waits for the first update of the NEW board match. The board repeats the last
/// message of its old match, and that message can come after the link (the board did not get
/// the "new" command yet, or it lost it): it must not fix the link to the old match, or the
/// result of the previous game would go into this game. A board with a topic without a match
/// id (old firmware) cannot be told apart this way.
pub fn decide(link: Option<&Link>, topic_match: &str) -> Decision {
    match link {
        None => Decision::Ignore,
        Some(l) => match &l.board_match {
            None if !topic_match.is_empty() && l.old_match.as_deref() == Some(topic_match) => Decision::Ignore,
            None => Decision::Show { fix_match: true },
            Some(m) if m == topic_match => Decision::Show { fix_match: false },
            Some(_) => Decision::Ignore,
        },
    }
}

/// What an update of a linked board does to the match record.
#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Only the live state changes.
    Show,
    /// The board match is finished: write its set scores.
    Write,
    /// An undo after the end: the game runs again, so its set scores go out of the record.
    Reopen,
    /// The undo window expired, or somebody corrected the game by hand since: the board loses
    /// its link and no longer changes this game.
    Detach,
}

/// `prev` = the last state of this board for the linked game, `stored` = `results[game]` of
/// the match record, `at` = server epoch ms of this update. A board that finished the game can
/// still change it (undo, then other points), but only within `UNDO_WINDOW_MS` and while the
/// record still holds what the board wrote.
pub fn effect(prev: Option<&BoardState>, s: &MatchState, stored: &Value, at: i64) -> Effect {
    let Some(prev) = prev.filter(|p| p.finished) else {
        return if s.finished { Effect::Write } else { Effect::Show };
    };
    let since = prev.finished_at.unwrap_or(prev.at);
    if at - since > UNDO_WINDOW_MS {
        return Effect::Detach;
    }
    // The same end again (the board repeats its last message): nothing new.
    if s.finished && s.games == prev.games && s.points == prev.points {
        return Effect::Show;
    }
    if !same_sets(stored, &prev.games) {
        return Effect::Detach;
    }
    if s.finished { Effect::Write } else { Effect::Reopen }
}

/// Are the set boxes of a game in the match record the sets `games` of a board?
/// Empty boxes after the last set do not count.
pub fn same_sets(stored: &Value, games: &[(u8, u8)]) -> bool {
    let Some(boxes) = stored.as_array() else { return false };
    let text = |b: &Value, k: &str| b[k].as_str().unwrap_or("").trim().to_string();
    let mut sets: Vec<(String, String)> = boxes.iter().map(|b| (text(b, "l"), text(b, "r"))).collect();
    while sets.last().is_some_and(|(l, r)| l.is_empty() && r.is_empty()) {
        sets.pop();
    }
    sets.len() == games.len() && sets.iter().zip(games).all(|((l, r), (a, b))| *l == a.to_string() && *r == b.to_string())
}

/// The set scores of a finished board match as sheet boxes ("l" = home = player 1).
pub fn result_boxes(s: &MatchState, boxes: usize) -> Value {
    let mut v: Vec<Value> = s.games.iter().map(|(a, b)| json!({ "l": a.to_string(), "r": b.to_string() })).collect();
    while v.len() < boxes {
        v.push(json!({ "l": "", "r": "" }));
    }
    Value::Array(v)
}

/// `tabletennis/{device}/update` or `tabletennis/{device}/{boardMatch}/update`.
pub fn parse_topic(topic: &str) -> Option<(&str, &str, &str)> {
    let p: Vec<&str> = topic.split('/').collect();
    match p.as_slice() {
        ["tabletennis", dev, kind] => Some((dev, "", kind)),
        ["tabletennis", dev, m, kind] => Some((dev, m, kind)),
        _ => None,
    }
}

// ---------------------------------------------------------------- MQTT

impl Boards {
    /// Connects when MQTT_HOST is set, with MQTT_PORT (default 1883, or 8883 with TLS),
    /// MQTT_TLS (true/false) and MQTT_USER / MQTT_PASSWORD.
    /// The connection uses MQTT 5: the broker needs it for the expiry of the config messages.
    pub fn connect() -> (Self, Option<EventLoop>) {
        let env = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let Some(host) = env("MQTT_HOST") else {
            tracing::warn!("MQTT_HOST not set: scoreboards are off");
            return (
                Self {
                    client: None,
                    live: Mutex::new(HashMap::new()),
                    auto_send: Mutex::new(HashMap::new()),
                    auto_send_seq: AtomicU64::new(1),
                },
                None,
            );
        };
        let tls = env("MQTT_TLS").is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"));
        let port = env("MQTT_PORT").and_then(|p| p.parse().ok()).unwrap_or(if tls { 8883 } else { 1883 });
        tracing::info!("MQTT: {host}:{port}{}", if tls { " (TLS)" } else { "" });
        let mut opts = MqttOptions::new(format!("vttl-league-{}", rand::random::<u32>()), host, port);
        opts.set_keep_alive(Duration::from_secs(30));
        if tls {
            opts.set_transport(rumqttc::Transport::tls_with_default_config());
        }
        if let (Some(u), Some(p)) = (env("MQTT_USER"), env("MQTT_PASSWORD")) {
            opts.set_credentials(u, p);
        }
        let (client, eventloop) = AsyncClient::new(opts, 64);
        (
            Self {
                client: Some(client),
                live: Mutex::new(HashMap::new()),
                auto_send: Mutex::new(HashMap::new()),
                auto_send_seq: AtomicU64::new(1),
            },
            Some(eventloop),
        )
    }

    pub fn enabled(&self) -> bool {
        self.client.is_some()
    }

    pub fn state(&self, device: &str) -> Option<BoardState> {
        self.live.lock().unwrap().get(device).cloned()
    }

    fn set_state(&self, s: BoardState) {
        self.live.lock().unwrap().insert(s.device.clone(), s);
    }

    pub fn clear_state(&self, device: &str) {
        self.live.lock().unwrap().remove(device);
    }

    fn next_auto_send_token(&self) -> u64 {
        self.auto_send_seq.fetch_add(1, Ordering::Relaxed)
    }

    fn set_auto_send(&self, row: AutoSendRow, token: u64, abort: Option<tokio::task::AbortHandle>) {
        let mut map = self.auto_send.lock().unwrap();
        if let Some(old) = map.insert(row.info.device.clone(), ScheduledAutoSend { token, row, abort })
            && let Some(h) = old.abort
        {
            h.abort();
        }
    }

    fn clear_auto_send(&self, device: &str) -> bool {
        let mut map = self.auto_send.lock().unwrap();
        if let Some(old) = map.remove(device) {
            if let Some(h) = old.abort {
                h.abort();
            }
            true
        } else {
            false
        }
    }

    fn take_auto_send_if(&self, device: &str, token: u64) -> Option<AutoSendRow> {
        let mut map = self.auto_send.lock().unwrap();
        if map.get(device).is_some_and(|e| e.token == token) {
            map.remove(device).map(|e| e.row)
        } else {
            None
        }
    }

    fn auto_sends_for_sheet(&self, club: &str, sheet: &str) -> Vec<(String, i64)> {
        self.auto_send
            .lock()
            .unwrap()
            .values()
            .filter(|e| e.row.club == club && e.row.info.sheet == sheet)
            .map(|e| (e.row.info.device.clone(), e.row.info.game))
            .collect()
    }

    /// Sends the names to the board (retained, like vttl-api `publishDeviceConfig`).
    /// The broker drops the retained message after `CONFIG_EXPIRY_SECS`. The board shows two
    /// lines per side: line 1 (top) gets `last`, line 2 (bottom) gets `first`.
    async fn send_names(&self, device: &str, p1: &Names, p2: &Names) -> anyhow::Result<()> {
        let c = self.client.as_ref().ok_or_else(|| anyhow::anyhow!("MQTT is not configured"))?;
        let payload = json!({
            "player1NameLine1": scoreboard::display_name(&p1.last),
            "player1NameLine2": scoreboard::display_name(&p1.first),
            "player2NameLine1": scoreboard::display_name(&p2.last),
            "player2NameLine2": scoreboard::display_name(&p2.first),
        });
        c.publish_with_properties(format!("tabletennis/{device}/config"), QoS::AtLeastOnce, true, payload.to_string(), config_properties())
            .await?;
        Ok(())
    }

    /// Starts a new match on the board (like vttl-api `publishDeviceCommand`). Not retained:
    /// a board that reconnects later must not reset its score. `sport` makes a board that was
    /// left in another sport (badminton) play table tennis, and `bestOf` sets the format of the
    /// match system on the board; older firmware ignores both fields and keeps its own format.
    async fn start_match(&self, device: &str, starting_server: u8, best_of: u8) -> anyhow::Result<()> {
        let c = self.client.as_ref().ok_or_else(|| anyhow::anyhow!("MQTT is not configured"))?;
        let payload = json!({ "command": "new", "payload": { "startingServer": starting_server, "sport": scoreboard::SPORT_TABLE_TENNIS, "bestOf": best_of } });
        c.publish(format!("tabletennis/{device}/command"), QoS::AtLeastOnce, false, payload.to_string()).await?;
        Ok(())
    }
}

/// Runs the MQTT event loop for the life of the server; reconnects on errors.
pub async fn run(app: Arc<App>, mut eventloop: EventLoop) {
    loop {
        match eventloop.poll().await {
            Ok(Event::Incoming(Packet::ConnAck(_))) => {
                tracing::info!("mqtt connected");
                if let Some(c) = &app.boards.client
                    && let Err(e) = c.subscribe("tabletennis/#", QoS::AtMostOnce).await {
                        tracing::warn!("mqtt subscribe: {e}");
                    }
            }
            Ok(Event::Incoming(Packet::Publish(p))) => {
                // A retained message is an old state the broker kept, not a new update.
                // MQTT 5 gives the topic as bytes; a topic that is not UTF-8 is not ours.
                if !p.retain
                    && let Ok(topic) = std::str::from_utf8(&p.topic)
                    && let Err(e) = on_publish(&app, topic, &p.payload) {
                        tracing::warn!(topic = %topic, "board update: {e:#}");
                    }
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!("mqtt: {e}");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

fn on_publish(app: &Arc<App>, topic: &str, payload: &[u8]) -> anyhow::Result<()> {
    let Some((device, topic_match, kind)) = parse_topic(topic) else { return Ok(()) };
    if kind != "update" {
        return Ok(());
    }
    let at = now_ms();
    let clubs = app.db.touch_device(device, at)?;
    let link = app.db.board_link(device)?;
    let fix = match decide(link.as_ref(), topic_match) {
        Decision::Ignore => {
            for c in &clubs {
                app.push(c, json!({ "type": "board", "device": device, "lastSeen": at }));
            }
            return Ok(());
        }
        Decision::Show { fix_match } => fix_match,
    };
    let link = link.expect("decide shows only linked boards");
    let s = scoreboard::decode(payload)?;
    // The board must play the format of the match: a board with older firmware, or one whose
    // operator changed Best Of in its menu, would otherwise finish too early or too late and
    // the wrong result would go into the match (and be uploaded).
    let sheet = app.db.sheet(&link.club, &link.sheet)?;
    if let Some(sheet) = &sheet {
        let want = best_of(&sheet.doc, link.game);
        if s.best_of != want {
            anyhow::bail!("board plays best of {}, the match is best of {want}", s.best_of);
        }
    }
    let stored = sheet.map(|x| x.doc["results"][link.game as usize].clone()).unwrap_or(Value::Null);
    let prev = app.boards.state(device).filter(|p| p.sheet.as_deref() == Some(link.sheet.as_str()) && p.game == Some(link.game));
    let effect = effect(prev.as_ref(), &s, &stored, at);
    if effect == Effect::Detach {
        detach(app, &link.club, device, Some(at))?;
        tracing::info!(club = %link.club, sheet = %link.sheet, game = link.game, "board detached (undo window expired or edited by hand)");
        return Ok(());
    }
    if fix {
        app.db.set_board_match(device, topic_match)?;
    }
    let finished_at = if s.finished {
        match prev.as_ref().filter(|p| p.finished && effect == Effect::Show) {
            Some(p) => Some(p.finished_at.unwrap_or(p.at)),
            None => Some(at),
        }
    } else {
        None
    };
    let state = BoardState {
        device: device.to_string(),
        sheet: Some(link.sheet.clone()),
        game: Some(link.game),
        current: s.current,
        games: s.games.clone(),
        server: s.server,
        first_server: s.first_server,
        points: s.points.clone(),
        duration_ms: s.duration_ms,
        timeout: s.timeout.clone(),
        finished: s.finished,
        at,
        finished_at,
    };
    app.boards.set_state(state.clone());
    // Also the finished state: after a restart, an undo on the board must still find it.
    app.db.save_board_state(&state)?;
    app.push(&link.club, json!({ "type": "board", "device": device, "lastSeen": at, "state": state }));
    match effect {
        Effect::Write => {
            write_result(app, &link, &s)?;
            if let Some(fin) = finished_at {
                schedule_expire(app, link.club.clone(), device.to_string(), link.sheet.clone(), link.game, fin, UNDO_WINDOW_MS as u64);
                plan_auto_send(app, &link, fin)?;
            }
        }
        Effect::Reopen => {
            reopen(app, &link, &s, &stored)?;
            cancel_auto_send(app, &link.club, device)?;
        }
        Effect::Show | Effect::Detach => {}
    }
    Ok(())
}

/// Detaches a board from its linked game in storage and memory, and notifies browsers.
pub fn detach(app: &Arc<App>, club: &str, device: &str, last_seen: Option<i64>) -> anyhow::Result<()> {
    app.db.unlink_board(device)?;
    app.boards.clear_state(device);
    let msg = match last_seen {
        Some(at) => json!({ "type": "board", "device": device, "lastSeen": at, "state": null }),
        None => json!({ "type": "board", "device": device, "state": null }),
    };
    app.push(club, msg);
    Ok(())
}

/// Detaches any board linked to a game whose set scores were changed manually.
pub fn detach_for_ops(app: &Arc<App>, club: &str, sheet: &str, ops: &[Op]) -> anyhow::Result<()> {
    let mut games: Vec<i64> = ops
        .iter()
        .filter_map(|op| match op.p.as_slice() {
            [Value::String(k), Value::Number(n), ..] if k == "results" => n.as_i64(),
            _ => None,
        })
        .collect();
    games.sort_unstable();
    games.dedup();
    for game in games {
        for device in app.db.links_of_game(club, sheet, game)? {
            detach(app, club, &device, None)?;
            tracing::info!(club = %club, sheet = %sheet, game, device = %device, "board detached after manual score edit");
        }
    }
    Ok(())
}

/// Puts back the active board states and pending auto-sends kept in SQLite after a server restart.
/// Finished links whose undo window already expired are detached right away; ones still in the
/// window get a timer.
pub fn restore(app: &Arc<App>) -> anyhow::Result<()> {
    let now = now_ms();
    for (club, s) in app.db.board_states()? {
        if s.finished {
            let since = s.finished_at.unwrap_or(s.at);
            let elapsed = now - since;
            if elapsed > UNDO_WINDOW_MS {
                app.db.unlink_board(&s.device)?;
                continue;
            }
            if let (Some(sheet), Some(game)) = (s.sheet.clone(), s.game) {
                let remaining = (UNDO_WINDOW_MS - elapsed).max(0) as u64;
                schedule_expire(app, club, s.device.clone(), sheet, game, since, remaining);
            }
        }
        app.boards.set_state(s);
    }
    for row in app.db.auto_sends()? {
        let remaining = row.info.send_at - now;
        if remaining < -AUTO_SEND_STALE_MS {
            app.db.delete_auto_send(&row.info.device)?;
            continue;
        }
        // Give MQTT a moment to connect when an auto-send fell during the restart itself.
        let delay = if remaining <= 0 { 2_000 } else { remaining as u64 };
        schedule_auto_send(app, row, delay);
    }
    Ok(())
}

// ---------------------------------------------------------------- auto-send next game

/// The scoreboard device assigned to `table` (0 = table 1, 1 = table 2) in a match sheet.
pub fn table_device(doc: &Value, table: usize) -> Option<&str> {
    doc.get("tables")?.get(table)?.get("device")?.as_str().filter(|s| !s.is_empty())
}

/// The next game to send on `table` (0 = odd games, 1 = even games): the first undecided game
/// on that table, only when its set boxes are still empty. Returns None when the match is locked,
/// a team forfeited, sets are not to 11, all games on the table are finished, or the next game
/// already has manual set scores.
pub fn next_game_on_table(doc: &Value, table: usize) -> Option<i64> {
    let sheet: rules::Sheet = serde_json::from_value(doc.clone()).ok()?;
    if sheet.vttl_locked || sheet.home.forfeit || sheet.away.forfeit {
        return None;
    }
    if rules::is_bye_club(&sheet.home.club_id) || rules::is_bye_club(&sheet.away.club_id) {
        return None;
    }
    if board_can_count(doc).is_err() {
        return None;
    }
    let sys = rules::system(sheet.match_system_id)?;
    for gi in (table..sys.games.len()).step_by(2) {
        let (won, _, _) = rules::game_result(&sheet.sets(gi), sys, false, false);
        match won {
            Won::Empty => return Some(gi as i64),
            Won::Partial | Won::Error => return None,
            Won::Home | Won::HomeFF | Won::HomeWO | Won::Away | Won::AwayFF | Won::AwayWO | Won::Neither => {}
        }
    }
    None
}

/// Splits a VTTL-style name ("VAN DEN BROECK Anne-Sophie" or "Jonas Debruyne") into (first, last),
/// matching `named` in web/src/lib/live.ts.
pub fn split_name(name: &str) -> (String, String) {
    let t: Vec<&str> = name.split_whitespace().collect();
    if t.is_empty() {
        return (String::new(), String::new());
    }
    let mut i = 0;
    while i + 1 < t.len() && t[i].chars().any(char::is_alphabetic) && t[i] == t[i].to_uppercase() {
        i += 1;
    }
    if i > 0 {
        (t[i..].join(" "), t[..i].join(" "))
    } else {
        (t[..t.len() - 1].join(" "), t[t.len() - 1].to_string())
    }
}

fn slot_letter(sys: &rules::MatchSystem, slot: usize, side: rules::Side) -> &'static str {
    const HOME: [&str; 4] = ["A", "B", "C", "D"];
    const AWAY4: [&str; 4] = ["W", "X", "Y", "Z"];
    const AWAY3: [&str; 3] = ["X", "Y", "Z"];
    match sys.slots.get(slot) {
        Some(Slot::Double { .. }) => "D",
        Some(Slot::Single { player, .. }) => {
            if side == rules::Side::Home {
                HOME.get(*player).copied().unwrap_or("?")
            } else {
                let singles = sys.slots.iter().filter(|s| matches!(s, Slot::Single { .. })).count();
                if singles <= 3 {
                    AWAY3.get(*player).copied().unwrap_or("?")
                } else {
                    AWAY4.get(*player).copied().unwrap_or("?")
                }
            }
        }
        _ => "",
    }
}

fn side_names(sheet: &rules::Sheet, sys: &rules::MatchSystem, gi: usize, side: rules::Side) -> Names {
    let slots = rules::game_slots(sheet, sys, gi, side);
    let team = sheet.team(side);
    let mut people: Vec<(String, String)> = Vec::new();
    for &si in &slots {
        match sys.slots.get(si) {
            Some(Slot::Single { player, .. }) => people.push(split_name(team.player_name(*player))),
            Some(Slot::Double { double, .. }) => {
                for part in team.double(*double).unwrap_or("").split('/') {
                    if let Ok(idx) = part.trim().parse::<usize>()
                        && idx >= 1
                    {
                        people.push(split_name(team.player_name(idx - 1)));
                    }
                }
            }
            _ => {}
        }
    }
    match people.len() {
        2 => Names { last: people[0].1.clone(), first: people[1].1.clone() },
        1 => Names { first: people[0].0.clone(), last: people[0].1.clone() },
        _ => {
            let last = if people.is_empty() {
                if slots.len() == 1
                    && let Some(Slot::Double { double, .. }) = sys.slots.get(slots[0])
                {
                    team.double(*double).filter(|s| !s.is_empty()).unwrap_or("Dubbel").to_string()
                } else {
                    slots.iter().map(|&s| slot_letter(sys, s, side)).collect::<Vec<_>>().join("+")
                }
            } else {
                people.iter().map(|p| p.1.as_str()).collect::<Vec<_>>().join("/")
            };
            Names { first: String::new(), last }
        }
    }
}

/// The (home, away) player names for `game` in the same format as `sendToBoard` on the web client.
pub fn game_names(doc: &Value, game: i64) -> Option<(Names, Names)> {
    let sheet: rules::Sheet = serde_json::from_value(doc.clone()).ok()?;
    let sys = rules::system(sheet.match_system_id)?;
    let gi = usize::try_from(game).ok()?;
    if gi >= sys.games.len() {
        return None;
    }
    Some((side_names(&sheet, sys, gi, rules::Side::Home), side_names(&sheet, sys, gi, rules::Side::Away)))
}

/// Plans an automatic send of the next game on the same table after `link.game` finished.
fn plan_auto_send(app: &Arc<App>, link: &Link, finished_at: i64) -> anyhow::Result<()> {
    let Some(sheet) = app.db.sheet(&link.club, &link.sheet)? else {
        cancel_auto_send(app, &link.club, &link.device)?;
        return Ok(());
    };
    let table = (link.game as usize) % 2;
    if table_device(&sheet.doc, table) != Some(link.device.as_str()) {
        cancel_auto_send(app, &link.club, &link.device)?;
        return Ok(());
    }
    let Some(next_game) = next_game_on_table(&sheet.doc, table) else {
        cancel_auto_send(app, &link.club, &link.device)?;
        return Ok(());
    };
    let row = AutoSendRow {
        club: link.club.clone(),
        account: link.account.clone(),
        info: AutoSend {
            device: link.device.clone(),
            sheet: link.sheet.clone(),
            game: next_game,
            send_at: finished_at + AUTO_SEND_DELAY_MS,
        },
    };
    app.db.save_auto_send(&row)?;
    schedule_auto_send(app, row.clone(), AUTO_SEND_DELAY_MS as u64);
    app.push(&link.club, json!({ "type": "board", "device": link.device, "autoSend": row.info }));
    tracing::info!(club = %link.club, sheet = %link.sheet, game = next_game, device = %link.device, "board auto-send scheduled");
    Ok(())
}

fn schedule_auto_send(app: &Arc<App>, row: AutoSendRow, delay_ms: u64) {
    let token = app.boards.next_auto_send_token();
    let device = row.info.device.clone();
    let abort = tokio::runtime::Handle::try_current().ok().map(|handle| {
        let app = app.clone();
        let device = device.clone();
        handle
            .spawn(async move {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                execute_auto_send(&app, &device, token).await;
            })
            .abort_handle()
    });
    app.boards.set_auto_send(row, token, abort);
}

async fn execute_auto_send(app: &Arc<App>, device: &str, token: u64) {
    let Some(row) = app.boards.take_auto_send_if(device, token) else { return };
    if let Err(e) = app.db.delete_auto_send(device) {
        tracing::warn!(club = %row.club, device = %device, "board auto-send delete: {e:#}");
    }
    let clear = || {
        app.push(&row.club, json!({ "type": "board", "device": device, "autoSend": null }));
    };
    if !app.boards.enabled() || !app.db.has_device(&row.club, device).unwrap_or(false) {
        clear();
        return;
    }
    if app.db.board_link(device).ok().flatten().is_some() {
        clear();
        return;
    }
    let Ok(Some(sheet)) = app.db.sheet(&row.club, &row.info.sheet) else {
        clear();
        return;
    };
    let table = (row.info.game as usize) % 2;
    if table_device(&sheet.doc, table) != Some(device) || next_game_on_table(&sheet.doc, table) != Some(row.info.game) {
        clear();
        return;
    }
    let Some((p1, p2)) = game_names(&sheet.doc, row.info.game) else {
        clear();
        return;
    };
    let bo = best_of(&sheet.doc, row.info.game);
    match start_and_link(app, &row.club, device, &row.info.sheet, row.info.game, &row.account, &p1, &p2, bo).await {
        Ok(_) => tracing::info!(club = %row.club, sheet = %row.info.sheet, game = row.info.game, device = %device, "board auto-sent next game"),
        Err(e) => {
            tracing::warn!(club = %row.club, sheet = %row.info.sheet, game = row.info.game, device = %device, "board auto-send failed: {e:#}");
            clear();
        }
    }
}

/// Cancels any pending auto-send for `device` in memory and SQLite, and notifies browsers if one existed.
pub fn cancel_auto_send(app: &Arc<App>, club: &str, device: &str) -> anyhow::Result<bool> {
    let in_mem = app.boards.clear_auto_send(device);
    let in_db = app.db.delete_auto_send(device)?;
    let had = in_mem || in_db;
    if had {
        app.push(club, json!({ "type": "board", "device": device, "autoSend": null }));
    }
    Ok(had)
}

/// Cancels any pending auto-send for `(club, sheet)` that a manual sheet edit invalidated
/// (board unassigned from table, next game edited/decided, earlier game reopened, forfeit, locked).
pub fn recheck_auto_sends(app: &Arc<App>, club: &str, sheet_id: &str) -> anyhow::Result<()> {
    let pending = app.boards.auto_sends_for_sheet(club, sheet_id);
    if pending.is_empty() {
        return Ok(());
    }
    let sheet = app.db.sheet(club, sheet_id)?;
    for (device, game) in pending {
        let valid = sheet.as_ref().is_some_and(|s| {
            let table = (game as usize) % 2;
            table_device(&s.doc, table) == Some(device.as_str()) && next_game_on_table(&s.doc, table) == Some(game)
        });
        if !valid {
            cancel_auto_send(app, club, &device)?;
            tracing::info!(club = %club, sheet = %sheet_id, game, device = %device, "board auto-send cancelled after sheet edit");
        }
    }
    Ok(())
}

/// Sends player names + `new` command to `device`, stores the active link & initial state,
/// clears any pending auto-send, and broadcasts the new board state to the club.
#[allow(clippy::too_many_arguments)]
async fn start_and_link(
    app: &Arc<App>,
    club: &str,
    device: &str,
    sheet: &str,
    game: i64,
    account: &str,
    p1: &Names,
    p2: &Names,
    bo: u8,
) -> anyhow::Result<BoardState> {
    let had_auto = app.boards.clear_auto_send(device) | app.db.delete_auto_send(device).unwrap_or(false);
    if let Err(e) = app.boards.send_names(device, p1, p2).await {
        if had_auto {
            app.push(club, json!({ "type": "board", "device": device, "autoSend": null }));
        }
        return Err(e);
    }
    // The away player (player 2) always serves first.
    if let Err(e) = app.boards.start_match(device, AWAY_SERVES, bo).await {
        if had_auto {
            app.push(club, json!({ "type": "board", "device": device, "autoSend": null }));
        }
        return Err(e);
    }
    app.db.link_board(&Link {
        device: device.to_string(),
        club: club.to_string(),
        sheet: sheet.to_string(),
        game,
        account: account.to_string(),
        board_match: None,
        old_match: None,
    })?;
    let state = BoardState {
        device: device.to_string(),
        sheet: Some(sheet.to_string()),
        game: Some(game),
        current: (0, 0),
        games: vec![],
        server: AWAY_SERVES,
        first_server: AWAY_SERVES,
        points: String::new(),
        duration_ms: 0,
        timeout: None,
        finished: false,
        at: now_ms(),
        finished_at: None,
    };
    app.boards.set_state(state.clone());
    app.db.save_board_state(&state)?;
    app.push(club, json!({ "type": "board", "device": device, "state": state, "autoSend": null }));
    Ok(state)
}

/// Detaches a finished board once its undo window passes, unless it was reopened or relinked.
fn schedule_expire(app: &Arc<App>, club: String, device: String, sheet: String, game: i64, finished_at: i64, delay_ms: u64) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else { return };
    let app = app.clone();
    handle.spawn(async move {
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        let still_same = app.boards.state(&device).is_some_and(|s| {
            s.finished
                && s.sheet.as_deref() == Some(sheet.as_str())
                && s.game == Some(game)
                && s.finished_at.unwrap_or(s.at) == finished_at
        });
        if still_same {
            if let Err(e) = detach(&app, &club, &device, None) {
                tracing::warn!(club = %club, device = %device, "board expire detach: {e:#}");
            } else {
                tracing::info!(club = %club, sheet = %sheet, game, device = %device, "board detached after undo window");
            }
        }
    });
}

/// What the match record keeps of a board game, for the stats after the game
/// (web/src/lib/sheet/types.ts `BoardPlay`).
pub fn board_play(s: &MatchState) -> Value {
    let used = s.timeout.as_ref().map(|t| json!([t.p1_used, t.p2_used])).unwrap_or(Value::Null);
    json!({ "points": s.points, "firstServer": s.first_server, "durationMs": s.duration_ms, "timeoutsUsed": used })
}

/// Puts the set scores of a finished board match into the match record, like a client edit.
/// The point sequence goes into `boardPlay[game]` for the stats.
fn write_result(app: &Arc<App>, link: &Link, s: &MatchState) -> anyhow::Result<()> {
    let Some(sheet) = app.db.sheet(&link.club, &link.sheet)? else { return Ok(()) };
    let boxes = sheet.doc["results"][link.game as usize].as_array().map(|a| a.len()).unwrap_or(s.best_of as usize).max(s.games.len());
    let ops = vec![
        Op { p: vec![json!("results"), json!(link.game)], v: result_boxes(s, boxes) },
        Op { p: vec![json!("boardPlay"), json!(link.game)], v: board_play(s) },
    ];
    save_ops(app, link, ops, "board result saved")
}

/// The ops that take a board result out of the match record: empty set boxes, no point sequence.
pub fn reopen_ops(game: i64, boxes: usize) -> Vec<Op> {
    let empty: Vec<Value> = (0..boxes).map(|_| json!({ "l": "", "r": "" })).collect();
    vec![
        Op { p: vec![json!("results"), json!(game)], v: Value::Array(empty) },
        Op { p: vec![json!("boardPlay"), json!(game)], v: Value::Null },
    ]
}

/// An undo on the board after the end of the game: the game is not decided any more, so the
/// result of the board goes out of the match record. The browsers show the game live again.
fn reopen(app: &Arc<App>, link: &Link, s: &MatchState, stored: &Value) -> anyhow::Result<()> {
    let boxes = stored.as_array().map(|a| a.len()).unwrap_or(s.best_of as usize);
    save_ops(app, link, reopen_ops(link.game, boxes), "board game opened again")
}

/// Stores a change of the board like a client edit, tells the browsers and plans the upload.
fn save_ops(app: &Arc<App>, link: &Link, ops: Vec<Op>, what: &str) -> anyhow::Result<()> {
    let client = format!("board:{}", link.device);
    let seq = now_ms();
    if let Some(Applied::Done(rev)) = app.db.apply_ops(&link.club, &link.sheet, &client, seq, &ops, &link.account)? {
        app.push(&link.club, json!({ "type": "ops", "id": link.sheet, "rev": rev, "clientId": client, "ops": ops }));
        crate::uploader::schedule(app, &link.club, &link.sheet);
        tracing::info!(club = %link.club, sheet = %link.sheet, game = link.game, "{what}");
    }
    Ok(())
}

// ---------------------------------------------------------------- HTTP

pub async fn list_devices(State(app): State<Arc<App>>, u: User) -> Result<Json<Vec<Device>>, ApiError> {
    Ok(Json(app.db.devices(u.club()?)?))
}

#[derive(Deserialize)]
pub struct DeviceBody {
    id: String,
    alias: String,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c))
}

pub async fn save_device(State(app): State<Arc<App>>, u: User, Json(b): Json<DeviceBody>) -> Result<StatusCode, ApiError> {
    if !valid_id(b.id.trim()) || b.alias.len() > 80 {
        return Err(ApiError::BadRequest("Ongeldig ID: gebruik letters, cijfers, - _ . of :".into()));
    }
    app.db.save_device(u.club()?, b.id.trim(), b.alias.trim())?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct IdQuery {
    id: String,
}

pub async fn delete_device(State(app): State<Arc<App>>, u: User, Query(q): Query<IdQuery>) -> Result<StatusCode, ApiError> {
    let club = u.club()?;
    app.db.delete_device(club, &q.id)?;
    app.boards.clear_state(&q.id);
    app.boards.clear_auto_send(&q.id);
    app.push(club, json!({ "type": "board", "device": q.id, "state": null, "autoSend": null }));
    Ok(StatusCode::NO_CONTENT)
}

/// The last state of every linked board of the club (for a page that opens mid-game).
pub async fn states(State(app): State<Arc<App>>, u: User) -> Result<Json<Vec<BoardState>>, ApiError> {
    let links = app.db.links_of(u.club()?)?;
    Ok(Json(links.iter().filter_map(|d| app.boards.state(d)).collect()))
}

/// Pending automatic sends for boards of the club (countdowns after a finished game).
pub async fn auto_sends(State(app): State<Arc<App>>, u: User) -> Result<Json<Vec<AutoSend>>, ApiError> {
    Ok(Json(app.db.auto_sends_of(u.club()?)?))
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Names {
    first: String,
    last: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkBody {
    device: String,
    sheet: String,
    game: i64,
    player1: Names,
    player2: Names,
}

pub async fn link(State(app): State<Arc<App>>, u: User, Json(b): Json<LinkBody>) -> Result<Json<BoardState>, ApiError> {
    let club = u.club()?;
    if !app.boards.enabled() {
        return Err(ApiError::BadRequest("De server heeft geen MQTT-verbinding (MQTT_HOST).".into()));
    }
    if !app.db.has_device(club, &b.device)? {
        return Err(ApiError::NotFound(format!("Scorebord {} hoort niet bij deze club", b.device)));
    }
    let sheet = app.db.sheet(club, &b.sheet)?.ok_or_else(|| ApiError::NotFound(format!("Wedstrijd {} bestaat niet", b.sheet)))?;
    if b.game < 0 || b.game as usize >= sheet.doc["results"].as_array().map(|a| a.len()).unwrap_or(0) {
        return Err(ApiError::BadRequest("Ongeldige wedstrijd".into()));
    }
    // Before anything goes to the board: names on a board that cannot count the match
    // would only mislead the players.
    board_can_count(&sheet.doc).map_err(ApiError::BadRequest)?;
    let state = start_and_link(
        &app,
        club,
        &b.device,
        &b.sheet,
        b.game,
        &u.account.account,
        &b.player1,
        &b.player2,
        best_of(&sheet.doc, b.game),
    )
    .await
    .map_err(|e| ApiError::BadRequest(format!("Scorebord: {e}")))?;
    Ok(Json(state))
}

#[derive(Deserialize)]
pub struct UnlinkBody {
    device: String,
}

pub async fn unlink(State(app): State<Arc<App>>, u: User, Json(b): Json<UnlinkBody>) -> Result<StatusCode, ApiError> {
    let club = u.club()?;
    if !app.db.has_device(club, &b.device)? {
        return Err(ApiError::NotFound(format!("Scorebord {} hoort niet bij deze club", b.device)));
    }
    cancel_auto_send(&app, club, &b.device)?;
    detach(&app, club, &b.device, None)?;
    tracing::info!(club = %club, device = %b.device, account = %u.account.account, "board unlinked by user");
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(m: Option<&str>) -> Link {
        Link { device: "b1".into(), club: "W1".into(), sheet: "S/1".into(), game: 3, account: "jan".into(), board_match: m.map(String::from), old_match: None }
    }

    #[test]
    fn a_board_counts_only_sets_to_11() {
        // the current systems: sets to 11
        for id in [2, 4, 5, 6, 9, -2] {
            assert_eq!(board_can_count(&json!({ "matchSystemId": id })), Ok(()), "system {id}");
        }
        // the old systems 1 and 3: sets to 21
        for id in [1, 3] {
            let e = board_can_count(&json!({ "matchSystemId": id })).unwrap_err();
            assert!(e.contains("21 punten") && e.contains("11 punten"), "{e}");
        }
        // no system, or one the server does not know: not refused
        assert_eq!(board_can_count(&json!({})), Ok(()));
        assert_eq!(board_can_count(&json!({ "matchSystemId": 999 })), Ok(()));
        // every system of the server is covered by one of the two cases
        for id in -5..40 {
            if let Some(sys) = crate::rules::system(id) {
                assert_eq!(board_can_count(&json!({ "matchSystemId": id })).is_ok(), sys.point_count == 11, "system {id}");
            }
        }
    }

    #[test]
    fn best_of_comes_from_the_match_system() {
        // system 2: 3 sets to win = best of 5; system -2: 4 sets = best of 7; system 1: 2 sets = best of 3
        assert_eq!(best_of(&json!({ "matchSystemId": 2 }), 0), 5);
        assert_eq!(best_of(&json!({ "matchSystemId": -2 }), 0), 7);
        assert_eq!(best_of(&json!({ "matchSystemId": 1 }), 0), 3);
        // the system wins over the boxes on the sheet
        assert_eq!(best_of(&json!({ "matchSystemId": 2, "results": [[null, null, null]] }), 0), 5);
        // unknown system: the boxes of that game, else best of 5
        assert_eq!(best_of(&json!({ "matchSystemId": 999, "results": [null, [null, null, null]] }), 1), 3);
        assert_eq!(best_of(&json!({ "results": [[null]] }), 0), 1);
        assert_eq!(best_of(&json!({ "results": [null] }), 0), 5);
        assert_eq!(best_of(&json!({}), 0), 5);
        // a format no board can play falls back to best of 5
        assert_eq!(best_of(&json!({ "results": [[null, null]] }), 0), 5);
        assert_eq!(best_of(&json!({ "results": [[null, null, null, null, null, null, null, null, null]] }), 0), 5);
    }

    #[test]
    fn topics() {
        assert_eq!(parse_topic("tabletennis/b1/m9/update"), Some(("b1", "m9", "update")));
        assert_eq!(parse_topic("tabletennis/b1/update"), Some(("b1", "", "update")));
        assert_eq!(parse_topic("tabletennis/b1/config"), Some(("b1", "", "config")));
        assert_eq!(parse_topic("other/b1/update"), None);
    }

    #[test]
    fn config_expires_after_two_hours() {
        assert_eq!(config_properties().message_expiry_interval, Some(7200));
    }

    #[test]
    fn only_the_linked_board_match_counts() {
        assert_eq!(decide(None, "m1"), Decision::Ignore);
        assert_eq!(decide(Some(&link(None)), "m1"), Decision::Show { fix_match: true });
        assert_eq!(decide(Some(&link(Some("m1"))), "m1"), Decision::Show { fix_match: false });
        assert_eq!(decide(Some(&link(Some("m1"))), "m2"), Decision::Ignore);
    }

    #[test]
    fn a_new_link_ignores_the_old_board_match() {
        let db = db::memory();
        db.save_device("W1", "b1", "Tafel 7").unwrap();
        db.link_board(&link(None)).unwrap();
        db.set_board_match("b1", "m1").unwrap();
        // The next game goes to the board. The board repeats the end of m1: not for this game.
        db.link_board(&Link { game: 4, ..link(None) }).unwrap();
        let l = db.board_link("b1").unwrap().unwrap();
        assert_eq!((l.board_match.as_deref(), l.old_match.as_deref()), (None, Some("m1")));
        assert_eq!(decide(Some(&l), "m1"), Decision::Ignore);
        assert_eq!(decide(Some(&l), "m2"), Decision::Show { fix_match: true });
        // Sent again before the board started a new match: m1 stays the old match.
        db.link_board(&Link { game: 4, ..link(None) }).unwrap();
        let l = db.board_link("b1").unwrap().unwrap();
        assert_eq!(decide(Some(&l), "m1"), Decision::Ignore);
        // Old firmware has no match id in the topic: every update counts, as before.
        let old = Link { old_match: Some(String::new()), ..link(None) };
        assert_eq!(decide(Some(&old), ""), Decision::Show { fix_match: true });
    }

    fn played(games: &[(u8, u8)], points: &str, finished: bool) -> MatchState {
        MatchState { duration_ms: 0, best_of: 5, point_count: 0, games: games.to_vec(), current: (0, 0), games_won: (0, 0), server: 1, first_server: 2, points: points.into(), finished, timeout: None }
    }
    fn shown_at(s: &MatchState, at: i64, finished_at: Option<i64>) -> BoardState {
        BoardState {
            device: "b1".into(),
            sheet: Some("S/1".into()),
            game: Some(3),
            current: s.current,
            games: s.games.clone(),
            server: 1,
            first_server: 2,
            points: s.points.clone(),
            duration_ms: 0,
            timeout: None,
            finished: s.finished,
            at,
            finished_at,
        }
    }
    fn shown(s: &MatchState) -> BoardState {
        shown_at(s, 1000, s.finished.then_some(1000))
    }

    #[test]
    fn sets_of_the_record_against_the_board() {
        let games = [(11, 7), (4, 11), (12, 10), (11, 5)];
        let boxes = result_boxes(&played(&games, "", true), 5);
        assert!(same_sets(&boxes, &games));
        // a set that somebody changed, a set less, a set more
        let mut other = boxes.clone();
        other[3] = json!({ "l": "11", "r": "6" });
        assert!(!same_sets(&other, &games));
        assert!(!same_sets(&boxes, &games[..3]));
        assert!(!same_sets(&result_boxes(&played(&games[..3], "", true), 5), &games));
        // no boxes at all, and boxes that are not objects
        assert!(!same_sets(&Value::Null, &games));
        assert!(same_sets(&json!([null, null]), &[]));
    }

    #[test]
    fn an_undo_after_the_end_opens_the_game_again() {
        let end = played(&[(11, 7), (11, 5), (11, 9)], "000", true);
        let wrote = result_boxes(&end, 5);
        let running = played(&[(11, 7), (11, 5)], "00", false);
        // a running game: the end writes, a point only shows
        assert_eq!(effect(None, &running, &Value::Null, 1000), Effect::Show);
        assert_eq!(effect(Some(&shown(&running)), &running, &Value::Null, 2000), Effect::Show);
        assert_eq!(effect(Some(&shown(&running)), &end, &Value::Null, 2000), Effect::Write);
        assert_eq!(effect(None, &end, &Value::Null, 1000), Effect::Write);
        // the board repeats its end within the undo window: nothing to write again
        assert_eq!(effect(Some(&shown(&end)), &end, &wrote, 10_000), Effect::Show);
        // an undo within 30 s after the end, then the end with another score
        assert_eq!(effect(Some(&shown(&end)), &running, &wrote, 1000 + UNDO_WINDOW_MS), Effect::Reopen);
        let empty = Value::Array(reopen_ops(3, 5)[0].v.as_array().unwrap().clone());
        let end2 = played(&[(11, 7), (11, 5), (12, 10)], "001", true);
        assert_eq!(effect(Some(&shown(&running)), &end2, &empty, 35_000), Effect::Write);
        // the undo message was lost: the new end follows the old end within 30 s
        assert_eq!(effect(Some(&shown(&end)), &end2, &wrote, 20_000), Effect::Write);
        // somebody corrected the result by hand: the board does not touch it
        let mut hand = wrote.clone();
        hand[2] = json!({ "l": "11", "r": "8" });
        assert_eq!(effect(Some(&shown(&end)), &running, &hand, 5000), Effect::Detach);
        assert_eq!(effect(Some(&shown(&end)), &end2, &hand, 5000), Effect::Detach);
        // after 30 s the server stops listening to the board, even if it repeated updates in between
        let repeated = shown_at(&end, 25_000, Some(1000));
        assert_eq!(effect(Some(&repeated), &running, &wrote, 1000 + UNDO_WINDOW_MS + 1), Effect::Detach);
        assert_eq!(effect(Some(&repeated), &end, &wrote, 1000 + UNDO_WINDOW_MS + 1), Effect::Detach);
        assert_eq!(effect(Some(&repeated), &end2, &wrote, 1000 + UNDO_WINDOW_MS + 1), Effect::Detach);
        // legacy state without finished_at falls back to `at`
        let legacy = shown_at(&end, 1000, None);
        assert_eq!(effect(Some(&legacy), &running, &wrote, 1000 + UNDO_WINDOW_MS + 1), Effect::Detach);
    }

    #[test]
    fn a_game_opened_again_has_no_board_result() {
        let ops = reopen_ops(3, 5);
        assert_eq!(ops[0].p, vec![json!("results"), json!(3)]);
        assert_eq!(ops[0].v, json!([{ "l": "", "r": "" }, { "l": "", "r": "" }, { "l": "", "r": "" }, { "l": "", "r": "" }, { "l": "", "r": "" }]));
        assert_eq!((ops[1].p.clone(), ops[1].v.clone()), (vec![json!("boardPlay"), json!(3)], Value::Null));
    }

    #[test]
    fn boxes_from_board() {
        let s = MatchState { duration_ms: 0, best_of: 5, point_count: 0, games: vec![(11, 7), (4, 11), (12, 10), (11, 5)], current: (0, 0), games_won: (3, 1), server: 1, first_server: 2, points: "01".into(), finished: true, timeout: None };
        let v = result_boxes(&s, 5);
        assert_eq!(v[1], json!({ "l": "4", "r": "11" }));
        assert_eq!(v[4], json!({ "l": "", "r": "" }));
    }

    #[test]
    fn board_play_for_the_record() {
        let mut s = MatchState { duration_ms: 90_000, best_of: 5, point_count: 2, games: vec![], current: (1, 1), games_won: (0, 0), server: 2, first_server: 2, points: "01".into(), finished: false, timeout: None };
        assert_eq!(board_play(&s), json!({ "points": "01", "firstServer": 2, "durationMs": 90_000, "timeoutsUsed": null }));
        s.timeout = Some(Timeout { active: false, owner: 0, p1_used: true, p2_used: false, expired: false, deadline: 0 });
        assert_eq!(board_play(&s)["timeoutsUsed"], json!([true, false]));
    }

    #[test]
    fn devices_and_links() {
        let db = db::memory();
        db.save_device("W1", "b1", "Tafel 7").unwrap();
        db.save_device("W1", "b1", "Tafel 8").unwrap();
        assert_eq!(db.devices("W1").unwrap()[0].alias, "Tafel 8");
        assert_eq!(db.touch_device("b1", 5).unwrap(), vec!["W1".to_string()]);
        db.link_board(&link(None)).unwrap();
        db.set_board_match("b1", "m1").unwrap();
        assert_eq!(db.board_link("b1").unwrap().unwrap().board_match.as_deref(), Some("m1"));
        // A new link resets the board match.
        db.link_board(&Link { game: 4, ..link(None) }).unwrap();
        let l = db.board_link("b1").unwrap().unwrap();
        assert_eq!((l.game, l.board_match), (4, None));
        db.delete_device("W1", "b1").unwrap();
        assert!(db.board_link("b1").unwrap().is_none());
    }

    #[test]
    fn the_state_of_a_linked_board_survives_a_restart() {
        let db = db::memory();
        let state = BoardState {
            device: "b1".into(),
            sheet: Some("s1".into()),
            game: Some(2),
            current: (5, 3),
            games: vec![(11, 7)],
            server: 1,
            first_server: 2,
            points: "0010".into(),
            duration_ms: 90_000,
            timeout: Some(Timeout { active: false, owner: 0, p1_used: true, p2_used: false, expired: false, deadline: 0 }),
            finished: false,
            at: 7,
            finished_at: None,
        };
        // No link: nothing to keep.
        db.save_board_state(&state).unwrap();
        assert!(db.board_states().unwrap().is_empty());
        db.link_board(&link(None)).unwrap();
        db.save_board_state(&state).unwrap();
        assert_eq!(db.board_states().unwrap(), vec![("W1".into(), state.clone())]);
        // A new link starts without a state; the end of the link removes it.
        db.link_board(&link(None)).unwrap();
        assert!(db.board_states().unwrap().is_empty());
        db.save_board_state(&state).unwrap();
        db.unlink_board("b1").unwrap();
        assert!(db.board_states().unwrap().is_empty());
        assert!(db.board_link("b1").unwrap().is_none());
        assert!(db.links_of("W1").unwrap().is_empty());
        assert!(db.links_of_game("W1", "S/1", 3).unwrap().is_empty());
    }

    #[test]
    fn unlinking_still_remembers_the_old_board_match() {
        let db = db::memory();
        db.save_device("W1", "b1", "Tafel 7").unwrap();
        db.link_board(&link(None)).unwrap();
        db.set_board_match("b1", "m1").unwrap();
        assert_eq!(db.links_of_game("W1", "S/1", 3).unwrap(), vec!["b1".to_string()]);
        // Unlink (e.g. after 30 s or manual unlink): updates for m1 are now ignored.
        db.unlink_board("b1").unwrap();
        assert!(db.board_link("b1").unwrap().is_none());
        assert_eq!(decide(db.board_link("b1").unwrap().as_ref(), "m1"), Decision::Ignore);
        // When the next game is sent to the board, late repeats of m1 are STILL ignored.
        db.link_board(&Link { game: 4, ..link(None) }).unwrap();
        let l = db.board_link("b1").unwrap().unwrap();
        assert_eq!((l.board_match.as_deref(), l.old_match.as_deref()), (None, Some("m1")));
        assert_eq!(decide(Some(&l), "m1"), Decision::Ignore);
        assert_eq!(decide(Some(&l), "m2"), Decision::Show { fix_match: true });
    }

    fn men_sheet() -> Value {
        json!({
            "matchSystemId": 2,
            "tables": [{ "device": "b1" }, { "device": "b2" }],
            "home": {
                "clubId": "WVL154",
                "forfeit": false,
                "players": [
                    { "name": "VANDENBUSSCHE Pieter" },
                    { "name": "DEBRUYNE Jonas" },
                    { "name": "VAN DEN BROECK Anne-Sophie" },
                    { "name": "VERHAEGHE Bram" }
                ],
                "doubles": [],
                "substitutes": []
            },
            "away": {
                "clubId": "WVL094",
                "forfeit": false,
                "players": [
                    { "name": "OSTYN Kevin" },
                    { "name": "CLAEYS Lander" },
                    { "name": "VANNESTE Thomas" },
                    { "name": "DEPREZ Sander" }
                ],
                "doubles": [],
                "substitutes": []
            },
            "results": vec![json!([]); 16],
        })
    }

    #[test]
    fn next_game_picks_first_empty_game_on_table() {
        let win = json!([{ "l": "11", "r": "5" }, { "l": "11", "r": "5" }, { "l": "11", "r": "5" }]);
        let wo = json!([{ "l": "", "r": "WO" }]);
        let mut doc = men_sheet();
        // Start of evening: table 0 -> game 0, table 1 -> game 1
        assert_eq!(next_game_on_table(&doc, 0), Some(0));
        assert_eq!(next_game_on_table(&doc, 1), Some(1));
        assert_eq!(table_device(&doc, 0), Some("b1"));
        assert_eq!(table_device(&doc, 1), Some("b2"));
        // Game 0 finished -> table 0 moves to game 2; table 1 still on game 1
        doc["results"][0] = win.clone();
        assert_eq!(next_game_on_table(&doc, 0), Some(2));
        assert_eq!(next_game_on_table(&doc, 1), Some(1));
        // Game 2 already marked WO -> skips to game 4
        doc["results"][2] = wo;
        assert_eq!(next_game_on_table(&doc, 0), Some(4));
        // Partial manual score on game 4 -> do not auto-send over manual entry
        doc["results"][4] = json!([{ "l": "11", "r": "8" }]);
        assert_eq!(next_game_on_table(&doc, 0), None);
        // Locked, forfeit, or 21-point system -> never auto-send
        let mut locked = men_sheet();
        locked["vttlLocked"] = json!(true);
        assert_eq!(next_game_on_table(&locked, 0), None);
        let mut ff = men_sheet();
        ff["away"]["forfeit"] = json!(true);
        assert_eq!(next_game_on_table(&ff, 0), None);
        let mut old21 = men_sheet();
        old21["matchSystemId"] = json!(1);
        assert_eq!(next_game_on_table(&old21, 0), None);
        // All games on table 0 finished -> None
        let mut done = men_sheet();
        for gi in (0..16).step_by(2) {
            done["results"][gi] = win.clone();
        }
        assert_eq!(next_game_on_table(&done, 0), None);
        assert_eq!(next_game_on_table(&done, 1), Some(1));
    }

    #[test]
    fn player_names_match_web_client() {
        assert_eq!(split_name("DEBRUYNE Jonas"), ("Jonas".into(), "DEBRUYNE".into()));
        assert_eq!(split_name("VAN DEN BROECK Anne-Sophie"), ("Anne-Sophie".into(), "VAN DEN BROECK".into()));
        assert_eq!(split_name("Jonas Debruyne"), ("Jonas".into(), "Debruyne".into()));
        assert_eq!(split_name("Jan"), ("".into(), "Jan".into()));
        assert_eq!(split_name(""), ("".into(), "".into()));

        // Men game 0 is D (idx 3: VERHAEGHE Bram) vs X (idx 1: CLAEYS Lander)
        let doc = men_sheet();
        let (p1, p2) = game_names(&doc, 0).unwrap();
        assert_eq!(p1, Names { first: "Bram".into(), last: "VERHAEGHE".into() });
        assert_eq!(p2, Names { first: "Lander".into(), last: "CLAEYS".into() });
        // Men game 1 is C (idx 2: VAN DEN BROECK Anne-Sophie) vs W (idx 0: OSTYN Kevin)
        let (p1, p2) = game_names(&doc, 1).unwrap();
        assert_eq!(p1, Names { first: "Anne-Sophie".into(), last: "VAN DEN BROECK".into() });
        assert_eq!(p2, Names { first: "Kevin".into(), last: "OSTYN".into() });

        // Women system 4: game 6 is the double (slot 3 vs slot 3)
        let mut women = json!({
            "matchSystemId": 4,
            "home": {
                "players": [{ "name": "PEETERS Els" }, { "name": "JANSSENS An" }, { "name": "SMETS Bea" }],
                "doubles": ["1/3"],
            },
            "away": {
                "players": [{ "name": "MAES Sofie" }, { "name": "JACOBS Lotte" }, { "name": "WILLEMS Kim" }],
                "doubles": [""],
            },
            "results": vec![json!([]); 10],
        });
        let (p1, p2) = game_names(&women, 6).unwrap();
        // Double: top line (last) = player 1 surname, bottom line (first) = player 2 surname
        assert_eq!(p1, Names { last: "PEETERS".into(), first: "SMETS".into() });
        // Unchosen double falls back to "Dubbel"
        assert_eq!(p2, Names { last: "Dubbel".into(), first: "".into() });
        // Once away double is picked, both surnames appear
        women["away"]["doubles"][0] = json!("2/3");
        let (_, p2) = game_names(&women, 6).unwrap();
        assert_eq!(p2, Names { last: "JACOBS".into(), first: "WILLEMS".into() });
    }

    #[test]
    fn auto_send_persists_and_cleans_up() {
        let db = db::memory();
        db.save_device("W1", "b1", "Tafel 1").unwrap();
        let row = AutoSendRow {
            club: "W1".into(),
            account: "jan".into(),
            info: AutoSend { device: "b1".into(), sheet: "S/1".into(), game: 2, send_at: 180_000 },
        };
        db.save_auto_send(&row).unwrap();
        assert_eq!(db.auto_sends().unwrap(), vec![row.clone()]);
        assert_eq!(db.auto_sends_of("W1").unwrap(), vec![row.info.clone()]);
        assert!(db.auto_sends_of("W2").unwrap().is_empty());
        // Unlinking the finished game keeps the pending auto-send intact.
        db.link_board(&link(None)).unwrap();
        db.unlink_board("b1").unwrap();
        assert_eq!(db.auto_sends_of("W1").unwrap(), vec![row.info.clone()]);
        // Deleting the device removes its pending auto-send too.
        db.delete_device("W1", "b1").unwrap();
        assert!(db.auto_sends().unwrap().is_empty());
    }

    fn test_app() -> Arc<App> {
        let db = Arc::new(db::memory());
        let key = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [7u8; 32]);
        Arc::new(App {
            tabt: crate::tabt::Tabt::new("http://127.0.0.1:1".into(), None),
            db,
            crypto: crate::crypto::Crypto::load(Some(key), std::path::Path::new("/nonexistent")).unwrap(),
            cookie_secure: false,
            upload_enabled: false,
            events: tokio::sync::broadcast::channel(32).0,
            boards: Boards {
                client: None,
                live: Mutex::new(HashMap::new()),
                auto_send: Mutex::new(HashMap::new()),
                auto_send_seq: AtomicU64::new(1),
            },
            uploads: crate::uploader::Uploads::default(),
            watchers: crate::poller::Watchers::default(),
            mirror: crate::mirror::MirrorState::default(),
        })
    }

    #[tokio::test]
    async fn auto_send_lifecycle_and_recheck() {
        let app = test_app();
        let mut rx = app.events.subscribe();
        app.db.save_device("W1", "b1", "Tafel 1").unwrap();
        let mut doc = men_sheet();
        let win = json!([{ "l": "11", "r": "5" }, { "l": "11", "r": "5" }, { "l": "11", "r": "5" }]);
        doc["results"][0] = win.clone();
        app.db.create_sheet("W1", &crate::sheets::Sheet { id: "S/1".into(), rev: 1, day: "2026-12-11".into(), season: 27, doc }, "jan").unwrap();

        let l0 = Link { game: 0, ..link(None) };
        app.db.link_board(&l0).unwrap();
        plan_auto_send(&app, &l0, 10_000).unwrap();

        // Scheduled for game 2 at 10_000 + 180_000 and broadcast to browsers.
        assert_eq!(
            app.db.auto_sends_of("W1").unwrap(),
            vec![AutoSend { device: "b1".into(), sheet: "S/1".into(), game: 2, send_at: 10_000 + AUTO_SEND_DELAY_MS }]
        );
        let (_, ev) = rx.try_recv().unwrap();
        let ev: Value = serde_json::from_str(&ev).unwrap();
        assert_eq!(ev["type"], "board");
        assert_eq!(ev["autoSend"]["game"], 2);
        assert_eq!(ev["autoSend"]["sendAt"], 10_000 + AUTO_SEND_DELAY_MS);

        // Detaching the finished game after the 30s undo window does NOT cancel the auto-send.
        detach(&app, "W1", "b1", None).unwrap();
        let (_, ev) = rx.try_recv().unwrap();
        let ev: Value = serde_json::from_str(&ev).unwrap();
        assert_eq!(ev["state"], Value::Null);
        assert!(ev.get("autoSend").is_none());
        assert_eq!(app.db.auto_sends_of("W1").unwrap().len(), 1);

        // Correcting a set score in game 0 keeps the countdown for game 2 alive.
        let fix0 = vec![Op { p: vec![json!("results"), json!(0), json!(0)], v: json!({ "l": "11", "r": "6" }) }];
        app.db.apply_ops("W1", "S/1", "c1", 1, &fix0, "jan").unwrap();
        recheck_auto_sends(&app, "W1", "S/1").unwrap();
        assert_eq!(app.db.auto_sends_of("W1").unwrap().len(), 1);

        // Entering a manual score (e.g. WO) in game 2 cancels the auto-send for game 2.
        let wo2 = vec![Op { p: vec![json!("results"), json!(2)], v: json!([{ "l": "", "r": "WO" }]) }];
        app.db.apply_ops("W1", "S/1", "c1", 2, &wo2, "jan").unwrap();
        recheck_auto_sends(&app, "W1", "S/1").unwrap();
        assert!(app.db.auto_sends_of("W1").unwrap().is_empty());
        let (_, ev) = rx.try_recv().unwrap();
        let ev: Value = serde_json::from_str(&ev).unwrap();
        assert_eq!(ev["autoSend"], Value::Null);

        // Planning again now targets game 4; unassigning b1 from table 0 cancels it.
        plan_auto_send(&app, &Link { game: 2, ..link(None) }, 20_000).unwrap();
        assert_eq!(app.db.auto_sends_of("W1").unwrap()[0].game, 4);
        let _ = rx.try_recv();
        let clear_table = vec![Op { p: vec![json!("tables"), json!(0), json!("device")], v: Value::Null }];
        app.db.apply_ops("W1", "S/1", "c1", 3, &clear_table, "jan").unwrap();
        recheck_auto_sends(&app, "W1", "S/1").unwrap();
        assert!(app.db.auto_sends_of("W1").unwrap().is_empty());
        let (_, ev) = rx.try_recv().unwrap();
        let ev: Value = serde_json::from_str(&ev).unwrap();
        assert_eq!(ev["autoSend"], Value::Null);
    }
}
