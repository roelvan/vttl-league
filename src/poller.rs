//! Reads VTTL in the background, so the results are there before somebody asks.
//!
//! A club is on the list while one of its members has a session, or while somebody watches
//! it (an open WebSocket, also a spectator). For each club:
//!
//! | Situation                                    | Call                                  |
//! |----------------------------------------------|---------------------------------------|
//! | Always                                       | The full season, once a day           |
//! | Match evening, somebody watches              | The matches of the day, each minute   |
//! | Match evening, nobody watches                | The matches of the day, each 5 min    |
//! | All matches complete, or the evening is over | One check an hour later, one at 08:00 |
//! | All matches validated by VTTL                | Nothing more                          |
//!
//! The match evening starts 15 minutes before the first match and ends 5 hours after the
//! last start. A home match with a stored record is live in our own data: it does not need
//! the fast rate.
//!
//! The day answer is small (the season is about 800 kB). `Tabt::club_matches` puts it on top
//! of the season, so every reader gets the new scores without a call to VTTL.
//!
//! After each day answer, the browsers of the club get the changed matches (a "vttl" message
//! on the WebSocket), so no browser has to ask on a timer.
//!
//! Each call uses the login of a club member with a session, a different one each time.
//! Without a login, or when VTTL refuses it, the call goes without credentials.

use crate::api::{match_rows, same_club};
use crate::app::App;
use crate::db::{self, Db};
use crate::mirror;
use crate::tabt::{Creds, Team, TeamMatch};
use crate::when::{local_day, local_unix};
use crate::{rules, xml};
use rusqlite::params;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TICK: Duration = Duration::from_secs(20);
const OPEN_BEFORE: i64 = 15 * 60;
const CLOSE_AFTER: i64 = 5 * 3600;
const FAST: i64 = 60;
const SLOW: i64 = 300;
/// Lightweight calendar-diff for a club season runs at most once a week (cold clubs seed once).
const SEASON_EVERY: i64 = 7 * 86400;
const CHECK_LATER: i64 = 3600;
const MORNING: &str = "08:00";
/// After a failed call: wait 1, 2, 4 ... minutes, at most 15.
fn backoff(failures: u32) -> i64 {
    (60 * 2i64.pow(failures.saturating_sub(1).min(4))).min(900)
}

// ---------------------------------------------------------------- watchers

/// How many WebSockets are open for each club, and which live division weeks are watched.
#[derive(Default, Clone)]
pub struct Watchers {
    clubs: Arc<Mutex<HashMap<String, usize>>>,
    /// (division_id, week, club) -> active watcher count.
    divisions: Arc<Mutex<HashMap<(i64, String, String), usize>>>,
}

/// One open WebSocket. Dropping it ends the club watch.
pub struct Watching {
    all: Watchers,
    club: String,
}

/// One active Division Page watch on a WebSocket. Dropping it ends the division watch.
pub struct WatchingDivision {
    all: Watchers,
    key: (i64, String, String),
}

impl Watchers {
    pub fn enter(&self, club: &str) -> Watching {
        *self.clubs.lock().unwrap().entry(club.to_string()).or_default() += 1;
        Watching { all: self.clone(), club: club.to_string() }
    }

    pub fn watch_division(&self, division_id: i64, week: &str, club: &str) -> WatchingDivision {
        let key = (division_id, week.to_string(), club.to_string());
        *self.divisions.lock().unwrap().entry(key.clone()).or_default() += 1;
        WatchingDivision { all: self.clone(), key }
    }

    fn clubs(&self) -> Vec<String> {
        self.clubs.lock().unwrap().keys().cloned().collect()
    }

    fn any(&self, club: &str) -> bool {
        self.clubs.lock().unwrap().contains_key(club)
    }

