//! Colour palettes. To add one: a variant, its place in [`Palette::ALL`] and its row in
//! [`Palette::row`] here, then its block of colours in `assets/app.css`. The tests below check
//! that both sides agree and that the colours are readable. No migration, no translation.

use serde::{Deserialize, Serialize};

/// The colours of the pages, each with a light and a dark side; the theme picks the side.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum Palette {
    #[default]
    Delire,
    Catppuccin,
    Everforest,
    Gruvbox,
    RosePine,
    Solarized,
}

impl Palette {
    /// In the order Settings shows them.
    pub const ALL: [Palette; 6] = [
        Palette::Delire,
        Palette::Catppuccin,
        Palette::Everforest,
        Palette::Gruvbox,
        Palette::RosePine,
        Palette::Solarized,
    ];

    /// Code (the variant in lowercase), name, then `--page` in light and in dark, which colour the
    /// browser's own bar.
    fn row(self) -> [&'static str; 4] {
        match self {
            Palette::Delire => ["delire", "délire", "#f1ede5", "#121110"],
            Palette::Catppuccin => ["catppuccin", "Catppuccin", "#e6e9ef", "#11111b"],
            Palette::Everforest => ["everforest", "Everforest", "#efebd4", "#232a2e"],
            Palette::Gruvbox => ["gruvbox", "Gruvbox", "#f2e5bc", "#1d2021"],
            Palette::RosePine => ["rosepine", "Rosé Pine", "#faf4ed", "#191724"],
            Palette::Solarized => ["solarized", "Solarized", "#eee8d5", "#002b36"],
        }
    }

    pub fn code(self) -> &'static str {
        self.row()[0]
    }

    pub fn name(self) -> &'static str {
        self.row()[1]
    }

    pub fn page_light(self) -> &'static str {
        self.row()[2]
    }

    pub fn page_dark(self) -> &'static str {
        self.row()[3]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CSS: &str = include_str!("../assets/app.css");
    const IMPORTANCES: [&str; 4] = ["--imp-must", "--imp-high", "--imp-normal", "--imp-low"];

    type Rgb = [f64; 3];

    /// A token's light or dark colour in the palette's block.
    fn colour(palette: Palette, token: &str, dark: bool) -> Rgb {
        let code = palette.code();
        let block = CSS
            .split_once(&format!("[data-palette=\"{code}\"] {{"))
            .and_then(|(_, rest)| rest.split_once('}'))
            .unwrap_or_else(|| panic!("no block for {code} in app.css"))
            .0;
        let hex = block
            .split_once(&format!("{token}: light-dark("))
            .and_then(|(_, rest)| rest.split_once(')'))
            .and_then(|(pair, _)| pair.split(", ").nth(usize::from(dark)))
            .unwrap_or_else(|| panic!("{code} has no {token}: light-dark(#…, #…)"));
        rgb(hex)
    }

    fn rgb(hex: &str) -> Rgb {
        assert!(hex.len() == 7 && hex.starts_with('#'), "not #rrggbb: {hex}");
        [1, 3, 5].map(|i| f64::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap()) / 255.0)
    }

    /// `color-mix(in srgb, a share, b)`.
    fn mix(a: Rgb, share: f64, b: Rgb) -> Rgb {
        std::array::from_fn(|i| a[i] * share + b[i] * (1.0 - share))
    }

    /// WCAG contrast ratio.
    fn contrast(a: Rgb, b: Rgb) -> f64 {
        let luminance = |c: Rgb| {
            let [r, g, b] = c.map(|x| {
                if x <= 0.04045 {
                    x / 12.92
                } else {
                    ((x + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_palette_is_declared_on_both_sides() {
        for palette in Palette::ALL {
            let code = serde_json::to_value(palette).unwrap();
            assert_eq!(code, palette.code());
            for (dark, page) in [(false, palette.page_light()), (true, palette.page_dark())] {
                assert_eq!(colour(palette, "--page", dark), rgb(page), "{code} --page");
            }
        }
        let blocks = CSS.matches("[data-palette=\"").count();
        assert_eq!(blocks, Palette::ALL.len(), "blocks in app.css and ALL");
    }

    #[test]
    fn every_palette_is_readable() {
        for palette in Palette::ALL {
            for dark in [false, true] {
                let get = |token| colour(palette, token, dark);
                let check = |what: &str, a, b, least| {
                    let ratio = contrast(a, b);
                    let side = if dark { "dark" } else { "light" };
                    assert!(
                        ratio >= least,
                        "{} {side}: {what} is {ratio:.2}:1, needs {least}:1",
                        palette.code()
                    );
                };
                let (surface, accent) = (get("--surface"), get("--accent"));
                for back in ["--page", "--surface", "--field"] {
                    for text in ["--fg", "--muted", "--accent"].iter().chain(&IMPORTANCES) {
                        check(&format!("{text} on {back}"), get(text), get(back), 4.5);
                    }
                    check(&format!("--star on {back}"), get("--star"), get(back), 3.0);
                }
                let notice = mix(accent, 0.12, surface);
                check("--fg on a notice", get("--fg"), notice, 4.5);
                if dark {
                    let segment = mix(accent, 0.2, surface);
                    check("--accent on a chosen segment", accent, segment, 4.5);
                }
                for fill in ["--accent"].iter().chain(&IMPORTANCES) {
                    let tint = mix(get(fill), 0.12, surface);
                    check(&format!("{fill} on its tint"), get(fill), tint, 4.5);
                    let on_fill = get("--on-fill");
                    check(&format!("--on-fill on {fill}"), on_fill, get(fill), 4.5);
                }
            }
        }
    }
}
