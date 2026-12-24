//! Reading breaks: while a member is away, their deadlines wait. The breaks are stored, and
//! [`Breaks::push_back`] shifts each deadline when it is read; nothing is written on the items.

use std::collections::HashMap;

use axum::{
    Form, Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect},
};
use jiff::{Span, Timestamp, civil::Date};
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqliteExecutor};
use utoipa::ToSchema;

use crate::{
    account::{ApiError, settings_page},
    app::AppState,
    auth::{self, User},
    db,
    i18n::Lang,
    items::{api_error, parse_time},
    web::{Ctx, Result},
};

/// The longest break. It catches a year mistyped.
const MAX_DAYS: i64 = 365;

/// One member's breaks, each from its start to its end, oldest first and never overlapping.
#[derive(Debug, Default, Clone)]
pub struct Breaks(Vec<(Timestamp, Timestamp)>);

impl Breaks {
    pub async fn of(db: impl SqliteExecutor<'_>, user_id: &str) -> sqlx::Result<Breaks> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT started_at, ends_at FROM breaks WHERE user_id = ? ORDER BY started_at",
        )
        .bind(user_id)
        .fetch_all(db)
        .await?;
        let times = rows.iter().map(|(s, e)| (parse_time(s), parse_time(e)));
        Ok(Breaks(times.collect()))
    }

    /// Those of each member of `list_id` who took any, by user id.
    pub async fn of_members(
        db: impl SqliteExecutor<'_>,
        list_id: &str,
    ) -> sqlx::Result<HashMap<String, Breaks>> {
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT b.user_id, b.started_at, b.ends_at FROM breaks b \
             JOIN memberships m ON m.user_id = b.user_id AND m.list_id = ? ORDER BY b.started_at",
        )
        .bind(list_id)
        .fetch_all(db)
        .await?;
        let mut breaks: HashMap<String, Breaks> = HashMap::new();
        for (user_id, start, end) in rows {
            let theirs = &mut breaks.entry(user_id).or_default().0;
            theirs.push((parse_time(&start), parse_time(&end)));
        }
        Ok(breaks)
    }

    /// When a time to live that starts at `from`, and would be over at `until`, is over once it
    /// waits during each break. One that is over before a break starts is not revived by it.
    pub fn push_back(&self, from: Timestamp, until: Timestamp) -> Timestamp {
        self.0.iter().fold(until, |until, &(start, end)| {
            let waits_from = start.max(from);
            if until > waits_from && end > waits_from {
                until + end.duration_since(waits_from)
            } else {
                until
            }
        })
    }

    /// The start and end of the break that is on at `now`.
    fn ongoing(&self, now: Timestamp) -> Option<(Timestamp, Timestamp)> {
        let mut breaks = self.0.iter().copied();
        breaks.find(|(start, end)| *start <= now && now < *end)
    }

    /// When times to live run again: at the end of the break that is on, or already, `now`.
    pub fn resume(&self, now: Timestamp) -> Timestamp {
        self.ongoing(now).map_or(now, |(_, end)| end)
    }

    /// The break that is on at `now`, if any, as `user`, who takes them, sees it.
    pub fn current(&self, user: &User, now: Timestamp) -> Option<Break> {
        self.ongoing(now).map(|(_, end)| Break {
            back_on: end.to_zoned_datetime(user.zone()).date().to_string(),
            ends_at: end.to_string(),
        })
    }
}

/// The reading break that is on.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Break {
    /// The day I am back, in my timezone, as `2027-01-11`.
    pub back_on: String,
    /// When my deadlines run again: the start of that day.
    pub ends_at: String,
}

impl Break {
    /// "On a break until 2027-01-11".
    pub fn notice(&self, lang: &Lang) -> String {
        lang.t_args("break-on", &[("date", &self.back_on)])
    }
}