    /// Unique `(division_id, week, representative_club)` tuples currently watched.
    fn watched_divisions(&self) -> Vec<(i64, String, String)> {
        let map = self.divisions.lock().unwrap();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for (div, week, club) in map.keys() {
            if seen.insert((*div, week.as_str())) {
                out.push((*div, week.clone(), club.clone()));
            }
        }
        out
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        let mut m = self.all.clubs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(&self.club) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.club);
            }
        }
    }
}

impl Drop for WatchingDivision {
    fn drop(&mut self) {
        let mut m = self.all.divisions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.key);
            }
        }
    }
}

/// Handles a lightweight client WebSocket `"watch"` / `"unwatch"` message for live division pages.
/// `poll_division` only polls divisions already mirrored in SQLite and currently live/unvalidated,
/// so bogus ids from public clients can never trigger VTTL calls.
pub fn handle_ws_watch(watchers: &Watchers, club: &str, text: &str, slot: &mut Option<WatchingDivision>) {
    if text.len() > 256 {
        return;
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return };
    match v.get("type").and_then(|t| t.as_str()) {
        Some("watch") => {
            let div = v.get("divisionId").and_then(|x| x.as_i64()).unwrap_or(0);
            let week = v.get("week").and_then(|x| x.as_str()).unwrap_or("");
            if div > 0 && !week.is_empty() && week.len() <= 8 && week.chars().all(|c| c.is_ascii_alphanumeric()) {
                *slot = Some(watchers.watch_division(div, week, club));
            } else {
                *slot = None;
            }
        }
        Some("unwatch") => *slot = None,
        _ => {}
    }
}

// ---------------------------------------------------------------- logins

