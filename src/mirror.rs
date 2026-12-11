//! Durable SQLite mirror of VTTL matches and division standings, with lifecycle-aware
//! background revalidation and WebSocket delta push.
//!
//! Design goals:
//! - Serve every previously seen week, day, match, or ranking immediately from SQLite (< 5 ms),
//!   even across server restarts (no 30-day purge of match history).
//! - Refresh in the background according to each scope's match lifecycle:
//!   - Live match evening: 60 s (real-time away & division scores; home sheets are 0 ms via WS/MQTT).
//!   - Recently played, unvalidated: 15 min.
//!   - Past, all matches validated/locked: 24 hours.
//!   - Future schedule: 30 min (within 7 days) or 6 hours (further out).
//! - Push WebSocket deltas (`vttl`, `division`, `ranking`) ONLY when a background check detects
//!   an actual content-hash change, so immediate DB responses never leave users stuck on stale UI.

use crate::api::{game_winners, match_rows, same_club};
use crate::app::App;
use crate::db::Db;
use crate::tabt::{Creds, MatchDetails, RankingEntry, TeamMatch, now_ms};
use crate::when::{days_from_civil, local_day, local_unix};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;

pub const MIGRATION: &str = "
    CREATE TABLE IF NOT EXISTS vttl_match(
        season              INTEGER NOT NULL,
        match_id            TEXT    NOT NULL,
        division_id         INTEGER NOT NULL,
        week                TEXT    NOT NULL,
        date                TEXT    NOT NULL,
        home_club           TEXT    NOT NULL,
        away_club           TEXT    NOT NULL,
        is_validated        INTEGER NOT NULL DEFAULT 0,
        is_locked           INTEGER NOT NULL DEFAULT 0,
        is_forfeited        INTEGER NOT NULL DEFAULT 0,
        is_withdrawn        INTEGER NOT NULL DEFAULT 0,
        is_bye              INTEGER NOT NULL DEFAULT 0,
        match_system        INTEGER,
        games               TEXT,
        head_json           TEXT    NOT NULL,
        details_json        TEXT,
        head_hash           TEXT    NOT NULL,
        details_hash        TEXT,
        head_fetched_at     INTEGER NOT NULL,
        details_fetched_at  INTEGER,
        PRIMARY KEY (season, match_id)
    );
    CREATE INDEX IF NOT EXISTS vttl_match_home ON vttl_match(season, home_club, date);
    CREATE INDEX IF NOT EXISTS vttl_match_away ON vttl_match(season, away_club, date);
    CREATE INDEX IF NOT EXISTS vttl_match_div  ON vttl_match(season, division_id, week);

    CREATE TABLE IF NOT EXISTS vttl_ranking(
        division_id   INTEGER PRIMARY KEY,
        season        INTEGER NOT NULL,
        ranking_json  TEXT    NOT NULL,
        content_hash  TEXT    NOT NULL,
        fetched_at    INTEGER NOT NULL,
        checked_at    INTEGER NOT NULL
    );

    CREATE TABLE IF NOT EXISTS vttl_sync(
        scope       TEXT PRIMARY KEY,
        checked_at  INTEGER NOT NULL,
        changed_at  INTEGER NOT NULL
    );";

// ---------------------------------------------------------------- freshness tiers

pub const TTL_LIVE: Duration = Duration::from_secs(60);
pub const TTL_LIVE_CLUB_RANK: Duration = Duration::from_secs(5 * 60);
pub const TTL_UNVALIDATED: Duration = Duration::from_secs(15 * 60);
pub const TTL_FUTURE_SOON: Duration = Duration::from_secs(30 * 60);
pub const TTL_FUTURE_FAR: Duration = Duration::from_secs(24 * 3600);
/// Past validated weeks: demand-driven background diff at most once per 7 days.
pub const TTL_FINAL_PAST: Duration = Duration::from_secs(7 * 24 * 3600);
pub const TTL_SEASON_LIVE: Duration = Duration::from_secs(10 * 60);

const OPEN_BEFORE: i64 = 15 * 60;
const CLOSE_AFTER: i64 = 5 * 3600;

/// Normalizes a VTTL club id for indexing ("Vl-B234" -> "VLB234").
pub fn norm_club(c: &str) -> String {
    c.chars().filter(|ch| *ch != '-').collect::<String>().to_uppercase()
}

