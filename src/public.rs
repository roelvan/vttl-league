//! Public, read-only pages: anyone with a link follows a club night or a match live, without
//! a login. Everything here is read-only and leaves out who did what (account names).
//!
//! VTTL data is read without credentials; the TabT cache is shared, so spectators mostly hit
//! the cache that the club's own users fill.

use crate::api::{ApiError, MatchDetail, division_rows, json_etag, match_list, same_club};
use crate::app::App;
use crate::boards::{BoardState, Device};
use crate::mirror;
use crate::sheets::Sheet;
use crate::tabt::TeamMatch;
use axum::Json;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Deserialize)]
pub struct ClubQuery {
    club: String,
}

#[derive(Deserialize)]
pub struct DayQuery {
    club: String,
    day: String,
}

#[derive(Deserialize)]
pub struct IdQuery {
    club: String,
    id: String,
}

/// VTTL club ids: letters, digits and a dash ("WVL154", "Vl-B234").
fn club_id(c: &str) -> Result<&str, ApiError> {
    if c.is_empty() || c.len() > 16 || !c.chars().all(|x| x.is_ascii_alphanumeric() || x == '-') {
        return Err(ApiError::BadRequest("Ongeldige club".into()));
    }
    Ok(c)
}

/// A club that VTTL knows this season, with the id as VTTL writes it. A visitor without a
/// login can only make this server ask VTTL about such a club: any other text would cost a
/// call to VTTL and a place in the cache for each new spelling.
async fn known_club(app: &App, c: &str) -> Result<String, ApiError> {
    let c = club_id(c)?;
    let season = app.tabt.current_season(None).await.map_err(|e| ApiError::Vttl(e.to_string()))?;
    let clubs = app.tabt.clubs(None, season).await.map_err(|e| ApiError::Vttl(e.to_string()))?;
    find_club(&clubs, c).ok_or_else(|| ApiError::NotFound(format!("Club {c} niet gevonden")))
}

fn find_club(clubs: &[crate::tabt::Club], c: &str) -> Option<String> {
    clubs.iter().find(|x| same_club(&x.id, c)).map(|x| x.id.clone())
}

/// The stored record without account names.
pub fn scrub(mut s: Sheet) -> Sheet {
    if let Some(u) = s.doc.get_mut("upload").and_then(Value::as_object_mut) {
        u.remove("by");
    }
    s
}

/// A push message as spectators get it: no account names, no client ids.
pub fn public_message(text: &str) -> Option<String> {
    let mut v: Value = serde_json::from_str(text).ok()?;
    let t = v.get("type")?.as_str()?;
    if !matches!(t, "ops" | "sheet" | "board" | "resync" | "vttl" | "division" | "ranking") {
        return None;
    }
    if let Some(o) = v.as_object_mut() {
        o.remove("by");
        // The record of an upload names the account that sent it (`scrub` for a stored record).
        for op in o.get_mut("ops").and_then(Value::as_array_mut).into_iter().flatten() {
            if op["p"].as_array().and_then(|p| p.first()).and_then(Value::as_str) == Some("upload")
                && let Some(v) = op.get_mut("v").and_then(Value::as_object_mut)
            {
                v.remove("by");
            }
        }
        if let Some(Value::String(c)) = o.get("clientId") {
            // Keep only the kind of writer ("board:"), so the client can tell a board result.
            let kind = if c.starts_with("board:") { "board" } else { "user" };
            o.insert("clientId".into(), Value::String(kind.into()));
        }
    }
    Some(v.to_string())
}

/// All clubs of the season, for the club search page: the id and the names only.
pub async fn clubs(State(app): State<Arc<App>>) -> Result<Json<Vec<Value>>, ApiError> {
    let season = app.tabt.current_season(None).await.map_err(|e| ApiError::Vttl(e.to_string()))?;
    let clubs = app.tabt.clubs(None, season).await.map_err(|e| ApiError::Vttl(e.to_string()))?;
    Ok(Json(clubs.iter().map(club_line).collect()))
}

fn club_line(c: &crate::tabt::Club) -> Value {
    json!({ "id": c.id, "name": c.name, "longName": c.long_name, "categoryName": c.category_name })
}

pub async fn club(State(app): State<Arc<App>>, headers: HeaderMap, Query(q): Query<ClubQuery>) -> Result<Response, ApiError> {
    let club = &known_club(&app, &q.club).await?;
    let season = app.tabt.current_season(None).await.map_err(|e| ApiError::Vttl(e.to_string()))?;
    let (info, list) = tokio::join!(app.tabt.club(None, season, club), match_list(&app, None, season, club));
    let mut list = list?;
    list["club"] = json!(info.ok().flatten());
    Ok(json_etag(&headers, &list))
}

