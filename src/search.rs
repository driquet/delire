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
    /// Unknown filters, or filters with an unknown value, as typed.
    pub unknown: Vec<String>,
}

/// A token of the query, quotes dropped.
struct Token {
    text: String,
    /// A quote came before its first colon (`"is:fav"`, `"a b"`), so it is not a filter.
    phrase: bool,
}

/// Splits on whitespace outside double quotes. An unterminated quote runs to the end.
fn tokens(q: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut token = String::new();
    let (mut inside, mut phrase) = (false, false);
    for c in q.chars() {
        match c {
            '"' => {
                phrase |= !token.contains(':');
                inside = !inside;
            }
            c if c.is_whitespace() && !inside => {
                if !token.is_empty() {
                    let text = std::mem::take(&mut token);
                    out.push(Token { text, phrase });
                }
                phrase = false;
            }
            c => token.push(c),
        }
    }
    if !token.is_empty() {
        out.push(Token {
            text: token,
            phrase,
        });
    }
    out
}

/// `<7d` or `>2w`: `<` or `>`, a whole number, then h (hours), d (days) or w (weeks).
fn age(value: &str) -> Option<Word> {
    let (word, value): (fn(SignedDuration) -> Word, _) = match value.strip_prefix('<') {
        Some(rest) => (Word::Newer, rest),
        None => (Word::Older, value.strip_prefix('>')?),
    };
    let (n, hours) = [('h', 1), ('d', 24), ('w', 7 * 24)]
        .into_iter()
        .find_map(|(unit, hours)| Some((value.strip_suffix(unit)?, hours)))?;
    // `parse` alone would take `+7`.
    if !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // A u32 of weeks is far within a SignedDuration.
    let n: u32 = n.parse().ok()?;
    Some(word(SignedDuration::from_hours(i64::from(n) * hours)))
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
        "age" => age(&value)?,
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
             is:tagged has:note type:Paper title:Rust url:https://x.org age:<36h age:>2w",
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
                Word::Type(ItemType::Paper),
                Word::Title("rust".into()),
                Word::Url("https://x.org".into()),
                Word::Newer(SignedDuration::from_hours(36)),
                Word::Older(SignedDuration::from_hours(14 * 24)),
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
}