fn hash_str(s: &str) -> String {
    let digest = Sha256::digest(s.as_bytes());
    // 16 bytes (32 hex chars) is plenty for change detection.
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// A match that will virtually never change on VTTL anymore.
pub fn is_match_final(m: &TeamMatch) -> bool {
    m.is_validated || m.is_locked || m.is_bye || m.is_home_withdrawn || m.is_away_withdrawn
}

/// Days between two "YYYY-MM-DD" strings (`a - b`), or None if malformed.
fn day_diff(a: &str, b: &str) -> Option<i64> {
    let parse = |s: &str| {
        let mut p = s.split('-').map(|x| x.parse::<i64>().ok());
        Some(days_from_civil(p.next()??, p.next()??, p.next()??))
    };
    Some(parse(a)? - parse(b)?)
}

/// True when `now_s` falls inside the active match-evening window of `day` for `matches`
/// (from 15 min before the first start to 5 h after the last start).
fn in_evening_window(day: &str, matches: &[&TeamMatch], now_s: i64) -> bool {
    let starts: Vec<i64> = matches.iter().filter_map(|m| local_unix(day, &m.time)).collect();
    let first = starts.iter().copied().min().or_else(|| local_unix(day, "09:00")).unwrap_or(0);
    let last = starts.iter().copied().max().or_else(|| local_unix(day, "19:00")).unwrap_or(0);
    now_s >= first - OPEN_BEFORE && now_s <= last + CLOSE_AFTER
}

/// Revalidation cooldown for a group of matches (e.g. a division week or a club day).
pub fn matches_ttl(matches: &[TeamMatch], now_s: i64) -> Duration {
    let today = local_day(now_s);
    let yesterday = local_day(now_s - 86400);
    let active: Vec<&TeamMatch> = matches.iter().filter(|m| !m.is_bye && !m.date.is_empty()).collect();
    if active.is_empty() {
        return TTL_FUTURE_FAR;
    }

    // Any unvalidated match today?
    let today_open: Vec<&TeamMatch> = active.iter().copied().filter(|m| m.date == today && !is_match_final(m)).collect();
    if !today_open.is_empty() {
        return if in_evening_window(&today, &today_open, now_s) { TTL_LIVE } else { TTL_UNVALIDATED };
    }

    // Any unvalidated match yesterday? (Still within evening spillover / morning verification.)
    let yest_open: Vec<&TeamMatch> = active.iter().copied().filter(|m| m.date == yesterday && !is_match_final(m)).collect();
    if !yest_open.is_empty() {
        return if in_evening_window(&yesterday, &yest_open, now_s) { TTL_LIVE } else { TTL_UNVALIDATED };
    }

    // Any other past/today match that is still not validated/locked?
    let any_past_open = active.iter().any(|m| m.date <= today && !is_match_final(m));
    if any_past_open {
        return TTL_UNVALIDATED;
    }

    // All past/today matches are final. Are there any future matches in this scope?
    let min_future = active.iter().map(|m| m.date.as_str()).filter(|d| *d > today.as_str()).min();
    if let Some(d) = min_future {
        return match day_diff(d, &today) {
            Some(diff) if diff <= 7 => TTL_FUTURE_SOON,
            _ => TTL_FUTURE_FAR,
        };
    }

    // Strictly in the past (or today & already validated): if max date is < yesterday, it is past final.
    let max_date = active.iter().map(|m| m.date.as_str()).max().unwrap_or("");
    if max_date < yesterday.as_str() {
        TTL_FINAL_PAST
    } else {
        TTL_UNVALIDATED
    }
}

/// Revalidation cooldown for a club's full season list.
pub fn club_season_ttl(summaries: &[MatchSummary], now_s: i64) -> Duration {
    let today = local_day(now_s);
    let yesterday = local_day(now_s - 86400);
    let has_recent_open = summaries
        .iter()
        .any(|s| !s.m.is_bye && (s.m.date == today || s.m.date == yesterday) && !is_match_final(&s.m));
    if has_recent_open {
        return TTL_SEASON_LIVE;
    }
    let has_past_open = summaries.iter().any(|s| !s.m.is_bye && !s.m.date.is_empty() && s.m.date < today && !is_match_final(&s.m));
    if has_past_open {
        return TTL_UNVALIDATED;
    }
    // Current upcoming week (within 7 days) vs quiet season: check weekly on demand.
    let min_future = summaries.iter().filter(|s| !s.m.is_bye && s.m.date > today).map(|s| s.m.date.as_str()).min();
    if let Some(d) = min_future
        && matches!(day_diff(d, &today), Some(diff) if diff <= 7)
    {
        return TTL_FUTURE_FAR; // 24 h for upcoming week schedule shifts
    }
    TTL_FINAL_PAST
}

/// Revalidation cooldown for a division's standings, based on the division's known matches.
pub fn ranking_ttl(matches: &[TeamMatch], now_s: i64, on_division_page: bool) -> Duration {
    if matches.is_empty() {
        return if on_division_page { TTL_LIVE } else { TTL_LIVE_CLUB_RANK };
    }
    let today = local_day(now_s);
    let yesterday = local_day(now_s - 86400);
    let active: Vec<&TeamMatch> = matches.iter().filter(|m| !m.is_bye && !m.date.is_empty()).collect();

    let today_open: Vec<&TeamMatch> = active.iter().copied().filter(|m| m.date == today && !is_match_final(m)).collect();
    if !today_open.is_empty() && in_evening_window(&today, &today_open, now_s) {
        return if on_division_page { TTL_LIVE } else { TTL_LIVE_CLUB_RANK };
    }
    let yest_open: Vec<&TeamMatch> = active.iter().copied().filter(|m| m.date == yesterday && !is_match_final(m)).collect();
    if !yest_open.is_empty() && in_evening_window(&yesterday, &yest_open, now_s) {
        return if on_division_page { TTL_LIVE } else { TTL_LIVE_CLUB_RANK };
    }
    if active.iter().any(|m| m.date <= today && !is_match_final(m)) {
        return TTL_UNVALIDATED;
    }
    TTL_FUTURE_FAR
}

// ---------------------------------------------------------------- types & storage

/// Lightweight match row from SQLite (head + precomputed `match_system` & `games`, no `details_json` parsed).
#[derive(Debug, Clone)]
pub struct MatchSummary {
    pub m: TeamMatch,
    pub match_system: Option<i64>,
    pub games: Option<String>,
}

/// Full match from SQLite with its exact per-match VTTL fetch timestamp (Unix ms).
#[derive(Debug, Clone)]
pub struct MirrorMatch {
    pub m: TeamMatch,
    pub fetched_at: i64,
}

impl Db {
    /// Inserts or updates VTTL matches in a single transaction, guarding against older timestamps
    /// overwriting newer data and preserving `details_json` on calendar-only (details=None) updates.
    /// Returns the matches whose content actually changed.
    pub fn upsert_matches(&self, season: i64, fetched_at: i64, matches: &[TeamMatch]) -> Result<Vec<TeamMatch>> {
        if matches.is_empty() {
            return Ok(Vec::new());
        }
        // Deduplicate by match_id (VTTL returns intra-club derbies twice).
        let mut seen = HashSet::new();
        let unique: Vec<&TeamMatch> = matches.iter().filter(|m| !m.match_id.is_empty() && seen.insert(m.match_id.as_str())).collect();

        let mut c = self.conn();
        let tx = c.transaction()?;
        let mut changed = Vec::new();

        for m in unique {
            let head_only = TeamMatch { details: None, ..m.clone() };
            let head_json = serde_json::to_string(&head_only)?;
            let head_hash = hash_str(&head_json);

            let (details_json, details_hash, match_system, games) = match &m.details {
                Some(d) => {
                    let dj = serde_json::to_string(d)?;
                    let dh = hash_str(&dj);
                    let ms = (d.match_system != 0).then_some(d.match_system);
                    let gw = game_winners(d);
                    (Some(dj), Some(dh), ms, gw)
                }
                None => (None, None, None, None),
            };

            let home_norm = norm_club(&m.home_club);
            let away_norm = norm_club(&m.away_club);
            let is_forfeited = m.is_home_forfeited || m.is_away_forfeited;
            let is_withdrawn = m.is_home_withdrawn || m.is_away_withdrawn;

            let existing: Option<(String, Option<String>, i64, Option<i64>, Option<String>)> = tx
                .query_row(
                    "SELECT head_hash, details_hash, head_fetched_at, details_fetched_at, details_json
                     FROM vttl_match WHERE season = ?1 AND match_id = ?2",
                    params![season, m.match_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;

            match existing {
                None => {
                    tx.execute(
                        "INSERT INTO vttl_match(
                            season, match_id, division_id, week, date, home_club, away_club,
                            is_validated, is_locked, is_forfeited, is_withdrawn, is_bye,
                            match_system, games, head_json, details_json,
                            head_hash, details_hash, head_fetched_at, details_fetched_at
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
                        params![
                            season,
                            m.match_id,
                            m.division_id,
                            m.week,
                            m.date,
                            home_norm,
                            away_norm,
                            m.is_validated,
                            m.is_locked,
                            is_forfeited,
                            is_withdrawn,
                            m.is_bye,
                            match_system,
                            games,
                            head_json,
                            details_json,
                            head_hash,
                            details_hash,
                            fetched_at,
                            details_json.as_ref().map(|_| fetched_at),
                        ],
                    )?;
                    changed.push(m.clone());
                }
                Some((old_head_hash, old_details_hash, old_head_at, old_details_at, old_details_json)) => {
                    let update_head = fetched_at >= old_head_at;
                    let update_details = details_json.is_some() && fetched_at >= old_details_at.unwrap_or(0);
                    if !update_head && !update_details {
                        continue;
                    }
                    let head_changed = update_head && head_hash != old_head_hash;
                    let details_changed = update_details && details_hash != old_details_hash;

                    if update_head && update_details {
                        tx.execute(
                            "UPDATE vttl_match SET
                                division_id = ?3, week = ?4, date = ?5, home_club = ?6, away_club = ?7,
                                is_validated = ?8, is_locked = ?9, is_forfeited = ?10, is_withdrawn = ?11, is_bye = ?12,
                                match_system = ?13, games = ?14, head_json = ?15, details_json = ?16,
                                head_hash = ?17, details_hash = ?18, head_fetched_at = ?19, details_fetched_at = ?19
                             WHERE season = ?1 AND match_id = ?2",
                            params![
                                season,
                                m.match_id,
                                m.division_id,
                                m.week,
                                m.date,
                                home_norm,
                                away_norm,
                                m.is_validated,
                                m.is_locked,
                                is_forfeited,
                                is_withdrawn,
                                m.is_bye,
                                match_system,
                                games,
                                head_json,
                                details_json,
                                head_hash,
                                details_hash,
                                fetched_at,
                            ],
                        )?;
                    } else if update_head {
                        tx.execute(
                            "UPDATE vttl_match SET
                                division_id = ?3, week = ?4, date = ?5, home_club = ?6, away_club = ?7,
                                is_validated = ?8, is_locked = ?9, is_forfeited = ?10, is_withdrawn = ?11, is_bye = ?12,
                                head_json = ?13, head_hash = ?14, head_fetched_at = ?15
                             WHERE season = ?1 AND match_id = ?2",
                            params![
                                season,
                                m.match_id,
                                m.division_id,
                                m.week,
                                m.date,
                                home_norm,
                                away_norm,
                                m.is_validated,
                                m.is_locked,
                                is_forfeited,
                                is_withdrawn,
                                m.is_bye,
                                head_json,
                                head_hash,
                                fetched_at,
                            ],
                        )?;
                    } else if update_details {
                        tx.execute(
                            "UPDATE vttl_match SET
                                match_system = ?3, games = ?4, details_json = ?5, details_hash = ?6, details_fetched_at = ?7
                             WHERE season = ?1 AND match_id = ?2",
                            params![season, m.match_id, match_system, games, details_json, details_hash, fetched_at],
                        )?;
                    }

                    if head_changed || details_changed {
                        let mut out = m.clone();
                        if out.details.is_none()
                            && let Some(dj) = old_details_json
                        {
                            out.details = serde_json::from_str(&dj).ok();
                        }
                        changed.push(out);
                    }
                }
            }
        }

        tx.commit()?;
        Ok(changed)
    }

    /// Lightweight match list for a club in a season (never reads `details_json`).
    pub fn club_match_summaries(&self, season: i64, club: &str) -> Result<Vec<MatchSummary>> {
        let norm = norm_club(club);
        let c = self.conn();
        let mut st = c.prepare(
            "SELECT head_json, match_system, games
             FROM vttl_match
             WHERE season = ?1 AND (home_club = ?2 OR away_club = ?2)",
        )?;
        let rows = st.query_map(params![season, norm], |r| {
            let head: String = r.get(0)?;
            let match_system: Option<i64> = r.get(1)?;
            let games: Option<String> = r.get(2)?;
            Ok((head, match_system, games))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (head, match_system, games) = row?;
            if let Ok(m) = serde_json::from_str::<TeamMatch>(&head) {
                out.push(MatchSummary { m, match_system, games });
            }
        }
        Ok(out)
    }

    /// Full matches (with details) of a club on a single day.
    pub fn club_day_matches(&self, season: i64, club: &str, day: &str) -> Result<Vec<MirrorMatch>> {
        let norm = norm_club(club);
        let c = self.conn();
        let mut st = c.prepare(
            "SELECT head_json, details_json, head_fetched_at, details_fetched_at
             FROM vttl_match
             WHERE season = ?1 AND date = ?2 AND (home_club = ?3 OR away_club = ?3)",
        )?;
        collect_mirror_matches(&mut st, params![season, day, norm])
    }

    /// Single match lookup by primary key (shared across clubs and divisions).
    pub fn match_by_id(&self, season: i64, match_id: &str) -> Result<Option<MirrorMatch>> {
        let c = self.conn();
        let row = c
            .query_row(
                "SELECT head_json, details_json, head_fetched_at, details_fetched_at
                 FROM vttl_match WHERE season = ?1 AND match_id = ?2",
                params![season, match_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.and_then(|(h, d, ha, da)| decode_mirror_match(&h, d.as_deref(), ha, da)))
    }

    /// Division calendar heads (all weeks, no details_json parsed).
    pub fn division_calendar_matches(&self, season: i64, division_id: i64) -> Result<Vec<TeamMatch>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT head_json FROM vttl_match WHERE season = ?1 AND division_id = ?2")?;
        let rows = st.query_map(params![season, division_id], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(m) = serde_json::from_str::<TeamMatch>(&row?) {
                out.push(m);
            }
        }
        Ok(out)
    }

    /// Full matches (with details) of a division in one week.
    pub fn division_week_matches(&self, season: i64, division_id: i64, week: &str) -> Result<Vec<MirrorMatch>> {
        let c = self.conn();
        let mut st = c.prepare(
            "SELECT head_json, details_json, head_fetched_at, details_fetched_at
             FROM vttl_match
             WHERE season = ?1 AND division_id = ?2 AND week = ?3",
        )?;
        collect_mirror_matches(&mut st, params![season, division_id, week])
    }

    /// Checks whether a player (VTTL UniqueIndex) appears in any mirrored match of `club`.
    pub fn mirror_has_player(&self, season: i64, club: &str, unique_index: i64) -> Result<bool> {
        let norm = norm_club(club);
        let c = self.conn();
        Ok(c.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM vttl_match m, json_each(m.details_json, '$.homePlayers') p
                 WHERE m.season = ?1 AND (m.home_club = ?2 OR m.away_club = ?2)
                   AND m.details_json IS NOT NULL AND json_extract(p.value, '$.uniqueIndex') = ?3
                UNION ALL
                SELECT 1 FROM vttl_match m, json_each(m.details_json, '$.awayPlayers') p
                 WHERE m.season = ?1 AND (m.home_club = ?2 OR m.away_club = ?2)
                   AND m.details_json IS NOT NULL AND json_extract(p.value, '$.uniqueIndex') = ?3)",
            params![season, norm, unique_index],
            |r| r.get(0),
        )?)
    }

    /// Upserts division standings. Returns `true` if the standings actually changed.
    pub fn upsert_ranking(&self, season: i64, division_id: i64, fetched_at: i64, ranking: &[RankingEntry]) -> Result<bool> {
        let json = serde_json::to_string(ranking)?;
        let hash = hash_str(&json);
        let c = self.conn();
        let existing: Option<(String, i64)> = c
            .query_row(
                "SELECT content_hash, fetched_at FROM vttl_ranking WHERE division_id = ?1",
                params![division_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match existing {
            None => {
                c.execute(
                    "INSERT INTO vttl_ranking(division_id, season, ranking_json, content_hash, fetched_at, checked_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                    params![division_id, season, json, hash, fetched_at],
                )?;
                Ok(true)
            }
            Some((old_hash, old_at)) => {
                if fetched_at < old_at {
                    return Ok(false);
                }
                let changed = hash != old_hash;
                c.execute(
                    "UPDATE vttl_ranking SET season = ?2, ranking_json = ?3, content_hash = ?4, fetched_at = ?5, checked_at = ?5
                     WHERE division_id = ?1",
                    params![division_id, season, json, hash, fetched_at],
                )?;
                Ok(changed)
            }
        }
    }

    /// Returns `(fetched_at_ms, checked_at_ms, ranking)`.
    pub fn get_ranking(&self, division_id: i64) -> Result<Option<(i64, i64, Vec<RankingEntry>)>> {
        let c = self.conn();
        let row = c
            .query_row(
                "SELECT fetched_at, checked_at, ranking_json FROM vttl_ranking WHERE division_id = ?1",
                params![division_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)),
            )
            .optional()?;
        Ok(match row {
            Some((f, ch, body)) => Some((f, ch, serde_json::from_str(&body)?)),
            None => None,
        })
    }

    /// Returns `(checked_at_ms, changed_at_ms)` for a sync scope.
    pub fn get_sync(&self, scope: &str) -> Result<Option<(i64, i64)>> {
        let c = self.conn();
        Ok(c.query_row("SELECT checked_at, changed_at FROM vttl_sync WHERE scope = ?1", params![scope], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    }

    pub fn touch_sync(&self, scope: &str, checked_at: i64, changed: bool) -> Result<()> {
        let c = self.conn();
        if changed {
            c.execute(
                "INSERT INTO vttl_sync(scope, checked_at, changed_at) VALUES (?1, ?2, ?2)
                 ON CONFLICT(scope) DO UPDATE SET checked_at = MAX(checked_at, excluded.checked_at), changed_at = MAX(changed_at, excluded.changed_at)",
                params![scope, checked_at],
            )?;
        } else {
            c.execute(
                "INSERT INTO vttl_sync(scope, checked_at, changed_at) VALUES (?1, ?2, 0)
                 ON CONFLICT(scope) DO UPDATE SET checked_at = MAX(checked_at, excluded.checked_at)",
                params![scope, checked_at],
            )?;
        }
        Ok(())
    }
}

fn decode_mirror_match(head_json: &str, details_json: Option<&str>, head_at: i64, details_at: Option<i64>) -> Option<MirrorMatch> {
    let mut m: TeamMatch = serde_json::from_str(head_json).ok()?;
    if let Some(dj) = details_json {
        m.details = serde_json::from_str::<MatchDetails>(dj).ok();
    }
    let fetched_at = details_at.unwrap_or(head_at).max(head_at);
    Some(MirrorMatch { m, fetched_at })
}

fn collect_mirror_matches<P: rusqlite::Params>(st: &mut rusqlite::Statement<'_>, p: P) -> Result<Vec<MirrorMatch>> {
    let rows = st.query_map(p, |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, Option<i64>>(3)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (h, d, ha, da) = row?;
        if let Some(mm) = decode_mirror_match(&h, d.as_deref(), ha, da) {
            out.push(mm);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- revalidator state

#[derive(Default)]
pub struct MirrorState {
    /// Scopes currently being refreshed in the background (deduplication).
    bg_inflight: Mutex<HashSet<String>>,
    /// Cold scopes currently waiting on their first VTTL fetch (request coalescing).
    cold_inflight: Mutex<HashMap<String, Arc<Notify>>>,
}

struct BgGuard<'a> {
    state: &'a MirrorState,
    scope: String,
}
impl Drop for BgGuard<'_> {
    fn drop(&mut self) {
        self.state.bg_inflight.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.scope);
    }
}

struct ColdGuard<'a> {
    state: &'a MirrorState,
    scope: String,
    notify: Arc<Notify>,
}
impl Drop for ColdGuard<'_> {
    fn drop(&mut self) {
        self.state.cold_inflight.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.scope);
        self.notify.notify_waiters();
    }
}

impl MirrorState {
    fn try_start_bg(&self, scope: &str) -> bool {
        self.bg_inflight.lock().unwrap().insert(scope.to_string())
    }
}

// ---------------------------------------------------------------- scope helpers

pub fn scope_club_season(season: i64, club: &str) -> String {
    format!("club_season:{season}:{}", norm_club(club))
}
pub fn scope_club_day(season: i64, club: &str, day: &str) -> String {
    format!("club_day:{season}:{}:{day}", norm_club(club))
}
pub fn scope_div_cal(season: i64, division_id: i64) -> String {
    format!("div_cal:{season}:{division_id}")
}
pub fn scope_div_week(season: i64, division_id: i64, week: &str) -> String {
    format!("div_week:{season}:{division_id}:{week}")
}
pub fn scope_div_rank(division_id: i64) -> String {
    format!("div_rank:{division_id}")
}

fn is_stale(checked_at_ms: i64, ttl: Duration) -> bool {
    let age_ms = (now_ms() - checked_at_ms).max(0) as u64;
    age_ms >= ttl.as_millis() as u64
}

/// Runs a cold fetch coalesced per `scope`: concurrent cold callers wait for the first one.
async fn coalesce_cold<F, Fut>(app: &Arc<App>, scope: &str, fetch: F) -> Result<()>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    loop {
        let waiter = {
            let mut map = app.mirror.cold_inflight.lock().unwrap();
            if let Some(n) = map.get(scope) {
                Some(n.clone())
            } else {
                let n = Arc::new(Notify::new());
                map.insert(scope.to_string(), n);
                None
            }
        };
        if let Some(n) = waiter {
            n.notified().await;
            // If the leader succeeded, sync record now exists.
            if app.db.get_sync(scope)?.is_some() {
                return Ok(());
            }
            // Leader failed: loop and let one waiter retry.
            continue;
        }
        let notify = app.mirror.cold_inflight.lock().unwrap().get(scope).cloned().unwrap();
        let _guard = ColdGuard { state: &app.mirror, scope: scope.to_string(), notify };
        return fetch().await;
    }
}

// ---------------------------------------------------------------- high-level mirror API

/// Records a match directly into the SQLite mirror (e.g., after an upload read-back).
pub fn note_match(app: &App, season: i64, m: &TeamMatch) {
    let at = now_ms();
    if let Err(e) = app.db.upsert_matches(season, at, std::slice::from_ref(m)) {
        tracing::warn!(match_id = %m.match_id, "mirror note_match: {e:#}");
    }
}

/// Seeds `vttl_match` from the legacy `vttl_cache` if the mirror doesn't have `scope` yet,
/// so the very first request after an upgrade stays instant.
fn seed_club_season_from_legacy(app: &App, season: i64, club: &str, scope: &str) -> Result<bool> {
    let Some((at, matches)) = app.tabt.club_matches_cached(season, club) else { return Ok(false) };
    app.db.upsert_matches(season, at, &matches)?;
    app.db.touch_sync(scope, at, true)?;
    Ok(true)
}

fn seed_div_cal_from_legacy(app: &App, season: i64, division_id: i64, scope: &str) -> Result<bool> {
    let Some((at, matches)) = app.tabt.peek_division_calendar(season, division_id) else { return Ok(false) };
    app.db.upsert_matches(season, at, &matches)?;
    app.db.touch_sync(scope, at, true)?;
    Ok(true)
}

fn seed_div_week_from_legacy(app: &App, season: i64, division_id: i64, week: &str, scope: &str) -> Result<bool> {
    let Some((at, matches)) = app.tabt.peek_division_week(season, division_id, week) else { return Ok(false) };
    app.db.upsert_matches(season, at, &matches)?;
    app.db.touch_sync(scope, at, true)?;
    Ok(true)
}

fn seed_div_rank_from_legacy(app: &App, season: i64, division_id: i64, scope: &str) -> Result<bool> {
    let Some((at, ranking)) = app.tabt.peek_division_ranking(division_id) else { return Ok(false) };
    app.db.upsert_ranking(season, division_id, at, &ranking)?;
    app.db.touch_sync(scope, at, true)?;
    Ok(true)
}

/// Club season match summaries: served immediately from SQLite when warm, refreshed in the
/// background if stale for its lifecycle tier.
pub async fn club_match_summaries(app: &Arc<App>, creds: Option<&Creds>, season: i64, club: &str) -> Result<Vec<MatchSummary>> {
    let scope = scope_club_season(season, club);
    if app.db.get_sync(&scope)?.is_none() && !seed_club_season_from_legacy(app, season, club, &scope)? {
        let creds = creds.cloned();
        let club_s = club.to_string();
        let app_c = app.clone();
        let scope_c = scope.clone();
        coalesce_cold(app, &scope, || async move {
            let (at, matches) = app_c.tabt.fetch_club_matches(creds.as_ref(), season, &club_s).await?;
            let changed = app_c.db.upsert_matches(season, at, &matches)?;
            app_c.db.touch_sync(&scope_c, at, !changed.is_empty())?;
            Ok(())
        })
        .await?;
    }

    let summaries = app.db.club_match_summaries(season, club)?;
    if let Some((checked_at, _)) = app.db.get_sync(&scope)? {
        let ttl = club_season_ttl(&summaries, now_ms() / 1000);
        if is_stale(checked_at, ttl) {
            spawn_club_season_refresh(app, creds.cloned(), season, club.to_string(), scope);
        }
    }
    Ok(summaries)
}

/// Matches of a club on a single day (with details). Served immediately from SQLite when the
/// club season or day has been mirrored; only triggers a lightweight `day` background check
/// when stale for that day's lifecycle tier (24 h for validated past Saturdays!).
pub async fn club_day(app: &Arc<App>, creds: Option<&Creds>, season: i64, club: &str, day: &str) -> Result<Vec<MirrorMatch>> {
    let season_scope = scope_club_season(season, club);
    let day_scope = scope_club_day(season, club, day);

    // Ensure we have at least the season or this day in SQLite.
    let season_sync = app.db.get_sync(&season_scope)?;
    let day_sync = app.db.get_sync(&day_scope)?;
    if season_sync.is_none() && day_sync.is_none() && !seed_club_season_from_legacy(app, season, club, &season_scope)? {
        let creds_c = creds.cloned();
        let club_s = club.to_string();
        let day_s = day.to_string();
        let app_c = app.clone();
        let scope_c = day_scope.clone();
        coalesce_cold(app, &day_scope, || async move {
            let (at, matches) = app_c.tabt.fetch_day(creds_c.as_ref(), season, &club_s, &day_s).await?;
            let changed = app_c.db.upsert_matches(season, at, &matches)?;
            app_c.db.touch_sync(&scope_c, at, !changed.is_empty())?;
            Ok(())
        })
        .await?;
    }

    let list = app.db.club_day_matches(season, club, day)?;
    let newest_check = app
        .db
        .get_sync(&day_scope)?
        .map(|x| x.0)
        .unwrap_or(0)
        .max(app.db.get_sync(&season_scope)?.map(|x| x.0).unwrap_or(0));

    let raw: Vec<TeamMatch> = list.iter().map(|x| x.m.clone()).collect();
    let ttl = matches_ttl(&raw, now_ms() / 1000);
    // Also refresh if any played match on this day is missing details (e.g., seeded only from division calendar).
    let missing_details = raw
        .iter()
        .any(|m| !m.is_bye && !m.score.is_empty() && !m.is_home_withdrawn && !m.is_away_withdrawn && m.details.is_none());
    if missing_details || is_stale(newest_check, ttl) {
        spawn_club_day_refresh(app, creds.cloned(), season, club.to_string(), day.to_string(), day_scope);
    }
    Ok(list)
}

/// One match by id: fast PK lookup in SQLite (shared across clubs & divisions!). Falls back to
/// loading the club season only on a cold miss.
pub async fn one_match(app: &Arc<App>, creds: Option<&Creds>, season: i64, club: &str, match_id: &str) -> Result<Option<MirrorMatch>> {
    if let Some(found) = app.db.match_by_id(season, match_id)?
        && (found.m.details.is_some() || found.m.is_bye || found.m.score.is_empty())
    {
        // Trigger a lightweight day background check if this match's day is stale.
        if !found.m.date.is_empty() {
            let day_scope = scope_club_day(season, club, &found.m.date);
            let season_scope = scope_club_season(season, club);
            let newest = app
                .db
                .get_sync(&day_scope)?
                .map(|x| x.0)
                .unwrap_or(0)
                .max(app.db.get_sync(&season_scope)?.map(|x| x.0).unwrap_or(0))
                .max(found.fetched_at);
            let ttl = matches_ttl(std::slice::from_ref(&found.m), now_ms() / 1000);
            if is_stale(newest, ttl) {
                spawn_club_day_refresh(app, creds.cloned(), season, club.to_string(), found.m.date.clone(), day_scope);
            }
        }
        return Ok(Some(found));
    }

    // Cold miss (or only calendar head existed): load the club season once, then look up by PK.
    let _ = club_match_summaries(app, creds, season, club).await?;
    app.db.match_by_id(season, match_id)
}

/// Division calendar (all weeks, heads only).
pub async fn division_calendar(app: &Arc<App>, creds: Option<&Creds>, season: i64, division_id: i64) -> Result<Vec<TeamMatch>> {
    let scope = scope_div_cal(season, division_id);
    if app.db.get_sync(&scope)?.is_none() && !seed_div_cal_from_legacy(app, season, division_id, &scope)? {
        let creds_c = creds.cloned();
        let app_c = app.clone();
        let scope_c = scope.clone();
        coalesce_cold(app, &scope, || async move {
            let (at, matches) = app_c.tabt.fetch_division_calendar(creds_c.as_ref(), season, division_id).await?;
            let changed = app_c.db.upsert_matches(season, at, &matches)?;
            app_c.db.touch_sync(&scope_c, at, !changed.is_empty())?;
            Ok(())
        })
        .await?;
    }

    let matches = app.db.division_calendar_matches(season, division_id)?;
    if let Some((checked_at, _)) = app.db.get_sync(&scope)? {
        let today = local_day(now_ms() / 1000);
        let yesterday = local_day(now_ms() / 1000 - 86400);
        let ttl = if matches.iter().any(|m| (m.date == today || m.date == yesterday) && !is_match_final(m)) {
            TTL_LIVE_CLUB_RANK // 5 min
        } else if matches.iter().any(|m| !m.date.is_empty() && m.date < today && !is_match_final(m)) {
            TTL_FUTURE_SOON // 30 min
        } else {
            TTL_FUTURE_FAR // 6 h
        };
        if is_stale(checked_at, ttl) {
            spawn_div_cal_refresh(app, creds.cloned(), season, division_id, scope);
        }
    }
    Ok(matches)
}

/// Division week matches (with details). Served immediately from SQLite when warm;
/// background check runs according to the week's lifecycle tier (24 h for validated past weeks,
/// 60 s for live evenings!).
pub async fn division_week(
    app: &Arc<App>,
    creds: Option<&Creds>,
    season: i64,
    division_id: i64,
    week: &str,
    notify_club: &str,
) -> Result<Vec<MirrorMatch>> {
    let scope = scope_div_week(season, division_id, week);
    if app.db.get_sync(&scope)?.is_none() && !seed_div_week_from_legacy(app, season, division_id, week, &scope)? {
        let creds_c = creds.cloned();
        let app_c = app.clone();
        let week_s = week.to_string();
        let scope_c = scope.clone();
        coalesce_cold(app, &scope, || async move {
            let (at, matches) = app_c.tabt.fetch_division_week(creds_c.as_ref(), season, division_id, &week_s).await?;
            let changed = app_c.db.upsert_matches(season, at, &matches)?;
            app_c.db.touch_sync(&scope_c, at, !changed.is_empty())?;
            Ok(())
        })
        .await?;
    }

    let list = app.db.division_week_matches(season, division_id, week)?;
    if let Some((checked_at, _)) = app.db.get_sync(&scope)? {
        let raw: Vec<TeamMatch> = list.iter().map(|x| x.m.clone()).collect();
        let ttl = matches_ttl(&raw, now_ms() / 1000);
        if is_stale(checked_at, ttl) {
            spawn_div_week_refresh(app, creds.cloned(), season, division_id, week.to_string(), notify_club.to_string(), scope);
        }
    }
    Ok(list)
}

/// Division standings. Served immediately from SQLite when warm; background refresh cadence
/// adapts to whether the division has live/unvalidated matches or is quiet mid-week.
pub async fn division_ranking(
    app: &Arc<App>,
    creds: Option<&Creds>,
    season: i64,
    division_id: i64,
    on_division_page: bool,
    notify_club: &str,
) -> Result<Vec<RankingEntry>> {
    let scope = scope_div_rank(division_id);
    if app.db.get_ranking(division_id)?.is_none() && !seed_div_rank_from_legacy(app, season, division_id, &scope)? {
        let creds_c = creds.cloned();
        let app_c = app.clone();
        let scope_c = scope.clone();
        coalesce_cold(app, &scope, || async move {
            let (at, ranking) = app_c.tabt.fetch_division_ranking(creds_c.as_ref(), division_id).await?;
            let changed = app_c.db.upsert_ranking(season, division_id, at, &ranking)?;
            app_c.db.touch_sync(&scope_c, at, changed)?;
            Ok(())
        })
        .await?;
    }

    let Some((_, checked_at, ranking)) = app.db.get_ranking(division_id)? else {
        return Ok(Vec::new());
    };
    let div_matches = app.db.division_calendar_matches(season, division_id).unwrap_or_default();
    let ttl = ranking_ttl(&div_matches, now_ms() / 1000, on_division_page);
    if is_stale(checked_at, ttl) {
        spawn_div_rank_refresh(app, creds.cloned(), season, division_id, notify_club.to_string(), scope);
    }
    Ok(ranking)
}

// ---------------------------------------------------------------- background revalidators + WS push

/// Lightweight calendar-diff for a club: fetches the season WITHOUT `WithDetails` (~5-10x smaller),
/// upserts heads (preserving existing `details_json`), and fetches `WithDetails=true` ONLY for the
/// specific days where a match actually changed and needs details.
pub async fn sync_club_calendar_diff(app: &Arc<App>, creds: Option<&Creds>, season: i64, club: &str) -> Result<Vec<TeamMatch>> {
    let (at, heads) = app.tabt.fetch_club_calendar(creds, season, club).await?;
    let mut changed = app.db.upsert_matches(season, at, &heads)?;
    let scope = scope_club_season(season, club);
    app.db.touch_sync(&scope, at, !changed.is_empty())?;

    // Only fetch full details for days that actually had a played/changed match.
    let mut detail_days: Vec<String> = changed
        .iter()
        .filter(|m| !m.is_bye && !m.date.is_empty() && !m.score.is_empty() && !m.is_home_withdrawn && !m.is_away_withdrawn)
        .map(|m| m.date.clone())
        .collect();
    detail_days.sort();
    detail_days.dedup();

    for day in detail_days {
        match app.tabt.fetch_day(creds, season, club, &day).await {
            Ok((day_at, day_matches)) => {
                let day_changed = app.db.upsert_matches(season, day_at, &day_matches)?;
                let _ = app.db.touch_sync(&scope_club_day(season, club, &day), day_at, !day_changed.is_empty());
                for m in day_changed {
                    if let Some(pos) = changed.iter().position(|c| c.match_id == m.match_id) {
                        changed[pos] = m;
                    } else {
                        changed.push(m);
                    }
                }
            }
            Err(e) => tracing::warn!(club, day, "calendar-diff detail fetch failed: {e:#}"),
        }
    }
    Ok(changed)
}

/// Refreshes one division week from VTTL, upserts into SQLite, and pushes `"division"`,
/// `"vttl"`, and `"ranking"` updates ONLY if something changed. Returns the changed matches.
pub async fn refresh_division_week_now(
    app: &Arc<App>,
    creds: Option<&Creds>,
    season: i64,
    division_id: i64,
    week: &str,
    notify_club: &str,
) -> Result<Vec<TeamMatch>> {
    let scope = scope_div_week(season, division_id, week);
    let (at, matches) = app.tabt.fetch_division_week(creds, season, division_id, week).await?;
    let changed = app.db.upsert_matches(season, at, &matches)?;
    app.db.touch_sync(&scope, at, !changed.is_empty())?;
    if !changed.is_empty() {
        tracing::debug!(division_id, week, matches = changed.len(), "mirror div week changed");
        let clubs = clubs_of(&matches, notify_club);
        push_division_changed(app, &clubs, division_id, week);
        for c in &clubs {
            let mine: Vec<TeamMatch> =
                changed.iter().filter(|m| same_club(&m.home_club, c) || same_club(&m.away_club, c)).cloned().collect();
            if !mine.is_empty() {
                push_club_changes(app, season, c, &mine).await;
            }
        }
        let rscope = scope_div_rank(division_id);
        spawn_div_rank_refresh(app, creds.cloned(), season, division_id, notify_club.to_string(), rscope);
    }
    Ok(changed)
}

fn spawn_club_season_refresh(app: &Arc<App>, creds: Option<Creds>, season: i64, club: String, scope: String) {
    if !app.mirror.try_start_bg(&scope) {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        let _g = BgGuard { state: &app.mirror, scope: scope.clone() };
        match sync_club_calendar_diff(&app, creds.as_ref(), season, &club).await {
            Ok(changed) => {
                if !changed.is_empty() {
                    push_club_changes(&app, season, &club, &changed).await;
                    refresh_rankings_for(&app, creds, season, &club, &changed);
                }
            }
            Err(e) => tracing::warn!(club, "background club calendar-diff failed: {e:#}"),
        }
    });
}