/// Public batch club-night endpoint: scrubbed stored sheets, full VTTL matches for that day,
/// and division standings for the teams playing that day, in one response.
pub async fn day(State(app): State<Arc<App>>, headers: HeaderMap, Query(q): Query<DayQuery>) -> Result<Response, ApiError> {
    if q.day.len() != 10 {
        return Err(ApiError::BadRequest("Ongeldige datum".into()));
    }
    let club = &known_club(&app, &q.club).await?;
    let season = app.tabt.current_season(None).await.map_err(|e| ApiError::Vttl(e.to_string()))?;
    let sheets: Vec<Sheet> = app.db.sheets_on(club, &q.day)?.into_iter().map(scrub).collect();
    let matches = mirror::club_day(&app, None, season, club, &q.day).await.map_err(|e| ApiError::Vttl(e.to_string()))?;
    let mut div_ids: Vec<i64> = matches.iter().map(|mm| mm.m.division_id).filter(|id| *id > 0).collect();
    div_ids.sort_unstable();
    div_ids.dedup();
    let rank_res =
        futures_util::future::join_all(div_ids.iter().map(|id| mirror::division_ranking(&app, None, season, *id, false, club))).await;
    let rankings: serde_json::Map<String, Value> =
        div_ids.iter().zip(rank_res).filter_map(|(id, r)| r.ok().filter(|v| !v.is_empty()).map(|v| (id.to_string(), json!(v)))).collect();
    let detail_rows: Vec<MatchDetail> = matches.into_iter().map(|mm| MatchDetail { m: mm.m, fetched_at: Some(mm.fetched_at) }).collect();
    let body = json!({
        "season": season,
        "day": q.day,
        "sheets": sheets,
        "matches": detail_rows,
        "rankings": Value::Object(rankings),
    });
    Ok(json_etag(&headers, &body))
}

#[derive(Deserialize)]
pub struct DivisionQuery {
    club: String,
    id: i64,
    week: Option<String>,
}

/// A division for the division page: the standings, the weeks, and the matches of one week
/// with their details. Without `week` (or with an unknown one): the week in progress.
pub async fn division(State(app): State<Arc<App>>, headers: HeaderMap, Query(q): Query<DivisionQuery>) -> Result<Response, ApiError> {
    let club = club_id(&q.club)?;
    let vttl = |e: anyhow::Error| ApiError::Vttl(e.to_string());
    let season = app.tabt.current_season(None).await.map_err(vttl)?;
    let divisions = app.tabt.divisions(None, season).await.map_err(vttl)?;
    let division = divisions.iter().find(|d| d.id == q.id).ok_or_else(|| ApiError::NotFound(format!("Afdeling {} niet gevonden", q.id)))?;
    let today = crate::when::local_day(crate::tabt::now_ms() / 1000);

    // When the caller already picked a week, load calendar, standings and week in parallel.
    let (calendar, ranking, pre_week) = if let Some(req_week) = q.week.as_deref().filter(|w| !w.is_empty()) {
        let (c, r, w) = tokio::join!(
            mirror::division_calendar(&app, None, season, q.id),
            mirror::division_ranking(&app, None, season, q.id, true, club),
            mirror::division_week(&app, None, season, q.id, req_week, club),
        );
        (c, r, Some((req_week.to_string(), w)))
    } else {
        let (c, r) = tokio::join!(
            mirror::division_calendar(&app, None, season, q.id),
            mirror::division_ranking(&app, None, season, q.id, true, club),
        );
        (c, r, None)
    };

    let weeks = weeks_of(&calendar.map_err(vttl)?);
    let week = match q.week.as_deref().filter(|w| weeks.iter().any(|x| x.0 == *w)) {
        Some(w) => w.to_string(),
        None => current_week(&weeks, &today).unwrap_or_default(),
    };
    let mirror_matches = if week.is_empty() {
        Vec::new()
    } else if let Some((req_week, res)) = pre_week
        && req_week == week
    {
        res.map_err(vttl)?
    } else {
        mirror::division_week(&app, None, season, q.id, &week, club).await.map_err(vttl)?
    };
    let matches: Vec<TeamMatch> = mirror_matches.into_iter().map(|mm| mm.m).collect();
    let body = json!({
        "season": season,
        "division": division,
        "week": week,
        "weeks": weeks.iter().map(|(week, from, to)| json!({ "week": week, "from": from, "to": to })).collect::<Vec<_>>(),
        // The standings are an extra: the page still shows the matches when VTTL has none.
        "ranking": ranking.unwrap_or_default(),
        "rows": division_rows(&matches, division, club),
        "matches": matches,
    });
    Ok(json_etag(&headers, &body))
}

