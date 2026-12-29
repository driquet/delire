//! The search box's syntax (spec §6, ADR 0006): words AND-ed, `-` excludes, quotes keep a
//! phrase, `name:value` filters.

use jiff::SignedDuration;

use crate::items::{Importance, ItemType, Reason};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Is {
    Unread,
    Archived,
    Fav,
    New,
    Tagged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Word {
    Is(Is),
    Reason(Reason),
    Importance(Importance),
    Type(ItemType),
    Tag(String),
    /// I wrote a note on it.
    HasNote,
    /// It has a why, whoever wrote it.
    HasWhy,
    /// Title contains.
    Title(String),
    /// URL contains.
    Url(String),
    /// Source contains.
    Source(String),
    /// Added by someone whose display name contains this.
    By(String),
    /// Added less than this long ago.
    Newer(SignedDuration),
    /// Added more than this long ago.
    Older(SignedDuration),
    /// Unread, and expires for me in less than this long.
    Sooner(SignedDuration),
    /// Unread, and expires for me in more than this long.
    Later(SignedDuration),
    /// Takes less than this many minutes.
    Shorter(i64),
    /// Takes more than this many minutes.
    Longer(i64),
    /// Title, URL, source or tags contain.
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    /// Preceded by `-`: excludes what it matches.
    pub not: bool,
    pub word: Word,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Search {
    pub terms: Vec<Term>,
    /// `fits:20`: of the items the terms keep, those to read in this many minutes. Not a term: it
    /// depends on the items together. The smallest if given twice.
    pub fits: Option<i64>,
    /// Unknown filters, or filters with an unknown value, as typed.
    pub unknown: Vec<String>,
}

/// A token of the query, quotes dropped.
struct Token {
    text: String,
    /// A quote came before its first colon (`"is:fav"`, `"a b"`), so it is not a filter.
    phrase: bool,
}

/// Splits on whitespace outside double quotes, which stay. An unterminated quote runs to the end.
fn words(q: &str) -> impl Iterator<Item = &str> {
    let mut inside = false;
    q.split(move |c: char| {
        inside ^= c == '"';
        c.is_whitespace() && !inside
    })
    .filter(|word| !word.is_empty())
}

fn tokens(q: &str) -> impl Iterator<Item = Token> {
    words(q)
        .map(|word| Token {
            text: word.replace('"', ""),
            phrase: word.split(':').next().is_some_and(|s| s.contains('"')),
        })
        .filter(|token| !token.text.is_empty())
}

/// A whole number: digits only, as `parse` alone would take `+7`.
fn whole(n: &str) -> Option<u32> {
    let digits = n.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| n.parse().ok())?
}

/// `<20` or `>20`, in minutes.
fn length(value: &str) -> Option<Word> {
    let (word, n): (fn(i64) -> Word, _) = match value.strip_prefix('<') {
        Some(rest) => (Word::Shorter, rest),
        None => (Word::Longer, value.strip_prefix('>')?),
    };
    Some(word(whole(n)?.into()))
}

/// `<7d` or `>2w`, as `less` or `more` than that long: `<` or `>`, a whole number, then h (hours),
/// d (days) or w (weeks).
fn span(
    value: &str,
    less: fn(SignedDuration) -> Word,
    more: fn(SignedDuration) -> Word,
) -> Option<Word> {
    let (word, value) = match value.strip_prefix('<') {
        Some(rest) => (less, rest),
        None => (more, value.strip_prefix('>')?),
    };
    let (n, hours) = [('h', 1), ('d', 24), ('w', 7 * 24)]
        .into_iter()
        .find_map(|(unit, hours)| Some((value.strip_suffix(unit)?, hours)))?;
    // A u32 of weeks is far within a SignedDuration.
    let n = i64::from(whole(n)?);
    Some(word(SignedDuration::from_hours(n * hours)))
}

/// The filter `name:value`, or None for an unknown name or value.
fn filter(name: &str, value: &str) -> Option<Word> {
    let value = value.to_owned();
    Some(match name {
        "is" => Word::Is(match value.as_str() {
            "unread" => Is::Unread,
            "archived" => Is::Archived,
            "fav" => Is::Fav,
            "new" => Is::New,
            "tagged" => Is::Tagged,
            _ => return None,
        }),
        "reason" => Word::Reason(match value.as_str() {
            "read" => Reason::Read,
            "not_interesting" => Reason::NotInteresting,
            "expired" => Reason::Expired,
            _ => return None,
        }),
        "importance" => Word::Importance(Importance::ALL.into_iter().find(|i| i.code() == value)?),
        "type" => Word::Type(ItemType::ALL.into_iter().find(|t| t.code() == value)?),
        "has" if value == "note" => Word::HasNote,
        "has" if value == "why" => Word::HasWhy,
        "age" => span(&value, Word::Newer, Word::Older)?,
        "expires" => span(&value, Word::Sooner, Word::Later)?,
        "length" => length(&value)?,
        _ if value.is_empty() => return None,
        "tag" => Word::Tag(value),
        "title" => Word::Title(value),
        "url" => Word::Url(value),
        "source" => Word::Source(value),
        "by" => Word::By(value),
        _ => return None,
    })
}

pub fn parse(q: &str) -> Search {
    let mut search = Search::default();
    for token in tokens(&q.to_lowercase()) {
        let raw = token.text;
        let (not, rest) = match raw.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, raw.as_str()),
        };
        let word = match rest.split_once(':') {
            Some((name, value))
                if !token.phrase
                    && !name.is_empty()
                    && name.bytes().all(|b| b.is_ascii_lowercase()) =>
            {
                // Excluding a pick has no clear meaning, so `-fits:20` is unknown.
                if name == "fits"
                    && !not
                    && let Some(n) = whole(value).filter(|n| *n > 0)
                {
                    let n = i64::from(n);
                    search.fits = Some(search.fits.map_or(n, |f| f.min(n)));
                    continue;
                }
                match filter(name, value) {
                    Some(word) => word,
                    None => {
                        search.unknown.push(raw.clone());
                        continue;
                    }
                }
            }
            _ if rest.is_empty() => continue,
            _ => Word::Text(rest.to_owned()),
        };
        search.terms.push(Term { not, word });
    }
    search
}