/// The first and last days `user` can be back on.
pub fn days(user: &User, now: Timestamp) -> (Date, Date) {
    let today = now.to_zoned_datetime(user.zone()).date();
    let day = |n: i64| today.saturating_add(Span::new().days(n));
    (day(1), day(MAX_DAYS))
}

/// Starts a break until the day `back_on`, or moves the end of the one that is on. The error is
/// the translation key of a refusal.
async fn start(
    state: &AppState,
    user: &User,
    back_on: &str,
) -> anyhow::Result<std::result::Result<(), &'static str>> {
    let mut tx = db::write(&state.db).await?;
    // Once no other request can write, or a break ended meanwhile would still look on.
    let now = state.clock.now();
    let (first, last) = days(user, now);
    let day = Date::strptime("%Y-%m-%d", back_on.trim()).ok();
    let Some(day) = day.filter(|d| (first..=last).contains(d)) else {
        return Ok(Err("error-break-date"));
    };
    // The first moment of that day, even where the clocks change at midnight.
    let ends_at = day.to_zoned_datetime(user.zone())?.timestamp().to_string();
    // The one that is on keeps its start.
    sqlx::query(
        "INSERT INTO breaks (user_id, started_at, ends_at) VALUES (?1, COALESCE( \
         (SELECT started_at FROM breaks WHERE user_id = ?1 AND ends_at > ?2), ?2), ?3) \
         ON CONFLICT (user_id, started_at) DO UPDATE SET ends_at = excluded.ends_at",
    )
    .bind(&user.id)
    .bind(now.to_string())
    .bind(&ends_at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!("break set");
    Ok(Ok(()))
}

/// Ends `user`'s break now, if one is on.
async fn end(state: &AppState, user: &User) -> sqlx::Result<()> {
    let mut tx = db::write(&state.db).await?;
    // Under the lock, as in `start`.
    let now = state.clock.now().to_string();
    let ended = sqlx::query("UPDATE breaks SET ends_at = ?1 WHERE user_id = ?2 AND ends_at > ?1")
        .bind(now)
        .bind(&user.id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await?;
    if ended > 0 {
        tracing::info!("break ended");
    }
    Ok(())
}

/// Before `user_id`'s timezone becomes `zone`: the break that is on still ends as the same day
/// starts, in the new zone, or now if it has started there. Call it in the [`db::write`] that
/// changes the timezone.
pub(crate) async fn change_zone(
    conn: &mut SqliteConnection,
    user_id: &str,
    zone: &str,
    now: Timestamp,
) -> anyhow::Result<()> {
    let old: String = sqlx::query_scalar("SELECT timezone FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_one(&mut *conn)
        .await?;
    let ongoing = Breaks::of(&mut *conn, user_id).await?.ongoing(now);
    let Some((start, end)) = ongoing.filter(|_| old != zone) else {
        return Ok(());
    };
    let day = end.to_zoned_datetime(auth::zone(&old)).date();
    let end = day.to_zoned_datetime(auth::zone(zone))?.timestamp();
    sqlx::query("UPDATE breaks SET ends_at = ? WHERE user_id = ? AND started_at = ?")
        .bind(end.max(now).to_string())
        .bind(user_id)
        .bind(start.to_string())
        .execute(conn)
        .await?;
    Ok(())
}

/// My reading break, or null when none is on.
#[utoipa::path(get, path = "/api/v1/break", tag = "account", responses(
    (status = OK, body = Option<Break>),
    (status = UNAUTHORIZED, description = "Not logged in"),
))]
pub async fn get_break(State(state): State<AppState>, user: User) -> Result {
    let breaks = Breaks::of(&state.db, &user.id).await?;
    Ok(Json(breaks.current(&user, state.clock.now())).into_response())
}

/// The day I am back.
#[derive(Debug, Deserialize, ToSchema)]
pub struct BreakChange {
    /// As `2027-01-11`, in my timezone: from tomorrow to 365 days from now.
    pub back_on: String,
}