/// The standings of the divisions of the teams of a club, by division id: the place of a team
/// in the club night cards. Served immediately from SQLite when warm.
pub async fn rankings(State(app): State<Arc<App>>, Query(q): Query<ClubQuery>) -> Result<Json<Value>, ApiError> {
    let club = &known_club(&app, &q.club).await?;
    let vttl = |e: anyhow::Error| ApiError::Vttl(e.to_string());
    let season = app.tabt.current_season(None).await.map_err(vttl)?;
    let mut ids: Vec<i64> = app.tabt.teams(None, season, club).await.map_err(vttl)?.iter().map(|t| t.division_id).collect();
    ids.sort_unstable();
    ids.dedup();
    let all = futures_util::future::join_all(ids.iter().map(|id| mirror::division_ranking(&app, None, season, *id, false, club))).await;
    // A division without standings (a cup, or a failed call) is left out.
    let out: serde_json::Map<String, Value> =
        ids.iter().zip(all).filter_map(|(id, r)| r.ok().filter(|r| !r.is_empty()).map(|r| (id.to_string(), json!(r)))).collect();
    Ok(Json(Value::Object(out)))
}

/// The weeks of a calendar in the order of play: (name, first day, last day).
fn weeks_of(calendar: &[TeamMatch]) -> Vec<(String, String, String)> {
    let mut weeks: Vec<(String, String, String)> = Vec::new();
    for m in calendar.iter().filter(|m| !m.week.is_empty() && !m.date.is_empty()) {
        match weeks.iter_mut().find(|w| w.0 == m.week) {
            Some(w) => {
                if m.date < w.1 { w.1 = m.date.clone() }
                if m.date > w.2 { w.2 = m.date.clone() }
            }
            None => weeks.push((m.week.clone(), m.date.clone(), m.date.clone())),
        }
    }
    weeks.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));
    weeks
}

/// The first week that is not over on `today`, else the last week of the season.
fn current_week(weeks: &[(String, String, String)], today: &str) -> Option<String> {
    weeks.iter().find(|w| w.2.as_str() >= today).or(weeks.last()).map(|w| w.0.clone())
}

pub async fn sheets(State(app): State<Arc<App>>, Query(q): Query<DayQuery>) -> Result<Json<Vec<Sheet>>, ApiError> {
    Ok(Json(app.db.sheets_on(club_id(&q.club)?, &q.day)?.into_iter().map(scrub).collect()))
}

pub async fn sheet(State(app): State<Arc<App>>, Query(q): Query<IdQuery>) -> Result<Json<Sheet>, ApiError> {
    app.db
        .sheet(club_id(&q.club)?, &q.id)?
        .map(|s| Json(scrub(s)))
        .ok_or_else(|| ApiError::NotFound(format!("Wedstrijd {} heeft nog geen live gegevens", q.id)))
}

pub async fn team_match(State(app): State<Arc<App>>, Query(q): Query<IdQuery>) -> Result<Json<MatchDetail>, ApiError> {
    let club = &known_club(&app, &q.club).await?;
    let season = app.tabt.current_season(None).await.map_err(|e| ApiError::Vttl(e.to_string()))?;
    let mm = mirror::one_match(&app, None, season, club, &q.id)
        .await
        .map_err(|e| ApiError::Vttl(e.to_string()))?
        .filter(|mm| same_club(&mm.m.home_club, club) || same_club(&mm.m.away_club, club))
        .ok_or_else(|| ApiError::NotFound(format!("Wedstrijd {} niet gevonden", q.id)))?;
    Ok(Json(MatchDetail { m: mm.m, fetched_at: Some(mm.fetched_at) }))
}

#[derive(Deserialize)]
pub struct PlayerQuery {
    club: String,
    id: i64,
}

/// A player for the player widget, or null. A visitor without a login cannot make this
/// server ask VTTL for any member number: only for a player in a line-up of the club, and
/// then with the guest session of VTTL, one call at a time (`queued_player`). The answer
/// goes in the cache, so a player costs one call per day for all visitors together.
pub async fn player(State(app): State<Arc<App>>, Query(q): Query<PlayerQuery>) -> Result<Json<Option<crate::tabt::PlayerInfo>>, ApiError> {
    let club = club_id(&q.club)?;
    if known_players(&app, club, vec![q.id]).await?.is_empty() {
        return Ok(Json(None));
    }
    Ok(Json(crate::api::queued_player(&app, q.id).await.map_err(|e| ApiError::Vttl(e.to_string()))?))
}

