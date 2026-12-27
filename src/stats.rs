//! Statistics: what came in and what became of it, for me over my lists, and for all the members of
//! one list. Facts only: nothing here decides anything.

use std::{collections::HashMap, ops::Range};

use askama::Template;
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use jiff::{Timestamp, ToSpan, civil::Date};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use utoipa::{IntoParams, ToSchema};

use crate::{
    account::ApiError,
    app::AppState,
    auth::User,
    items::{
        self, Importance, ItemView, MemberState, Permission, Reason, access, api_error, parse_time,
    },
    lists::my_lists,
    web::{Ctx, Result, render},
};

/// From how many items in, and how many times those read, a list takes in far more than I read. The
/// page says the second in words.
const MANY: i64 = 10;
const FAR_MORE: i64 = 3;

/// Why and when an item left a member's queue; None while it is there.
type Left = Option<(Reason, Timestamp)>;

/// What became, within `period`, of one item for several members, or of one link for me through its
/// copies: read if any was read, else not interesting if any was, else expired once all are. An
/// item read before `period` stays read, whatever happens to it next.
fn outcome(left: &[Left], period: &Range<Timestamp>) -> Option<Reason> {
    for reason in [Reason::Read, Reason::NotInteresting] {
        let mut dates = left.iter().flatten().filter(|l| l.0 == reason).peekable();
        if dates.peek().is_some() {
            return dates.any(|l| period.contains(&l.1)).then_some(reason);
        }
    }
    let left: Option<Vec<_>> = left.iter().copied().collect();
    let last = left?.into_iter().map(|(_, at)| at).max()?;
    period.contains(&last).then_some(Reason::Expired)
}

/// What became, within `period`, of an item for its whole list, from its members' states.
pub(crate) fn of_item(states: &[MemberState], period: &Range<Timestamp>) -> Option<Reason> {
    let left: Vec<Left> = states.iter().map(|s| s.reason.zip(s.archived_at)).collect();
    outcome(&left, period)
}

/// What became of some items, each counted once. A star has no date: the favourites are among the
/// items counted here, or that came in.
#[derive(Debug, Default, Serialize, ToSchema)]
pub struct Outcomes {
    /// Read by at least one member since then.
    pub read: i64,
    /// Marked not interesting by a member since then, and read by none.
    pub not_interesting: i64,
    /// Expired for its last member since then: neither read nor marked not interesting by any.
    pub expired: i64,
    /// Starred by a member, among the items counted here or added since then.
    pub favourite: i64,
}

impl Outcomes {
    /// Counts an item with its [`outcome`], if any, `came_in` telling whether it came in.
    fn add(&mut self, outcome: Option<Reason>, came_in: bool, favourite: bool) {
        match outcome {
            Some(Reason::Read) => self.read += 1,
            Some(Reason::NotInteresting) => self.not_interesting += 1,
            Some(Reason::Expired) => self.expired += 1,
            None => {}
        }
        self.favourite += i64::from(favourite && (came_in || outcome.is_some()));
    }
}

/// What became of a list's items of one importance, for all its members.
#[derive(Debug, Serialize, ToSchema)]
pub struct ListStats {
    pub importance: Importance,
    #[serde(flatten)]
    pub outcomes: Outcomes,
}

/// What became of the items of list `list_id` since `since`, by importance.
// Reads every member's state on the whole list, as the API does for the states.
pub(crate) async fn of_list(
    db: &SqlitePool,
    list_id: &str,
    since: Timestamp,
    now: Timestamp,
) -> sqlx::Result<Vec<ListStats>> {
    let period = since..Timestamp::MAX;
    let items: Vec<(String, Importance, String)> =
        sqlx::query_as("SELECT id, importance, created_at FROM items WHERE list_id = ?")
            .bind(list_id)
            .fetch_all(db)
            .await?;
    let states = items::states(&mut *db.acquire().await?, list_id, None, now).await?;
    let mut stats = Importance::ALL.map(|importance| ListStats {
        importance,
        outcomes: Outcomes::default(),
    });
    for (id, importance, created_at) in items {
        // None if it was deleted or moved meanwhile.
        let (Some(states), Some(row)) = (
            states.get(&id),
            stats.iter_mut().find(|s| s.importance == importance),
        ) else {
            continue;
        };
        let came_in = period.contains(&parse_time(&created_at));
        let favourite = states.iter().any(|s| s.favourite);
        row.outcomes
            .add(of_item(states, &period), came_in, favourite);
    }
    Ok(stats.into())
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct StatsQuery {
    /// RFC 3339: only what happened from then on. Everything without it.
    #[serde(default)]
    since: String,
}

/// What became of a list's items, by importance and for all its members together: how many were
/// read, marked not interesting, expired or starred since a moment. Each item counts once, by where
/// it stands now: an item put back in a queue is no longer read.
#[utoipa::path(get, path = "/api/v1/lists/{id}/stats", tag = "lists",
    params(("id" = String, Path, description = "List id"), StatsQuery),
    responses(
        (status = OK, body = Vec<ListStats>, description = "One for each importance, from must to low"),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = NOT_FOUND, description = "No such list, or not a member"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid `since`", body = ApiError),
    ))]