/// Take a reading break from now until a day, or change the day of the one that is on. My
/// unread items wait meanwhile: each `deadline` moves by the length of the break, and what is
/// added during it has its whole time to live from my return. An item whose importance is lowered
/// can still expire, as its new time counts from the day it was added. Other members' deadlines do
/// not move, and they are not told. What already expired stays so. Moved deadlines do not count as
/// changes for `updated_since`: read the lists again.
#[utoipa::path(put, path = "/api/v1/break", tag = "account", request_body = BreakChange, responses(
    (status = OK, body = Break),
    (status = UNAUTHORIZED, description = "Not logged in"),
    (status = FORBIDDEN, description = "Missing CSRF token"),
    (status = UNPROCESSABLE_ENTITY, description = "Not a date, or out of range", body = ApiError),
))]
pub async fn put_break(
    State(state): State<AppState>,
    user: User,
    headers: HeaderMap,
    Json(change): Json<BreakChange>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(key) = start(&state, &user, &change.back_on).await? {
        return Ok(api_error(StatusCode::UNPROCESSABLE_ENTITY, key));
    }
    let breaks = Breaks::of(&state.db, &user.id).await?;
    Ok(Json(breaks.current(&user, state.clock.now())).into_response())
}

/// End my reading break now: my deadlines then move only by the time it lasted. Does nothing when
/// none is on.
#[utoipa::path(delete, path = "/api/v1/break", tag = "account", responses(
    (status = NO_CONTENT, description = "No break is on"),
    (status = UNAUTHORIZED, description = "Not logged in"),
    (status = FORBIDDEN, description = "Missing CSRF token"),
))]
pub async fn delete_break(State(state): State<AppState>, user: User, headers: HeaderMap) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    end(&state, &user).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
pub struct StartForm {
    #[serde(default)]
    csrf: String,
    #[serde(default)]
    back_on: String,
}

/// The form in Settings: starts a break, or changes when it ends.
pub async fn start_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    headers: HeaderMap,
    Form(form): Form<StartForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    match start(&state, &user, &form.back_on).await? {
        Ok(()) => Ok(Redirect::to("/settings?saved").into_response()),
        Err(key) => {
            settings_page(&state, &headers, user, ctx, "preferences", Some(key), None).await
        }
    }
}

#[derive(Deserialize)]
pub struct EndForm {
    #[serde(default)]
    csrf: String,
}

/// End the break, in Settings.
pub async fn end_form(
    State(state): State<AppState>,
    user: User,
    headers: HeaderMap,
    Form(form): Form<EndForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    end(&state, &user).await?;
    Ok(Redirect::to("/settings?saved").into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::SignedDuration;

    #[test]
    fn a_time_to_live_waits_during_breaks() {
        let t0: Timestamp = "2026-01-01T00:00:00Z".parse().unwrap();
        let h = |n: i64| t0 + SignedDuration::from_hours(n);
        let breaks = Breaks(vec![(h(100), h(150)), (h(200), h(210))]);
        for (from, until, over, what) in [
            (0, 90, 90, "over before"),
            (0, 100, 100, "over as the first starts"),
            (0, 101, 151, "an hour left at the first"),
            (0, 149, 199, "over between the two, thanks to the first"),
            (0, 150, 200, "over as the second starts"),
            (0, 160, 220, "both"),
            (
                120,
                140,
                170,
                "added during the first, over before the second",
            ),
            (120, 180, 220, "added during the first, then both"),
            (150, 180, 180, "added as the first ends"),
            (205, 215, 220, "added during the second"),
            (210, 300, 300, "added after"),
        ] {
            assert_eq!(breaks.push_back(h(from), h(until)), h(over), "{what}");
        }
        assert_eq!(breaks.resume(h(120)), h(150));
        assert_eq!(breaks.resume(h(150)), h(150));
        assert_eq!(Breaks::default().push_back(h(0), h(9)), h(9));
        // Ended in the second it started.
        assert_eq!(Breaks(vec![(h(1), h(1))]).push_back(h(0), h(9)), h(9));
    }
}