#[derive(Deserialize)]
pub struct WarmBody {
    club: String,
    ids: Vec<i64>,
}

/// A spectator opened a match: get its players in the background, as for a member, with the
/// guest session of VTTL. Only the players that `player` gives too.
pub async fn warm_players(State(app): State<Arc<App>>, Json(b): Json<WarmBody>) -> Result<axum::http::StatusCode, ApiError> {
    let club = club_id(&b.club)?;
    let ids = known_players(&app, club, b.ids.into_iter().take(crate::api::WARM_MAX).collect()).await?;
    crate::api::warm(app, None, ids);
    Ok(axum::http::StatusCode::NO_CONTENT)
}

/// The players of `ids` that a spectator can ask for: those that the cache has, and those in
/// a line-up of the club (in a match sheet, or in a match of the season as VTTL has it).
/// From the database and the cache only: this never calls VTTL for the matches.
async fn known_players(app: &App, club: &str, ids: Vec<i64>) -> Result<Vec<i64>, ApiError> {
    let mut known = Vec::new();
    let mut rest = Vec::new();
    for id in ids.into_iter().filter(|id| *id > 0) {
        if app.tabt.has_player(id) || app.db.sheet_has_player(club, id)? {
            known.push(id);
        } else {
            rest.push(id);
        }
    }
    if rest.is_empty() {
        return Ok(known);
    }
    let season = app.tabt.current_season(None).await.map_err(|e| ApiError::Vttl(e.to_string()))?;
    let mut still = Vec::new();
    for id in rest {
        if app.db.mirror_has_player(season, club, id)? {
            known.push(id);
        } else {
            still.push(id);
        }
    }
    if still.is_empty() {
        return Ok(known);
    }
    if let Some((_, matches)) = app.tabt.club_matches_cached(season, club) {
        let played: std::collections::HashSet<i64> = matches
            .iter()
            .filter_map(|m| m.details.as_ref())
            .flat_map(|d| d.home_players.iter().chain(&d.away_players))
            .map(|p| p.unique_index)
            .collect();
        known.extend(still.into_iter().filter(|id| played.contains(id)));
    }
    Ok(known)
}

pub async fn boards(State(app): State<Arc<App>>, Query(q): Query<ClubQuery>) -> Result<Json<Value>, ApiError> {
    let club = club_id(&q.club)?;
    let devices: Vec<Device> = app.db.devices(club)?;
    let states: Vec<BoardState> = app.db.links_of(club)?.iter().filter_map(|d| app.boards.state(d)).collect();
    let auto_sends = app.db.auto_sends_of(club)?;
    Ok(Json(json!({ "devices": devices, "states": states, "autoSends": auto_sends })))
}

pub async fn ws(State(app): State<Arc<App>>, Query(q): Query<ClubQuery>, upgrade: WebSocketUpgrade) -> Result<Response, ApiError> {
    // The poller reads VTTL for every club that somebody watches: only for a real club.
    let club = match known_club(&app, &q.club).await {
        Ok(c) => c,
        // VTTL is away and the club list is not in the cache: a club with members here is real.
        Err(ApiError::Vttl(_)) => {
            let c = club_id(&q.club)?;
            app.db.session_clubs()?.into_iter().find(|x| same_club(x, c)).ok_or_else(|| ApiError::Vttl("VTTL is niet bereikbaar".into()))?
        }
        Err(e) => return Err(e),
    };
    Ok(upgrade.on_upgrade(move |socket| run_ws(app, club, socket)))
}