fn spawn_club_day_refresh(app: &Arc<App>, creds: Option<Creds>, season: i64, club: String, day: String, scope: String) {
    if !app.mirror.try_start_bg(&scope) {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        let _g = BgGuard { state: &app.mirror, scope: scope.clone() };
        match app.tabt.fetch_day(creds.as_ref(), season, &club, &day).await {
            Ok((at, matches)) => match app.db.upsert_matches(season, at, &matches) {
                Ok(changed) => {
                    let _ = app.db.touch_sync(&scope, at, !changed.is_empty());
                    if !changed.is_empty() {
                        push_club_changes(&app, season, &club, &changed).await;
                        refresh_rankings_for(&app, creds, season, &club, &changed);
                    }
                }
                Err(e) => tracing::warn!(club, day, "mirror upsert club day: {e:#}"),
            },
            Err(e) => tracing::warn!(club, day, "background club day refresh failed: {e:#}"),
        }
    });
}

fn spawn_div_cal_refresh(app: &Arc<App>, creds: Option<Creds>, season: i64, division_id: i64, scope: String) {
    if !app.mirror.try_start_bg(&scope) {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        let _g = BgGuard { state: &app.mirror, scope: scope.clone() };
        match app.tabt.fetch_division_calendar(creds.as_ref(), season, division_id).await {
            Ok((at, matches)) => match app.db.upsert_matches(season, at, &matches) {
                Ok(changed) => {
                    let _ = app.db.touch_sync(&scope, at, !changed.is_empty());
                    if !changed.is_empty() {
                        let clubs = clubs_of(&matches, "");
                        let weeks: HashSet<&str> = changed.iter().map(|m| m.week.as_str()).filter(|w| !w.is_empty()).collect();
                        for w in weeks {
                            push_division_changed(&app, &clubs, division_id, w);
                        }
                    }
                }
                Err(e) => tracing::warn!(division_id, "mirror upsert div cal: {e:#}"),
            },
            Err(e) => tracing::warn!(division_id, "background division calendar refresh failed: {e:#}"),
        }
    });
}

