use axum::{extract::FromRequestParts, http::request::Parts};
use fluent_templates::{LanguageIdentifier, Loader, langid};

fluent_templates::static_loader! {
    static LOCALES = {
        locales: "./locales",
        fallback_language: "en",
        // No bidi isolation marks around arguments: both languages are left-to-right.
        customise: |bundle| bundle.set_use_isolating(false),
    };
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    sqlx::Type,
    utoipa::ToSchema,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum Lang {
    En,
    Fr,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Fr => "fr",
        }
    }

    fn id(self) -> LanguageIdentifier {
        match self {
            Lang::En => langid!("en"),
            Lang::Fr => langid!("fr"),
        }
    }

    pub fn t(self, key: &str) -> String {
        LOCALES.lookup(&self.id(), key)
    }

    /// A message taking one number, `$n`, such as a plural.
    pub fn t_n(self, key: &str, n: i64) -> String {
        let args = std::collections::HashMap::from([("n".into(), n.into())]);
        LOCALES.lookup_with_args(&self.id(), key, &args)
    }

    /// A message taking text arguments, such as `$actor` and `$list`.
    pub fn t_args(self, key: &str, args: &[(&str, &str)]) -> String {
        let args = args
            .iter()
            .map(|(k, v)| (k.to_string().into(), v.to_string().into()))
            .collect();
        LOCALES.lookup_with_args(&self.id(), key, &args)
    }

    /// Picks the supported language with the highest q-value in an `Accept-Language` header.
    pub fn negotiate(header: &str) -> Lang {
        header
            .split(',')
            .filter_map(|part| {
                let mut it = part.trim().split(';');
                let tag = it.next()?.trim().to_ascii_lowercase();
                let q = it
                    .find_map(|p| p.trim().strip_prefix("q="))
                    .map_or(Some(1.0), |q| q.parse::<f32>().ok())?;
                let lang = match tag.split('-').next()? {
                    "en" => Lang::En,
                    "fr" => Lang::Fr,
                    _ => return None,
                };
                (q > 0.0).then_some((lang, q))
            })
            // On equal q-values, the earlier entry wins.
            .fold(None, |best: Option<(Lang, f32)>, (lang, q)| match best {
                Some((_, bq)) if bq >= q => best,
                _ => Some((lang, q)),
            })
            .map_or(Lang::En, |(lang, _)| lang)
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Lang {
    type Rejection = std::convert::Infallible;

    /// The logged-in user's language, else the best match for `Accept-Language`.
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        if let Some(user) = parts.extensions.get::<crate::auth::User>() {
            return Ok(user.language);
        }
        Ok(parts
            .headers
            .get(axum::http::header::ACCEPT_LANGUAGE)
            .and_then(|v| v.to_str().ok())
            .map_or(Lang::En, Lang::negotiate))
    }
}

#[cfg(test)]
mod tests {
    use super::Lang;

    #[test]
    fn negotiate() {
        assert_eq!(Lang::negotiate("fr-FR,fr;q=0.9,en;q=0.8"), Lang::Fr);
        assert_eq!(Lang::negotiate("en;q=0.5, fr;q=0.8"), Lang::Fr);
        assert_eq!(Lang::negotiate("de-DE,fr;q=0.3"), Lang::Fr);
        assert_eq!(Lang::negotiate("de, es"), Lang::En);
        assert_eq!(Lang::negotiate("fr;q=0"), Lang::En);
        assert_eq!(Lang::negotiate("en, fr"), Lang::En);
        assert_eq!(Lang::negotiate(""), Lang::En);
        assert_eq!(Lang::negotiate("fr;q=abc"), Lang::En);
    }

    #[test]
    fn locales_define_the_same_keys() {
        let keys = |ftl: &str| -> std::collections::BTreeSet<String> {
            ftl.lines()
                .filter_map(|l| l.split_once(" =").map(|(k, _)| k.to_string()))
                .filter(|k| !k.starts_with(['#', ' ']))
                .collect()
        };
        let en = keys(include_str!("../locales/en/main.ftl"));
        assert!(!en.is_empty());
        assert_eq!(en, keys(include_str!("../locales/fr/main.ftl")));
    }
}