/// `q` without its `fits:` filters, the rest as typed.
pub fn without_fits(q: &str) -> String {
    words(q)
        .filter(|word| !word.to_lowercase().starts_with("fits:"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(not: bool, word: Word) -> Term {
        Term { not, word }
    }

    fn text(s: &str) -> Word {
        Word::Text(s.into())
    }

    #[test]
    fn filters() {
        let s = parse(
            "is:unread is:archived is:fav is:new reason:read reason:not_interesting \
             reason:expired importance:must tag:NLP source:arXiv by:Alice \
             is:tagged has:note has:why type:Paper title:Rust url:https://x.org age:<36h age:>2w \
             length:<20 length:>5 expires:<7d expires:>12h",
        );
        assert_eq!(
            s.terms.into_iter().map(|t| t.word).collect::<Vec<_>>(),
            [
                Word::Is(Is::Unread),
                Word::Is(Is::Archived),
                Word::Is(Is::Fav),
                Word::Is(Is::New),
                Word::Reason(Reason::Read),
                Word::Reason(Reason::NotInteresting),
                Word::Reason(Reason::Expired),
                Word::Importance(Importance::Must),
                Word::Tag("nlp".into()),
                Word::Source("arxiv".into()),
                Word::By("alice".into()),
                Word::Is(Is::Tagged),
                Word::HasNote,
                Word::HasWhy,
                Word::Type(ItemType::Paper),
                Word::Title("rust".into()),
                Word::Url("https://x.org".into()),
                Word::Newer(SignedDuration::from_hours(36)),
                Word::Older(SignedDuration::from_hours(14 * 24)),
                Word::Shorter(20),
                Word::Longer(5),
                Word::Sooner(SignedDuration::from_hours(7 * 24)),
                Word::Later(SignedDuration::from_hours(12)),
            ]
        );
        assert!(s.unknown.is_empty());
    }

    #[test]
    fn words_negation_and_phrases() {
        assert_eq!(
            parse("Rust  -async -tag:nlp \"large models\" -\"old news\"").terms,
            [
                t(false, text("rust")),
                t(true, text("async")),
                t(true, Word::Tag("nlp".into())),
                t(false, text("large models")),
                t(true, text("old news")),
            ]
        );
        // A quoted value, a quoted whole filter (a phrase), an unterminated quote.
        assert_eq!(
            parse("source:\"blog example\" \"is:fav\" \"to the end").terms,
            [
                t(false, Word::Source("blog example".into())),
                t(false, text("is:fav")),
                t(false, text("to the end")),
            ]
        );
        // A lone `-` and empty quotes are skipped; a colon not after letters is text.
        assert_eq!(parse("- \"\" 10:30").terms, [t(false, text("10:30"))]);
        assert_eq!(parse("   ").terms, []);
    }

    #[test]
    fn unknown_filters() {
        let s = parse("tg:nlp is:blah importance:urgent reason:bored tag: -by: ok");
        assert_eq!(
            s.unknown,
            [
                "tg:nlp",
                "is:blah",
                "importance:urgent",
                "reason:bored",
                "tag:",
                "-by:"
            ]
        );
        assert_eq!(s.terms, [t(false, text("ok"))]);
        for bad in [
            "has:tag",
            "type:book",
            "title:",
            "url:",
            "age:",
            "age:7d",
            "age:<",
            "age:<d",
            "age:<7",
            "age:<7m",
            "age:<-7d",
            "age:<+7d",
            "age:<1.5d",
            "age:<7é",
            "age:<99999999999w",
            "expires:7d",
            "expires:<7",
            "length:20",
            "length:<",
            "length:<20m",
            "length:>-1",
            "fits:",
            "fits:0",
            "fits:+5",
            "fits:20m",
            "fits:99999999999",
            "-fits:20",
        ] {
            assert_eq!(parse(bad).unknown, [bad]);
        }
        // The longest age there is does not overflow.
        assert_eq!(parse("age:>4294967295w").unknown, [""; 0]);
        // An unquoted URL reads as a filter; quoted, it is a phrase.
        assert_eq!(parse("https://x.org").unknown, ["https://x.org"]);
        assert_eq!(
            parse("\"https://x.org\"").terms,
            [t(false, text("https://x.org"))]
        );
    }

    #[test]
    fn fits() {
        let s = parse("fits:20 is:unread FITS:10");
        assert_eq!(s.fits, Some(10));
        assert_eq!(s.terms, [t(false, Word::Is(Is::Unread))]);
        assert_eq!(parse("\"fits:20\"").fits, None);

        assert_eq!(
            without_fits("Fits:20  is:unread \"a fits:5  b\" fits:x -\"to the end"),
            "is:unread \"a fits:5  b\" -\"to the end"
        );
        assert_eq!(without_fits("fits:20"), "");
    }
}