fn spawn_div_week_refresh(
    app: &Arc<App>,
    creds: Option<Creds>,
    season: i64,
    division_id: i64,
    week: String,
    notify_club: String,
    scope: String,
) {
    if !app.mirror.try_start_bg(&scope) {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        let _g = BgGuard { state: &app.mirror, scope: scope.clone() };
        if let Err(e) = refresh_division_week_now(&app, creds.as_ref(), season, division_id, &week, &notify_club).await {
            tracing::warn!(division_id, week, "background division week refresh failed: {e:#}");
        }
    });
}

pub fn spawn_div_rank_refresh(app: &Arc<App>, creds: Option<Creds>, season: i64, division_id: i64, notify_club: String, scope: String) {
    if !app.mirror.try_start_bg(&scope) {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        let _g = BgGuard { state: &app.mirror, scope: scope.clone() };
        match app.tabt.fetch_division_ranking(creds.as_ref(), division_id).await {
            Ok((at, ranking)) => match app.db.upsert_ranking(season, division_id, at, &ranking) {
                Ok(changed) => {
                    let _ = app.db.touch_sync(&scope, at, changed);
                    if changed {
                        tracing::debug!(division_id, "mirror bg ranking changed");
                        let mut clubs: Vec<String> = Vec::new();
                        if !notify_club.is_empty() {
                            clubs.push(notify_club.clone());
                        }
                        for e in &ranking {
                            if !e.team_club.is_empty() && !clubs.iter().any(|c| same_club(c, &e.team_club)) {
                                clubs.push(e.team_club.clone());
                            }
                        }
                        let msg = json!({ "type": "ranking", "divisionId": division_id, "ranking": ranking });
                        for c in clubs {
                            app.push(&c, msg.clone());
                        }
                    }
                }
                Err(e) => tracing::warn!(division_id, "mirror upsert ranking: {e:#}"),
            },
            Err(e) => tracing::warn!(division_id, "background ranking refresh failed: {e:#}"),
        }
    });
}