pub async fn get_list_stats(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Query(query): Query<StatsQuery>,
) -> Result {
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Viewer).await? {
        return Ok(status.into_response());
    }
    let since = match query.since.trim() {
        "" => Timestamp::MIN,
        since => match since.parse() {
            Ok(since) => since,
            Err(_) => {
                return Ok(api_error(StatusCode::UNPROCESSABLE_ENTITY, "error-since"));
            }
        },
    };
    let stats = of_list(&state.db, &id, since, state.clock.now()).await?;
    Ok(Json(stats).into_response())
}

/// The first day of the `months` that end on `to`, included.
fn months_before(to: Date, months: i64) -> Date {
    to.saturating_add(1.day()).saturating_sub(months.months())
}

/// The first day of the last month for `user`, and when it starts.
pub(crate) fn last_month(user: &User, now: Timestamp) -> anyhow::Result<(Date, Timestamp)> {
    let from = months_before(now.to_zoned_datetime(user.zone()).date(), 1);
    Ok((from, from.to_zoned_datetime(user.zone())?.timestamp()))
}

/// How long some items take together.
#[derive(Default)]
struct Length {
    minutes: i64,
    /// How many have no length, and so are left out.
    unknown: i64,
}

impl Length {
    fn add(&mut self, minutes: Option<i64>) {
        self.minutes += minutes.unwrap_or(0);
        self.unknown += i64::from(minutes.is_none());
    }

    /// Such as `45 min` or `3 h 20 min`.
    fn text(&self, ctx: &Ctx) -> String {
        let (hours, minutes) = (self.minutes / 60, self.minutes % 60);
        let hours = (hours > 0).then(|| ctx.lang.t_n("stats-hours", hours));
        let minutes =
            (minutes > 0 || hours.is_none()).then(|| ctx.lang.t_n("read-minutes", minutes));
        let parts: Vec<String> = hours.into_iter().chain(minutes).collect();
        parts.join(" ")
    }
}

/// What came in for me and what I did with it, on one list, or over all of them with each link once.
#[derive(Default)]
struct Tally {
    came_in: i64,
    came_in_length: Length,
    read_length: Length,
    outcomes: Outcomes,
}

impl Tally {
    /// Counts one item, or one link by its copies.
    fn add(&mut self, copies: &[&Mine], period: &Range<Timestamp>) {
        let left: Vec<Left> = copies.iter().map(|c| c.left).collect();
        let outcome = outcome(&left, period);
        let came_in = copies.iter().any(|c| period.contains(&c.came_in));
        let minutes = copies.iter().find_map(|c| c.view.item.read_minutes);
        if came_in {
            self.came_in += 1;
            self.came_in_length.add(minutes);
        }
        if outcome == Some(Reason::Read) {
            self.read_length.add(minutes);
        }
        let favourite = copies.iter().any(|c| c.view.favourite);
        self.outcomes.add(outcome, came_in, favourite);
    }

    /// How many left my queue.
    fn went_out(&self) -> i64 {
        self.outcomes.read + self.outcomes.not_interesting + self.outcomes.expired
    }

    fn is_empty(&self) -> bool {
        self.came_in + self.went_out() == 0
    }

    /// The parts of the bar of what left my queue: a class, where it starts and how wide it is, in
    /// percents of `scale` items.
    fn parts(&self, scale: i64) -> Vec<(&'static str, f64, f64)> {
        let out = &self.outcomes;
        let mut start = 0;
        [
            (Reason::Read, out.read),
            (Reason::NotInteresting, out.not_interesting),
            (Reason::Expired, out.expired),
        ]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(reason, n)| {
            let part = (reason.key(), percent(start, scale), percent(n, scale));
            start += n;
            part
        })
        .collect()
    }

    /// Whether far more came in than I read.
    fn far_more(&self) -> bool {
        self.came_in >= MANY && self.came_in >= FAR_MORE * self.outcomes.read
    }
}