impl Db {
    /// The clubs that have a member with a session.
    pub fn session_clubs(&self) -> anyhow::Result<Vec<String>> {
        let c = self.conn();
        let mut st = c.prepare(
            "SELECT DISTINCT a.club FROM account a JOIN session s ON s.account = a.account
             WHERE a.club IS NOT NULL AND s.last_seen >= ?1",
        )?;
        let rows = st.query_map(params![db::now() - db::SESSION_IDLE], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Accounts of the club with a session (so the server has their password), newest use first.
    pub fn poll_accounts(&self, club: &str) -> anyhow::Result<Vec<String>> {
        let c = self.conn();
        let mut st = c.prepare(
            "SELECT a.account FROM account a JOIN session s ON s.account = a.account
             WHERE a.club = ?1 AND s.last_seen >= ?2 GROUP BY a.account ORDER BY MAX(s.last_seen) DESC LIMIT 5",
        )?;
        let rows = st.query_map(params![club, db::now() - db::SESSION_IDLE], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// The logins to try for a call, in order: two accounts of the club (`turn` moves the start,
/// so the calls are spread over the accounts), then no login.
fn logins(app: &App, club: &str, turn: usize) -> Vec<Option<Creds>> {
    let names = app.db.poll_accounts(club).unwrap_or_default();
    let mut out: Vec<Option<Creds>> = (0..names.len().min(2))
        .filter_map(|i| {
            let account = &names[(turn + i) % names.len()];
            let sealed = app.db.account_secret(account).ok()??;
            let password = app.crypto.decrypt(&sealed)?;
            Some(Some(Creds { account: account.clone(), password }))
        })
        .collect();
    out.push(None);
    out
}

#[derive(Clone, Copy)]
enum What<'a> {
    /// First-ever seed of a club: full season with details.
    SeasonSeed,
    /// Periodic weekly check: lightweight calendar without details + targeted day fetch on diff.
    CalendarDiff,
    /// Single match day with details (live evening / post-match / after upload).
    Day(&'a str),
}

/// Gets the season, lightweight calendar-diff, or one day of a club from VTTL, with the first
/// login that VTTL accepts, and upserts the answer into the SQLite mirror. Returns changed matches.
async fn fetch(app: &Arc<App>, club: &str, season: i64, turn: usize, what: What<'_>) -> anyhow::Result<Vec<TeamMatch>> {
    let mut last = None;
    for c in logins(app, club, turn) {
        let r: anyhow::Result<Vec<TeamMatch>> = match what {
            What::SeasonSeed => match app.tabt.fetch_club_matches(c.as_ref(), season, club).await {
                Ok((at, matches)) => {
                    let changed = app.db.upsert_matches(season, at, &matches)?;
                    app.db.touch_sync(&mirror::scope_club_season(season, club), at, !changed.is_empty())?;
                    Ok(changed)
                }
                Err(e) => Err(e),
            },
            What::CalendarDiff => mirror::sync_club_calendar_diff(app, c.as_ref(), season, club).await,
            What::Day(day) => match app.tabt.fetch_day(c.as_ref(), season, club, day).await {
                Ok((at, matches)) => {
                    let changed = app.db.upsert_matches(season, at, &matches)?;
                    app.db.touch_sync(&mirror::scope_club_day(season, club, day), at, !changed.is_empty())?;
                    Ok(changed)
                }
                Err(e) => Err(e),
            },
        };
        match r {
            Ok(changed) => return Ok(changed),
            Err(e) if e.downcast_ref::<xml::Fault>().is_some() => {
                tracing::debug!(club, account = c.as_ref().map(|c| c.account.as_str()).unwrap_or("-"), "vttl refused: {e:#}");
                last = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("no login")))
}

/// The matches of `day` that are new or different in `after`, each one time.
#[cfg(test)]
fn changed<'a>(before: &[TeamMatch], after: &'a [TeamMatch], day: &str) -> Vec<&'a TeamMatch> {
    let mut seen = HashSet::new();
    after
        .iter()
        .filter(|m| m.date == day && before.iter().find(|b| b.match_id == m.match_id) != Some(*m) && seen.insert(&m.match_id))
        .collect()
}

/// Gets one day of a club from VTTL and tells the browsers of the club what changed.
async fn refresh_day(app: &Arc<App>, club: &str, season: i64, day: &str, turn: usize) -> anyhow::Result<()> {
    let new = fetch(app, club, season, turn, What::Day(day)).await?;
    if new.is_empty() {
        return Ok(());
    }
    // Both are in the cache: the match list needs them too.
    let (Ok(teams), Ok(divisions)) = (app.tabt.teams(None, season, club).await, app.tabt.divisions(None, season).await) else {
        return Ok(());
    };
    tracing::debug!(club, day, matches = new.len(), "vttl poll: new data");
    let refs: Vec<&TeamMatch> = new.iter().collect();
    app.push(club, json!({ "type": "vttl", "season": season, "rows": match_rows(&refs, &teams, &divisions, club) }));
    // Refresh standings in the background for every division that had a changed match.
    let mut divs: Vec<i64> = new.iter().map(|m| m.division_id).filter(|id| *id > 0).collect();
    divs.sort_unstable();
    divs.dedup();
    for div in divs {
        let scope = mirror::scope_div_rank(div);
        mirror::spawn_div_rank_refresh(app, None, season, div, club.to_string(), scope);
    }
    Ok(())
}

// ---------------------------------------------------------------- when to ask

/// The matches of a club on one day, as the schedule sees them.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Evening {
    /// First and last start (Unix seconds).
    first: i64,
    last: i64,
    /// Every match has its full result.
    complete: bool,
    /// A match without a result is not live in our own data.
    fast: bool,
}

fn total_games(m: &TeamMatch, teams: &[Team]) -> usize {
    let system = m
        .details
        .as_ref()
        .map(|d| d.match_system)
        .filter(|s| *s != 0)
        .or_else(|| teams.iter().find(|t| t.division_id == m.division_id).map(|t| t.match_type));
    system.and_then(rules::system).map(|s| s.games.len()).unwrap_or(0)
}

fn is_complete(m: &TeamMatch, total: usize) -> bool {
    if m.is_validated || m.is_locked || m.is_home_forfeited || m.is_away_forfeited || m.is_home_withdrawn || m.is_away_withdrawn {
        return true;
    }
    let played: Option<usize> = m.score.split_once('-').and_then(|(h, a)| Some(h.trim().parse::<usize>().ok()? + a.trim().parse::<usize>().ok()?));
    total > 0 && played.is_some_and(|p| p >= total)
}

/// `recorded`: the ids of the matches of the club with a stored record.
fn evening(day: &str, club: &str, matches: &[&TeamMatch], teams: &[Team], recorded: &HashSet<String>) -> Evening {
    let starts: Vec<i64> = matches.iter().filter_map(|m| local_unix(day, &m.time)).collect();
    // No hour known: the whole day.
    let first = starts.iter().copied().min().or_else(|| local_unix(day, "09:00")).unwrap_or(0);
    let last = starts.iter().copied().max().or_else(|| local_unix(day, "19:00")).unwrap_or(0);
    let open: Vec<&&TeamMatch> = matches.iter().filter(|m| !is_complete(m, total_games(m, teams))).collect();
    let fast = open.iter().any(|m| !(same_club(&m.home_club, club) && recorded.contains(&m.match_id)));
    Evening { first, last, complete: open.is_empty(), fast }
}

/// Is a call for this day due? `last` = the newest answer we have for the day, `complete_since`
/// = when we first saw every result, `morning` = 08:00 of the next day (all Unix seconds).
fn due(now: i64, last: Option<i64>, e: &Evening, watched: bool, complete_since: Option<i64>, morning: i64) -> bool {
    let close = e.last + CLOSE_AFTER;
    if now < e.first - OPEN_BEFORE {
        return false;
    }
    let Some(last) = last else { return true };
    if !e.complete && now <= close {
        return now - last >= if watched && e.fast { FAST } else { SLOW };
    }
    let later = complete_since.unwrap_or(close) + CHECK_LATER;
    [later, morning].iter().any(|t| last < *t && *t <= now)
}

// ---------------------------------------------------------------- the loop

#[derive(Default)]
struct ClubState {
    /// Counts the calls: picks the login.
    turn: usize,
    failures: u32,
    retry_at: i64,
    /// Day -> when we first saw that every match of the day was complete.
    complete_since: HashMap<String, i64>,
}

#[derive(Default)]
struct DivState {
    turn: usize,
    failures: u32,
    retry_at: i64,
}

pub async fn run(app: Arc<App>) {
    tokio::time::sleep(Duration::from_secs(15)).await;
    let mut states: HashMap<String, ClubState> = HashMap::new();
    let mut div_states: HashMap<(i64, String), DivState> = HashMap::new();
    loop {
        if let Err(e) = tick(&app, &mut states, &mut div_states).await {
            tracing::warn!("vttl poll: {e:#}");
        }
        tokio::time::sleep(TICK).await;
    }
}

async fn tick(
    app: &Arc<App>,
    states: &mut HashMap<String, ClubState>,
    div_states: &mut HashMap<(i64, String), DivState>,
) -> anyhow::Result<()> {
    let mut clubs = app.db.session_clubs()?;
    for c in app.watchers.clubs() {
        if !clubs.contains(&c) {
            clubs.push(c);
        }
    }
    states.retain(|c, _| clubs.contains(c));
    let watched_divs = app.watchers.watched_divisions();
    div_states.retain(|(d, w), _| watched_divs.iter().any(|(vd, vw, _)| vd == d && vw == w));
    if clubs.is_empty() && watched_divs.is_empty() {
        return Ok(());
    }
    let season = app.tabt.current_season(None).await?;
    for club in clubs {
        let st = states.entry(club.clone()).or_default();
        let now = db::now();
        if now < st.retry_at {
            continue;
        }
        match poll_club(app, &club, season, now, st).await {
            Ok(()) => st.failures = 0,
            Err(e) => {
                st.failures += 1;
                st.retry_at = now + backoff(st.failures);
                tracing::warn!(club, failures = st.failures, "vttl poll: {e:#}");
            }
        }
    }
    for (div, week, club) in watched_divs {
        let st = div_states.entry((div, week.clone())).or_default();
        let now = db::now();
        if now < st.retry_at {
            continue;
        }
        match poll_division(app, season, div, &week, &club, now, st).await {
            Ok(()) => st.failures = 0,
            Err(e) => {
                st.failures += 1;
                st.retry_at = now + backoff(st.failures);
                tracing::warn!(division_id = div, week, failures = st.failures, "vttl division poll: {e:#}");
            }
        }
    }
    Ok(())
}

/// Polls a watched division week ONLY when it is live (60 s) or recently played & unvalidated
/// (5 min). Past validated weeks and future weeks are never proactively polled.
async fn poll_division(
    app: &Arc<App>,
    season: i64,
    division_id: i64,
    week: &str,
    club: &str,
    now: i64,
    st: &mut DivState,
) -> anyhow::Result<()> {
    let matches = app.db.division_week_matches(season, division_id, week)?;
    if matches.is_empty() {
        return Ok(());
    }
    let raw: Vec<TeamMatch> = matches.into_iter().map(|mm| mm.m).collect();
    let ttl = mirror::matches_ttl(&raw, now);
    // Only proactively poll the live evening or unvalidated recent matches in the current play week.
    let cadence = if ttl <= mirror::TTL_LIVE {
        FAST
    } else if ttl <= mirror::TTL_UNVALIDATED {
        SLOW
    } else {
        return Ok(());
    };
    let scope = mirror::scope_div_week(season, division_id, week);
    let last = app.db.get_sync(&scope)?.map(|x| x.0 / 1000).unwrap_or(0);
    if now - last < cadence {
        return Ok(());
    }
    st.turn += 1;
    let mut last_err = None;
    for c in logins(app, club, st.turn) {
        match mirror::refresh_division_week_now(app, c.as_ref(), season, division_id, week, club).await {
            Ok(changed) => {
                tracing::debug!(division_id, week, changed = changed.len(), "vttl poll: division");
                return Ok(());
            }
            Err(e) if e.downcast_ref::<xml::Fault>().is_some() => {
                last_err = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("no login")))
}

async fn poll_club(app: &Arc<App>, club: &str, season: i64, now: i64, st: &mut ClubState) -> anyhow::Result<()> {
    // Seed a new club once (with details), then run a lightweight calendar-diff at most once a week.
    let season_scope = mirror::scope_club_season(season, club);
    let mut season_sync = app.db.get_sync(&season_scope)?;
    if season_sync.is_none() {
        st.turn += 1;
        let changed = fetch(app, club, season, st.turn, What::SeasonSeed).await?;
        tracing::debug!(club, changed = changed.len(), "vttl poll: season seed");
        if !changed.is_empty() {
            mirror::push_club_changes(app, season, club, &changed).await;
        }
        season_sync = app.db.get_sync(&season_scope)?;
    } else if season_sync.is_some_and(|(at, _)| now - at / 1000 >= SEASON_EVERY) {
        st.turn += 1;
        let changed = fetch(app, club, season, st.turn, What::CalendarDiff).await?;
        tracing::debug!(club, changed = changed.len(), "vttl poll: weekly calendar diff");
        if !changed.is_empty() {
            mirror::push_club_changes(app, season, club, &changed).await;
        }
        season_sync = app.db.get_sync(&season_scope)?;
    }
    let Some((season_at, _)) = season_sync else { return Ok(()) };

    let today = local_day(now);
    st.complete_since.retain(|d, _| *d >= local_day(now - 86400));
    for day in [local_day(now - 86400), today] {
        let day_matches = app.db.club_day_matches(season, club, &day)?;
        let of_day: Vec<&TeamMatch> = day_matches.iter().map(|mm| &mm.m).filter(|m| !m.is_bye).collect();
        if of_day.is_empty() || of_day.iter().all(|m| m.is_validated) {
            continue;
        }
        let teams = app.tabt.teams(None, season, club).await.unwrap_or_default();
        let recorded: HashSet<String> = app.db.sheets_on(club, &day)?.into_iter().map(|s| s.id).collect();
        let e = evening(&day, club, &of_day, &teams, &recorded);
        let day_scope = mirror::scope_club_day(season, club, &day);
        let day_at = app.db.get_sync(&day_scope)?.map(|x| x.0).unwrap_or(0);
        let last = day_at.max(season_at) / 1000;
        if e.complete {
            st.complete_since.entry(day.clone()).or_insert(last);
        } else {
            st.complete_since.remove(&day);
        }
        let morning = local_unix(&day, MORNING).unwrap_or(0) + 86400;
        if !due(now, Some(last), &e, app.watchers.any(club), st.complete_since.get(&day).copied(), morning) {
            continue;
        }
        st.turn += 1;
        refresh_day(app, club, season, &day, st.turn).await?;
        tracing::debug!(club, day, complete = e.complete, "vttl poll: day");
    }
    Ok(())
}

/// Gets one day of a club again in the background (after an upload: VTTL has new data).
/// `held` = the match as the upload read it back from VTTL: immediately persisted in SQLite
/// so every reader gets it right away, even before the day answer arrives or after a restart.
pub fn refresh_day_soon(app: &Arc<App>, club: &str, season: i64, day: &str, held: Option<&TeamMatch>) {
    if let Some(m) = held {
        mirror::note_match(app, season, m);
        app.tabt.note_match(season, club, m);
    }
    let (app, club, day) = (app.clone(), club.to_string(), day.to_string());
    tokio::spawn(async move {
        if let Err(e) = refresh_day(&app, &club, season, &day, 0).await {
            tracing::warn!(club, day, "vttl refresh after upload: {e:#}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str, time: &str, score: &str, home: &str) -> TeamMatch {
        let x = format!(
            "<Envelope><Body><R><TeamMatchesEntries><MatchId>{id}</MatchId><Date>2026-11-14</Date><Time>{time}</Time>
             <HomeClub>{home}</HomeClub><AwayClub>X9</AwayClub><Score>{score}</Score>
             <MatchDetails><MatchSystem>2</MatchSystem></MatchDetails></TeamMatchesEntries></R></Body></Envelope>"
        );
        crate::tabt::parse_match(&x)
    }

    #[test]
    fn evening_of_a_club() {
        let total = rules::system(2).unwrap().games.len();
        assert_eq!(total, 16);
        let (a, b) = (m("H/1", "19:00:00", "12-4", "WVL154"), m("H/2", "14:00:00", "3-2", "X1"));
        let start = |t| local_unix("2026-11-14", t).unwrap();
        let none = HashSet::new();
        // The away match has no full result yet.
        let e = evening("2026-11-14", "WVL154", &[&a, &b], &[], &none);
        assert_eq!(e, Evening { first: start("14:00"), last: start("19:00"), complete: false, fast: true });
        // A home match without a result: fast, unless we have the record ourselves.
        let c = m("H/3", "19:00:00", "", "WVL154");
        assert!(evening("2026-11-14", "WVL154", &[&a, &c], &[], &none).fast);
        let ours: HashSet<String> = ["H/3".to_string()].into();
        let e = evening("2026-11-14", "WVL154", &[&a, &c], &[], &ours);
        assert!(!e.fast && !e.complete);
        assert!(evening("2026-11-14", "WVL154", &[&a], &[], &none).complete);
        // No hour: the whole day.
        let d = m("H/4", "", "", "X1");
        let e = evening("2026-11-14", "WVL154", &[&d], &[], &none);
        assert_eq!((e.first, e.last), (start("09:00"), start("19:00")));
    }

    #[test]
    fn when_a_call_is_due() {
        let t = |h: &str| local_unix("2026-11-14", h).unwrap();
        let morning = t("08:00") + 86400;
        let busy = Evening { first: t("19:00"), last: t("19:00"), complete: false, fast: true };
        // Before the evening: nothing.
        assert!(!due(t("18:44"), Some(t("03:00")), &busy, true, None, morning));
        assert!(due(t("18:45"), Some(t("03:00")), &busy, true, None, morning));
        // During: each minute with a watcher, each 5 minutes without.
        assert!(!due(t("20:00") + 59, Some(t("20:00")), &busy, true, None, morning));
        assert!(due(t("20:00") + 60, Some(t("20:00")), &busy, true, None, morning));
        assert!(!due(t("20:00") + 299, Some(t("20:00")), &busy, false, None, morning));
        assert!(due(t("20:00") + 300, Some(t("20:00")), &busy, false, None, morning));
        // Only our own live matches are open: the slow rate, also with a watcher.
        let own = Evening { fast: false, ..busy };
        assert!(!due(t("20:00") + 60, Some(t("20:00")), &own, true, None, morning));

        // All complete at 22:30: one check at 23:30, one at 08:00, then nothing.
        let done = Evening { complete: true, fast: false, ..busy };
        let since = Some(t("22:30"));
        assert!(!due(t("22:45"), Some(t("22:30")), &done, true, since, morning));
        assert!(due(t("23:30"), Some(t("22:30")), &done, true, since, morning));
        assert!(!due(t("23:59"), Some(t("23:30")), &done, true, since, morning));
        assert!(due(morning, Some(t("23:30")), &done, false, since, morning));
        assert!(!due(morning + 7200, Some(morning), &done, true, since, morning));

        // Not complete at the end of the evening (00:00): one check at 01:00, one at 08:00.
        let close = t("19:00") + CLOSE_AFTER;
        assert!(due(close, Some(close - 300), &busy, false, None, morning));
        assert!(!due(close + 600, Some(close), &busy, true, None, morning));
        assert!(due(close + 3600, Some(close), &busy, true, None, morning));
        assert!(!due(close + 7200, Some(close + 3600), &busy, true, None, morning));
        assert!(due(morning + 60, Some(close + 3600), &busy, false, None, morning));
    }

    #[test]
    fn only_changed_matches_are_pushed() {
        let before = vec![m("H/1", "19:00:00", "3-1", "WVL154"), m("H/2", "19:00:00", "8-8", "X1")];
        // H/1 has a new score, H/2 is the same, H/3 is new and is in the list twice.
        let after = vec![
            m("H/1", "19:00:00", "4-1", "WVL154"),
            m("H/2", "19:00:00", "8-8", "X1"),
            m("H/3", "19:00:00", "", "WVL154"),
            m("H/3", "19:00:00", "", "WVL154"),
        ];
        let ids = |v: Vec<&TeamMatch>| v.iter().map(|m| m.match_id.as_str()).collect::<Vec<_>>().join(" ");
        assert_eq!(ids(changed(&before, &after, "2026-11-14")), "H/1 H/3");
        assert_eq!(ids(changed(&before, &after, "2026-11-15")), "");
        assert_eq!(ids(changed(&after, &after, "2026-11-14")), "");
    }

    #[test]
    fn watchers_count() {
        let w = Watchers::default();
        let a = w.enter("WVL154");
        let b = w.enter("WVL154");
        assert!(w.any("WVL154"));
        drop(a);
        assert!(w.any("WVL154"));
        drop(b);
        assert!(!w.any("WVL154") && w.clubs().is_empty());

        // Division watch lifecycle via WS messages.
        let mut slot = None;
        handle_ws_watch(&w, "WVL154", r#"{"type":"watch","divisionId":9533,"week":"11"}"#, &mut slot);
        assert_eq!(w.watched_divisions(), vec![(9533, "11".to_string(), "WVL154".to_string())]);
        handle_ws_watch(&w, "WVL154", r#"{"type":"unwatch"}"#, &mut slot);
        assert!(w.watched_divisions().is_empty());
    }

    #[test]
    fn waits_after_failures() {
        assert_eq!((backoff(1), backoff(2), backoff(3), backoff(9)), (60, 120, 240, 900));
    }
}