fn refresh_rankings_for(app: &Arc<App>, creds: Option<Creds>, season: i64, club: &str, changed: &[TeamMatch]) {
    let mut divs: Vec<i64> = changed.iter().map(|m| m.division_id).filter(|id| *id > 0).collect();
    divs.sort_unstable();
    divs.dedup();
    for div in divs {
        let scope = scope_div_rank(div);
        spawn_div_rank_refresh(app, creds.clone(), season, div, club.to_string(), scope);
    }
}

fn clubs_of(matches: &[TeamMatch], extra: &str) -> Vec<String> {
    let mut out = Vec::new();
    if !extra.is_empty() {
        out.push(extra.to_string());
    }
    for m in matches {
        for c in [&m.home_club, &m.away_club] {
            if !c.is_empty() && !crate::tabt::is_bye_club(c) && !out.iter().any(|x| same_club(x, c)) {
                out.push(c.clone());
            }
        }
    }
    out
}

fn push_division_changed(app: &App, clubs: &[String], division_id: i64, week: &str) {
    let msg = json!({ "type": "division", "divisionId": division_id, "week": week });
    for c in clubs {
        app.push(c, msg.clone());
    }
}

/// Broadcasts a `"vttl"` delta push for changed matches of `club`.
pub async fn push_club_changes(app: &App, season: i64, club: &str, changed: &[TeamMatch]) {
    if changed.is_empty() {
        return;
    }
    let (Ok(teams), Ok(divisions)) = (app.tabt.teams(None, season, club).await, app.tabt.divisions(None, season).await) else {
        return;
    };
    let refs: Vec<&TeamMatch> = changed.iter().collect();
    tracing::debug!(club, matches = changed.len(), "mirror push vttl changes");
    app.push(club, json!({ "type": "vttl", "season": season, "rows": match_rows(&refs, &teams, &divisions, club) }));
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn sample_match(id: &str, date: &str, time: &str, score: &str, validated: bool, locked: bool) -> TeamMatch {
        let x = format!(
            "<Envelope><Body><R><TeamMatchesEntries>
             <MatchId>{id}</MatchId><WeekName>06</WeekName><Date>{date}</Date><Time>{time}</Time>
             <HomeClub>WVL154</HomeClub><HomeTeam>Zonnebeke A</HomeTeam>
             <AwayClub>Vl-B234</AwayClub><AwayTeam>Opponent A</AwayTeam>
             <DivisionId>9533</DivisionId><Score>{score}</Score>
             <IsValidated>{validated}</IsValidated><IsLocked>{locked}</IsLocked>
             <MatchDetails><MatchSystem>2</MatchSystem><HomeScore>10</HomeScore><AwayScore>6</AwayScore>
               <IndividualMatchResults><Position>1</Position><HomeSetCount>3</HomeSetCount><AwaySetCount>1</AwaySetCount><Scores>1|5,2|-9,3|7,4|8</Scores></IndividualMatchResults>
             </MatchDetails>
             </TeamMatchesEntries></R></Body></Envelope>"
        );
        crate::tabt::parse_match(&x)
    }

    #[test]
    fn upsert_deduplicates_preserves_details_and_guards_timestamps() {
        let db = db::memory();
        let m1 = sample_match("PWVLH06/011", "2026-10-31", "19:00:00", "10-6", true, true);
        // Derby duplicate in same batch -> single row, returned once.
        let ch = db.upsert_matches(27, 2000, &[m1.clone(), m1.clone()]).unwrap();
        assert_eq!(ch.len(), 1);

        // Identical upsert -> no changes reported.
        let ch = db.upsert_matches(27, 2500, &[m1.clone()]).unwrap();
        assert!(ch.is_empty());

        // Calendar-only update (details = None) at newer timestamp preserves existing details!
        let mut cal = m1.clone();
        cal.details = None;
        let ch = db.upsert_matches(27, 3000, &[cal]).unwrap();
        assert!(ch.is_empty());
        let stored = db.match_by_id(27, "PWVLH06/011").unwrap().unwrap();
        assert!(stored.m.details.is_some());
        assert_eq!(stored.fetched_at, 3000);

        // Older timestamp with different score is ignored (cannot overwrite newer read-back).
        let mut stale = m1.clone();
        stale.score = "8-8".into();
        let ch = db.upsert_matches(27, 1500, &[stale]).unwrap();
        assert!(ch.is_empty());
        assert_eq!(db.match_by_id(27, "PWVLH06/011").unwrap().unwrap().m.score, "10-6");

        // Normalized club lookup works for both "Vl-B234" and "VLB234".
        assert_eq!(db.club_day_matches(27, "VLB234", "2026-10-31").unwrap().len(), 1);
        assert_eq!(db.club_match_summaries(27, "vl-b234").unwrap()[0].games.as_deref(), Some("h"));
        assert_eq!(db.club_match_summaries(27, "WVL154").unwrap()[0].match_system, Some(2));
    }

    #[test]
    fn lifecycle_ttls_distinguish_past_live_unvalidated_and_future() {
        // Now = Saturday 2026-12-12 20:00 Belgian winter time (UTC+1 -> 19:00 UTC).
        let now = local_unix("2026-12-12", "20:00").unwrap();

        // Past validated week (Oct 31) -> 24 h!
        let past_ok = vec![sample_match("M/1", "2026-10-31", "19:00:00", "10-6", true, true)];
        assert_eq!(matches_ttl(&past_ok, now), TTL_FINAL_PAST);

        // Past week with 1 postponed/unvalidated match -> NOT 24 h (15 min)!
        let mixed = vec![
            sample_match("M/1", "2026-10-31", "19:00:00", "10-6", true, true),
            sample_match("M/2", "2026-11-28", "19:00:00", "9-7", false, false),
        ];
        assert_eq!(matches_ttl(&mixed, now), TTL_UNVALIDATED);

        // Live match tonight at 19:00 (now is 20:00) -> 60 s!
        let live = vec![sample_match("M/3", "2026-12-12", "19:00:00", "5-3", false, false)];
        assert_eq!(matches_ttl(&live, now), TTL_LIVE);

        // Same day at 10:00 morning (before 18:45 window) -> 15 min!
        let morning = local_unix("2026-12-12", "10:00").unwrap();
        assert_eq!(matches_ttl(&live, morning), TTL_UNVALIDATED);

        // Future within 7 days (Dec 19) -> 30 min!
        let soon = vec![sample_match("M/4", "2026-12-19", "19:00:00", "", false, false)];
        assert_eq!(matches_ttl(&soon, now), TTL_FUTURE_SOON);

        // Far future (Jan 16) -> 6 h!
        let far = vec![sample_match("M/5", "2027-01-16", "19:00:00", "", false, false)];
        assert_eq!(matches_ttl(&far, now), TTL_FUTURE_FAR);
    }

    #[test]
    fn ranking_upsert_detects_real_changes_only() {
        let db = db::memory();
        let r1 = vec![RankingEntry {
            position: 1,
            team: "Zonnebeke A".into(),
            team_club: "WVL154".into(),
            played: 10,
            won: 8,
            lost: 1,
            draw: 1,
            games_won: 100,
            games_lost: 60,
            sets_won: 330,
            sets_lost: 210,
            points: 27,
        }];
        assert!(db.upsert_ranking(27, 9533, 1000, &r1).unwrap());
        assert!(!db.upsert_ranking(27, 9533, 2000, &r1).unwrap());
        let mut r2 = r1.clone();
        r2[0].points = 30;
        assert!(db.upsert_ranking(27, 9533, 3000, &r2).unwrap());
        assert_eq!(db.get_ranking(9533).unwrap().unwrap().2[0].points, 30);
    }

    #[test]
    fn mirror_finds_players_in_lineup() {
        let db = db::memory();
        let x = "<Envelope><Body><R><TeamMatchesEntries>
             <MatchId>PWVLH06/011</MatchId><WeekName>06</WeekName><Date>2026-10-31</Date><Time>19:00:00</Time>
             <HomeClub>WVL154</HomeClub><AwayClub>Vl-B234</AwayClub><DivisionId>9533</DivisionId><Score>10-6</Score>
             <MatchDetails><MatchSystem>2</MatchSystem>
               <HomePlayers><Players><Position>1</Position><UniqueIndex>505290</UniqueIndex><FirstName>ROEL</FirstName><LastName>VANEYGHEN</LastName><Ranking>C4</Ranking></Players></HomePlayers>
               <AwayPlayers><Players><Position>1</Position><UniqueIndex>600123</UniqueIndex><FirstName>JAN</FirstName><LastName>PEETERS</LastName><Ranking>C2</Ranking></Players></AwayPlayers>
             </MatchDetails>
             </TeamMatchesEntries></R></Body></Envelope>";
        let m = crate::tabt::parse_match(x);
        db.upsert_matches(27, 1000, &[m]).unwrap();
        assert!(db.mirror_has_player(27, "WVL154", 505290).unwrap());
        assert!(db.mirror_has_player(27, "VLB234", 600123).unwrap());
        assert!(!db.mirror_has_player(27, "WVL154", 999999).unwrap());
        assert!(!db.mirror_has_player(27, "WVL999", 505290).unwrap());
    }
}