fn percent(n: i64, scale: i64) -> f64 {
    n as f64 * 100.0 / scale.max(1) as f64
}

/// An item of one of my lists.
struct Mine {
    view: ItemView,
    came_in: Timestamp,
    left: Left,
}

impl Mine {
    /// None if it never was in my queue: it had expired when I joined its list, at `joined`.
    fn new(view: ItemView, joined: Option<Timestamp>) -> Option<Mine> {
        let created = parse_time(&view.item.created_at);
        let left = view.reason.zip(view.archived_at.as_deref().map(parse_time));
        let missed = matches!((left, joined), (Some((Reason::Expired, at)), Some(j)) if at <= j);
        (!missed).then(|| Mine {
            came_in: joined.map_or(created, |j| j.max(created)),
            left,
            view,
        })
    }
}

/// My statistics for `period`: over all my lists, then for each that has any, in the sidebar's order.
async fn mine(
    db: &SqlitePool,
    user_id: &str,
    period: &Range<Timestamp>,
    now: Timestamp,
) -> sqlx::Result<(Tally, Vec<(String, Tally)>)> {
    // Not of the lists I made: what is older there was imported or moved, with my own dates.
    let joined: Vec<(String, String)> = sqlx::query_as(
        "SELECT m.list_id, m.created_at FROM memberships m JOIN lists l ON l.id = m.list_id \
         WHERE m.user_id = ? AND m.created_at > l.created_at",
    )
    .bind(user_id)
    .fetch_all(db)
    .await?;
    let joined: HashMap<String, Timestamp> = joined
        .into_iter()
        .map(|(list, at)| (list, parse_time(&at)))
        .collect();
    let items: Vec<Mine> = items::all(db, user_id, now)
        .await?
        .into_iter()
        .filter_map(|view| {
            let joined = joined.get(&view.item.list_id).copied();
            Mine::new(view, joined)
        })
        .collect();
    let mut links: HashMap<&str, Vec<&Mine>> = HashMap::new();
    let mut lists: HashMap<&str, Tally> = HashMap::new();
    for item in &items {
        let list = lists.entry(&item.view.item.list_id).or_default();
        list.add(&[item], period);
        links
            .entry(&item.view.item.canonical_url)
            .or_default()
            .push(item);
    }
    let mut total = Tally::default();
    for copies in links.values() {
        total.add(copies, period);
    }
    let lists = my_lists(db, user_id)
        .await?
        .into_iter()
        .filter_map(|l| Some((l.name, lists.remove(l.id.as_str())?)))
        .filter(|(_, tally)| !tally.is_empty())
        .collect();
    Ok((total, lists))
}

/// The period asked for: days as `2027-01-11`, both included.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct PeriodQuery {
    from: String,
    to: String,
}

impl PeriodQuery {
    /// Its days, with the month up to today for what is not given, and its bounds for `user`. None
    /// if it is not valid.
    fn period(&self, user: &User, now: Timestamp) -> Option<(Date, Date, Range<Timestamp>)> {
        let day = |given: &str, default: Date| match given.trim() {
            "" => Some(default),
            given => Date::strptime("%Y-%m-%d", given).ok(),
        };
        let start = |day: Date| Some(day.to_zoned_datetime(user.zone()).ok()?.timestamp());
        let to = day(&self.to, now.to_zoned_datetime(user.zone()).date())?;
        let from = day(&self.from, months_before(to, 1))?;
        let bounds = start(from)?..start(to.tomorrow().ok()?)?;
        (from <= to).then_some((from, to, bounds))
    }
}

/// The periods one click away, up to today: a message and how many months.
const SHORTCUTS: [(&str, i64); 3] = [
    ("stats-last-month", 1),
    ("stats-last-quarter", 3),
    ("stats-last-year", 12),
];

