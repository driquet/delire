//! The welcome guide: one idea per screen, opened by the first login and from the account menu.

use askama::Template;
use axum::{
    extract::{OriginalUri, Path, State},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
};

use crate::{
    app::AppState,
    auth,
    items::{Importance, ttl_days},
    web::{Ctx, render},
};

pub const PATH: &str = "/guide";

/// The screens in order, by their address. Each has its picture in `guide.html`, and the
/// translations `guide-<name>-title` and `guide-<name>-text`.
const SCREENS: [&str; 6] = ["expiry", "add", "feedback", "lists", "sharing", "feeds"];

#[derive(Template)]
#[template(path = "guide.html")]
struct GuidePage {
    ctx: Ctx,
    screen: &'static str,
    /// Its place in [`SCREENS`], from 0.
    at: usize,
    back: Option<&'static str>,
    next: Option<&'static str>,
    lives: Vec<Life>,
}

impl GuidePage {
    /// This screen's `title` or `text`.
    fn text(&self, part: &str) -> String {
        self.ctx.t(&format!("guide-{}-{part}", self.screen))
    }

    /// "Screen 2 of 6", for screen readers: the dots say it to the others.
    fn place(&self) -> String {
        let (n, total) = ((self.at + 1).to_string(), SCREENS.len().to_string());
        let args = [("n", n.as_str()), ("total", total.as_str())];
        self.ctx.lang.t_args("guide-place", &args)
    }
}

/// How long an unread item of one importance stays, with this instance's times.
struct Life {
    importance: Importance,
    /// None when it never expires.
    days: Option<i64>,
    /// The length of its bar, out of 100.
    width: i64,
}

fn lives(ctx: &Ctx) -> Vec<Life> {
    let days = Importance::ALL.map(|i| (i, ttl_days(i, (None, None, None), &ctx.instance)));
    let longest = days.iter().filter_map(|(_, d)| *d).max().unwrap_or(1);
    days.into_iter()
        .map(|(importance, days)| Life {
            importance,
            days,
            // What never expires fills the row; a short time still shows.
            width: days.map_or(100, |d| (d * 80 / longest).max(6)),
        })
        .collect()
}

pub async fn first() -> Redirect {
    Redirect::to(&format!("{PATH}/{}", SCREENS[0]))
}

pub async fn screen(
    State(state): State<AppState>,
    ctx: Ctx,
    OriginalUri(uri): OriginalUri,
    Path(name): Path<String>,
) -> Response {
    let Some(at) = SCREENS.iter().position(|s| *s == name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if ctx.user.is_none() {
        return auth::login_first(&state, uri.path());
    }
    render(GuidePage {
        screen: SCREENS[at],
        at,
        back: at.checked_sub(1).map(|i| SCREENS[i]),
        next: SCREENS.get(at + 1).copied(),
        lives: lives(&ctx),
        ctx,
    })
}

#[cfg(test)]
mod tests {
    use super::SCREENS;

    #[test]
    fn every_screen_has_a_picture() {
        let template = include_str!("../templates/guide.html");
        for name in SCREENS {
            assert!(
                template.contains(&format!(r#"screen == "{name}""#)),
                "{name}"
            );
        }
    }
}