async fn run_ws(app: Arc<App>, club: String, mut socket: WebSocket) {
    let _watching = app.watchers.enter(&club);
    let mut _watching_div = None;
    let mut rx = app.events.subscribe();
    let mut ping = tokio::time::interval(std::time::Duration::from_secs(25));
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                // "Vl-B234" and "VLB234" are the same club.
                Ok((c, text)) if same_club(&c, &club) => {
                    if let Some(t) = public_message(&text)
                        && socket.send(Message::Text(t.into())).await.is_err() { break; }
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if socket.send(Message::Text(r#"{"type":"resync"}"#.into())).await.is_err() { break; }
                }
                Err(_) => break,
            },
            _ = ping.tick() => {
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() { break; }
            }
            // Spectators only listen, except for registering which live division week they view.
            msg = socket.recv() => match msg {
                Some(Ok(Message::Text(t))) => crate::poller::handle_ws_watch(&app.watchers, &club, &t, &mut _watching_div),
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_lose_account_names() {
        let t = public_message(r#"{"type":"ops","id":"S/1","rev":3,"clientId":"abc-123","ops":[],"by":"jan"}"#).unwrap();
        let v: Value = serde_json::from_str(&t).unwrap();
        assert!(v.get("by").is_none());
        assert_eq!(v["clientId"], "user");
        let t = public_message(r#"{"type":"ops","clientId":"board:b1","by":"jan"}"#).unwrap();
        assert!(t.contains(r#""clientId":"board""#));
        assert!(public_message(r#"{"type":"upload","id":"S/1"}"#).is_none());
        // The record of an upload: the account goes out, the rest stays.
        let t = public_message(r#"{"type":"ops","clientId":"server:upload","ops":[{"p":["upload"],"v":{"by":"jan","ok":true}},{"p":["comments"],"v":"by jan"}]}"#).unwrap();
        let v: Value = serde_json::from_str(&t).unwrap();
        assert_eq!(v["ops"][0]["v"], json!({ "ok": true }));
        assert_eq!(v["ops"][1]["v"], "by jan");
        // Division and ranking background pushes pass through to spectators.
        assert!(public_message(r#"{"type":"division","divisionId":9533,"week":"06"}"#).is_some());
        assert!(public_message(r#"{"type":"ranking","divisionId":9533,"ranking":[]}"#).is_some());
    }

    #[test]
    fn only_a_club_of_vttl() {
        let club = |id: &str| crate::tabt::Club { id: id.into(), name: String::new(), long_name: String::new(), category: 0, category_name: String::new(), venues: vec![] };
        let clubs = [club("WVL154"), club("Vl-B234")];
        assert_eq!(find_club(&clubs, "wvl154").as_deref(), Some("WVL154"));
        assert_eq!(find_club(&clubs, "VLB234").as_deref(), Some("Vl-B234"));
        assert_eq!(find_club(&clubs, "WVL999"), None);
    }

    #[test]
    fn scrub_upload_account() {
        let s = Sheet { id: "S/1".into(), rev: 1, day: "d".into(), season: 1, doc: json!({ "upload": { "by": "jan", "ok": true } }) };
        let s = scrub(s);
        assert!(s.doc["upload"].get("by").is_none());
        assert_eq!(s.doc["upload"]["ok"], true);
    }

    #[test]
    fn club_list_has_no_venues() {
        let c = crate::tabt::Club { id: "WVL154".into(), name: "Zonnebeke".into(), long_name: "TTC Zonnebeke".into(), category: 9, category_name: "West-Vlaanderen".into(), venues: vec![] };
        assert_eq!(club_line(&c), json!({ "id": "WVL154", "name": "Zonnebeke", "longName": "TTC Zonnebeke", "categoryName": "West-Vlaanderen" }));
    }

    #[test]
    fn weeks_in_play_order() {
        let m = |week: &str, date: &str| {
            crate::tabt::parse_match(&format!(
                "<Envelope><Body><R><TeamMatchesEntries><MatchId>A/1</MatchId><WeekName>{week}</WeekName><Date>{date}</Date><HomeClub>A1</HomeClub><AwayClub>B2</AwayClub></TeamMatchesEntries></R></Body></Envelope>"
            ))
        };
        // Week 02 was moved to a later day than week 03; a match without a date does not count.
        let weeks = weeks_of(&[m("01", "2026-09-19"), m("01", "2026-09-18"), m("03", "2026-10-03"), m("02", "2026-10-10"), m("04", "")]);
        let names: Vec<&str> = weeks.iter().map(|w| w.0.as_str()).collect();
        assert_eq!(names, ["01", "03", "02"]);
        assert_eq!((weeks[0].1.as_str(), weeks[0].2.as_str()), ("2026-09-18", "2026-09-19"));
        assert_eq!(current_week(&weeks, "2026-09-19").as_deref(), Some("01"));
        assert_eq!(current_week(&weeks, "2026-09-20").as_deref(), Some("03"));
        assert_eq!(current_week(&weeks, "2027-01-01").as_deref(), Some("02"));
        assert_eq!(current_week(&[], "2027-01-01"), None);
    }

    #[test]
    fn club_ids() {
        assert!(club_id("WVL154").is_ok());
        assert!(club_id("Vl-B234").is_ok());
        assert!(club_id("x'; drop").is_err());
        assert!(club_id("").is_err());
    }
}