#[derive(Template)]
#[template(path = "stats.html")]
struct StatsPage {
    ctx: Ctx,
    /// A message, the first day, and whether it is the period shown.
    shortcuts: [(&'static str, String, bool); 3],
    /// As typed if refused.
    from: String,
    to: String,
    /// None if the period was refused.
    stats: Option<(Tally, Vec<(String, Tally)>)>,
}

impl StatsPage {
    /// Whether the days are not those of a shortcut.
    fn other_days(&self) -> bool {
        !self.shortcuts.iter().any(|s| s.2)
    }
}

/// How many items the widest bar stands for: the same for all, so that they compare.
fn scale(total: &Tally, lists: &[(String, Tally)]) -> i64 {
    lists
        .iter()
        .map(|(_, tally)| tally)
        .chain([total])
        .map(|t| t.came_in.max(t.went_out()))
        .max()
        .unwrap_or(0)
}

/// My statistics, for a period.
pub async fn page(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Query(query): Query<PeriodQuery>,
) -> Result {
    let now = state.clock.now();
    let period = query.period(&user, now);
    let today = now.to_zoned_datetime(user.zone()).date();
    let shortcuts = SHORTCUTS.map(|(key, months)| {
        let first = months_before(today, months);
        let shown = matches!(&period, Some((from, to, _)) if (*from, *to) == (first, today));
        (key, first.to_string(), shown)
    });
    let Some((from, to, bounds)) = period else {
        let PeriodQuery { from, to } = query;
        let page = StatsPage {
            ctx,
            shortcuts,
            from,
            to,
            stats: None,
        };
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, render(page)).into_response());
    };
    Ok(render(StatsPage {
        ctx,
        shortcuts,
        from: from.to_string(),
        to: to.to_string(),
        stats: Some(mine(&state.db, &user.id, &bounds, now).await?),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        auth::{Layout, Role, Theme},
        i18n::Lang,
        palette::Palette,
    };

    fn at(day: i64) -> Timestamp {
        Timestamp::from_second(day * 86400).unwrap()
    }

    #[test]
    fn an_item_has_one_outcome() {
        use Reason::{Expired, NotInteresting, Read};
        let period = at(10)..at(20);
        for (left, expected) in [
            (vec![], None),
            (vec![None], None),
            (vec![Some((Read, at(9)))], None),
            (vec![Some((Read, at(10)))], Some(Read)),
            (vec![Some((Read, at(20)))], None),
            (
                vec![None, Some((NotInteresting, at(11))), Some((Read, at(12)))],
                Some(Read),
            ),
            (
                vec![Some((Expired, at(9))), None, Some((NotInteresting, at(11)))],
                Some(NotInteresting),
            ),
            // Read before: it stays so.
            (
                vec![Some((Read, at(9))), Some((NotInteresting, at(11)))],
                None,
            ),
            // Read again.
            (vec![Some((Read, at(9))), Some((Read, at(11)))], Some(Read)),
            // Expired with the last one.
            (vec![Some((Expired, at(11))), None], None),
            (
                vec![Some((Expired, at(9))), Some((Expired, at(11)))],
                Some(Expired),
            ),
            (vec![Some((Expired, at(11))), Some((Expired, at(21)))], None),
        ] {
            assert_eq!(outcome(&left, &period), expected, "{left:?}");
        }
    }

    #[test]
    fn a_period_is_whole_days_in_my_timezone() {
        let user = User {
            id: String::new(),
            email: String::new(),
            display_name: String::new(),
            role: Role::User,
            language: Lang::En,
            layout: Layout::Cards,
            theme: Theme::System,
            palette: Palette::default(),
            timezone: "Europe/Paris".into(),
            session_id: None,
        };
        // Already the 29th in Paris.
        let now = "2027-03-28T22:30:00Z".parse().unwrap();
        let bounds = |from: &str, to: &str| {
            let (from, to) = (from.into(), to.into());
            let (_, _, period) = PeriodQuery { from, to }.period(&user, now)?;
            Some((period.start.to_string(), period.end.to_string()))
        };
        let times = |start: &str, end: &str| Some((start.to_owned(), end.to_owned()));
        let month = times("2027-02-27T23:00:00Z", "2027-03-29T22:00:00Z");
        assert_eq!(bounds("", ""), month);
        assert_eq!(bounds("2027-02-28", " "), month);
        // The day the clocks change lasts 23 hours.
        let short = times("2027-03-27T23:00:00Z", "2027-03-28T22:00:00Z");
        assert_eq!(bounds("2027-03-28", "2027-03-28"), short);
        let to = times("2027-01-31T23:00:00Z", "2027-02-28T23:00:00Z");
        assert_eq!(bounds("", "2027-02-28"), to);
        for (from, to) in [
            ("2027-03-02", "2027-03-01"),
            ("2027-04-01", ""),
            ("soon", ""),
            ("2027-02-30", ""),
            ("", "9999-12-31"),
            ("-9999-01-01", "2027-01-01"),
            ("2027-03-01T00:00:00Z", ""),
        ] {
            assert_eq!(bounds(from, to), None, "{from} {to}");
        }
    }
}
