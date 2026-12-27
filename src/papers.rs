//! What OpenAlex says of a paper: where it was published, whether it was retracted, and what makes
//! its BibTeX entry (spec §2.12).

use std::{collections::HashMap, time::Duration};

use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqlitePool, types::Json as SqlJson};
use utoipa::ToSchema;

use crate::{
    admin,
    app::AppState,
    db,
    fetch::Fault,
    items::{self, ARXIV, Item, ItemType},
    sources::one_line,
    web::Ctx,
};

/// Between two lookups that nobody waits for: OpenAlex takes 10 a second without a key.
const PAUSE: Duration = Duration::from_millis(150);
/// Before going on after too many requests to OpenAlex, or an error of the database.
pub const RETRY: Duration = Duration::from_secs(60);
/// A BibTeX entry names this many authors, then says "and others": some papers have thousands.
const AUTHORS: usize = 100;

/// How the lookup of a paper went.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum PaperState {
    /// Its address has no arXiv id or DOI, so it cannot be looked up.
    NoId,
    /// Never looked up.
    #[default]
    Never,
    /// About to be looked up.
    Waiting,
    Found,
    /// OpenAlex does not know its DOI.
    NotFound,
    /// OpenAlex could not be asked, or gave no usable answer.
    Failed,
}

/// What OpenAlex says of an item of type paper.
#[derive(Debug, Default, PartialEq, Serialize, ToSchema, sqlx::FromRow)]
pub struct Paper {
    pub state: PaperState,
    /// The DOI it is looked up by, from its address; that of an arXiv id is `10.48550/arXiv.<id>`.
    // Not stored.
    #[sqlx(default)]
    pub doi: Option<String>,
    /// Where it was published: a journal, a conference, or an archive such as arXiv.
    pub venue: Option<String>,
    /// Whether the venue is an archive such as arXiv. The paper may then have been published
    /// elsewhere, unknown to OpenAlex. Null without a venue.
    pub archive: Option<bool>,
    /// The first 100, in order.
    #[sqlx(json(nullable))]
    pub authors: Option<Vec<String>>,
    /// Of its publication.
    pub year: Option<u16>,
    /// Null unless found.
    pub retracted: Option<bool>,
    /// Its BibTeX entry.
    pub bibtex: Option<String>,
    /// When OpenAlex last answered or, if it never did, last failed to.
    pub looked_up_at: Option<String>,
}

impl Paper {
    /// "Ada Lovelace, Alan Turing, Grace Hopper et al. · 1950"; None if nothing is known.
    pub fn by(&self) -> Option<String> {
        let authors = self.authors.as_deref().unwrap_or_default();
        let mut names = authors[..authors.len().min(3)].join(", ");
        if authors.len() > 3 {
            names += " et al.";
        }
        let year = self.year.map(|y| y.to_string());
        let said: Vec<String> = [Some(names).filter(|n| !n.is_empty()), year]
            .into_iter()
            .flatten()
            .collect();
        (!said.is_empty()).then(|| said.join(" · "))
    }

    /// Where it was published or, without details, how its lookup went.
    pub fn said(&self, ctx: &Ctx) -> String {
        let lang = ctx.lang;
        let doi = self.doi.as_deref().unwrap_or_default();
        match (self.state, &self.venue) {
            (PaperState::Found, Some(venue)) => {
                let key = match self.archive {
                    Some(true) => "paper-archive",
                    _ => "paper-venue",
                };
                lang.t_args(key, &[("venue", venue)])
            }
            (PaperState::Found, None) => lang.t("paper-no-venue"),
            (PaperState::NoId, _) => lang.t("paper-no-id"),
            (PaperState::Never, _) => lang.t("paper-never"),
            (PaperState::Waiting, _) => lang.t("paper-waiting"),
            (PaperState::NotFound, _) => lang.t_args("paper-not-found", &[("doi", doi)]),
            (PaperState::Failed, _) => lang.t("paper-failed"),
        }
    }
}

/// The paper that `item` is; None for any other type.
pub async fn of(db: &SqlitePool, item: &Item) -> sqlx::Result<Option<Paper>> {
    if item.kind != ItemType::Paper {
        return Ok(None);
    }
    let doi = doi(&item.canonical_url);
    let stored: Option<Paper> = sqlx::query_as(
        "SELECT state, venue, archive, authors, year, retracted, bibtex, looked_up_at FROM papers \
         WHERE item_id = ?",
    )
    .bind(&item.id)
    .fetch_optional(db)
    .await?;
    let paper = stored.unwrap_or_else(|| Paper {
        state: match doi {
            Some(_) => PaperState::Never,
            None => PaperState::NoId,
        },
        ..Paper::default()
    });
    Ok(Some(Paper { doi, ..paper }))
}

/// The DOI in a canonical URL, percent-encoded as it is there: arXiv's for an arXiv paper, else
/// the one that doi.org and many publishers have in their addresses.
fn doi(canonical_url: &str) -> Option<String> {
    if let Some(id) = canonical_url.strip_prefix(ARXIV) {
        return Some(format!("10.48550/arXiv.{id}"));
    }
    let url = canonical_url.replace("%2F", "/").replace("%2f", "/");
    url.match_indices("10.").find_map(|(at, _)| {
        let (registrant, name) = url[at + 3..].split_once('/')?;
        let is_doi = url[..at].ends_with(['/', '='])
            && registrant.len() >= 4
            && registrant.bytes().take(4).all(|b| b.is_ascii_digit())
            && registrant.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        if !is_doi {
            return None;
        }
        let mut name = name.split(['?', '&', '#']).next()?.trim_end_matches('/');
        // What publishers add for a format of the paper, and bioRxiv for a version.
        for format in [".pdf", ".full", "/full", "/pdf", "/abstract", "/meta"] {
            name = name.strip_suffix(format).unwrap_or(name);
        }
        if registrant == "1101" {
            name = items::without_version(name);
        }
        (!name.is_empty()).then(|| format!("10.{registrant}/{name}"))
    })
}

// ---------- OpenAlex's answer ----------

/// The fields of a work that délire asks for. An answer with other types, or that does not say
/// whether the paper was retracted, is not a usable one.
#[derive(Deserialize)]
struct Work {
    doi: Option<String>,
    title: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    publication_year: Option<u16>,
    is_retracted: bool,
    primary_location: Option<Location>,
    #[serde(default)]
    authorships: Vec<Authorship>,
    biblio: Option<Biblio>,
    /// The places of each word.
    #[serde(rename = "abstract_inverted_index")]
    words: Option<HashMap<String, Vec<u32>>>,
}

impl Work {
    fn source(&self) -> Option<&Venue> {
        self.primary_location.as_ref()?.source.as_ref()
    }

    /// `journal`, `conference`, `repository`…
    fn source_kind(&self) -> Option<&str> {
        self.source()?.kind.as_deref()
    }

    fn authors(&self) -> Vec<String> {
        self.authorships
            .iter()
            .take(AUTHORS)
            .filter_map(|a| plain(a.author.display_name.as_deref(), 200))
            .collect()
    }

    fn summary(&self) -> Option<String> {
        let words = self.words.iter().flatten();
        let mut words: Vec<(u32, &str)> = words
            .flat_map(|(word, places)| places.iter().map(move |at| (*at, word.as_str())))
            .collect();
        words.sort_unstable();
        // The most characters a summary can have, so more words than it needs.
        const MAX: usize = 5000;
        let words: Vec<&str> = words.iter().take(MAX).map(|(_, word)| *word).collect();
        let text = words.join(" ");
        // Few have markup, and "n<k" would pass for some.
        one_line(&text, text.contains("</"), MAX)
    }
}

#[derive(Deserialize)]
struct Location {
    source: Option<Venue>,
}

#[derive(Deserialize)]
struct Venue {
    display_name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
struct Authorship {
    author: Author,
}

#[derive(Deserialize)]
struct Author {
    display_name: Option<String>,
}

#[derive(Default, Deserialize)]
struct Biblio {
    volume: Option<String>,
    issue: Option<String>,
    first_page: Option<String>,
    last_page: Option<String>,
}

/// Reads an answer: the paper, found or not, and its abstract. The error is why there is no usable
/// answer.
fn read(
    answer: std::result::Result<Vec<u8>, Fault>,
    canonical_url: &str,
) -> std::result::Result<(Paper, Option<String>), String> {
    let body = match answer {
        Ok(body) => body,
        Err(Fault::Http(404)) => {
            let paper = Paper {
                state: PaperState::NotFound,
                ..Paper::default()
            };
            return Ok((paper, None));
        }
        Err(fault) => return Err(fault.code()),
    };
    let work: Work = serde_json::from_slice(&body).map_err(|_| "not_a_paper")?;
    let venue = venue(&work);
    let archive = venue
        .is_some()
        .then(|| work.source_kind() == Some("repository"));
    let paper = Paper {
        state: PaperState::Found,
        venue,
        archive,
        authors: Some(work.authors()),
        year: work.publication_year,
        retracted: Some(work.is_retracted),
        bibtex: Some(bibtex(&work, canonical_url.strip_prefix(ARXIV))),
        ..Paper::default()
    };
    Ok((paper, work.summary()))
}

fn venue(work: &Work) -> Option<String> {
    plain(work.source()?.display_name.as_deref(), 300)
}

/// `text` on one line, without the markup that some titles and names have.
fn plain(text: Option<&str>, max: usize) -> Option<String> {
    one_line(text?, true, max)
}

/// The BibTeX entry of `work`, without the fields OpenAlex does not know. `arxiv` is its arXiv id,
/// if its address has one.
fn bibtex(work: &Work, arxiv: Option<&str>) -> String {
    let title = plain(work.title.as_deref(), 1000);
    let year = work.publication_year.map(|y| y.to_string());
    let names = work.authors();
    let (entry, venue_field) = match (work.source_kind(), work.kind.as_deref()) {
        (Some("journal"), _) => ("article", "journal"),
        (Some("repository"), _) => ("misc", "howpublished"),
        (Some("conference"), _) | (_, Some("conference-paper")) => ("inproceedings", "booktitle"),
        (_, Some("book-chapter")) => ("incollection", "booktitle"),
        _ => ("misc", "howpublished"),
    };
    let mut authors: Vec<String> = names
        .iter()
        // Braces keep whole a name that BibTeX would take for several, or for "Last, First".
        .map(
            |n| match n.contains(',') || n.to_lowercase().contains(" and ") {
                true => format!("{{{}}}", escape(n)),
                false => escape(n),
            },
        )
        .collect();
    if work.authorships.len() > AUTHORS {
        authors.push("others".into());
    }
    let none = Biblio::default();
    let biblio = work.biblio.as_ref().unwrap_or(&none);
    let short = |text: &Option<String>| plain(text.as_deref(), 50).map(|t| escape(&t));
    let pages = match (short(&biblio.first_page), short(&biblio.last_page)) {
        (Some(first), Some(last)) if first != last => Some(format!("{first}--{last}")),
        (first, _) => first,
    };
    let doi = work.doi.as_deref();
    let doi = doi.map(|d| d.strip_prefix("https://doi.org/").unwrap_or(d));
    let fields = [
        (
            "author",
            (!authors.is_empty()).then(|| authors.join(" and ")),
        ),
        ("title", title.as_deref().map(cased)),
        (venue_field, venue(work).map(|v| escape(&v))),
        ("year", year.clone()),
        ("volume", short(&biblio.volume)),
        ("number", short(&biblio.issue)),
        ("pages", pages),
        ("doi", doi.and_then(identifier)),
        ("eprint", arxiv.and_then(identifier)),
        (
            "archivePrefix",
            arxiv.and_then(identifier).map(|_| "arXiv".into()),
        ),
    ];
    let mut out = format!(
        "@{entry}{{{}",
        key(&names, year.as_deref(), title.as_deref())
    );
    for (name, value) in fields {
        if let Some(value) = value {
            out += &format!(",\n  {name} = {{{value}}}");
        }
    }
    out + "\n}"
}

/// A citation key such as `vaswani2017attention`: the first author's last name, the year and the
/// first long word of the title, in plain letters.
fn key(names: &[String], year: Option<&str>, title: Option<&str>) -> String {
    let letters = |word: &str| -> String {
        items::unaccented(&word.to_lowercase())
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect()
    };
    let name = names.first().and_then(|n| n.split(' ').next_back());
    let mut words = title.unwrap_or_default().split(' ').map(letters);
    let word = words.find(|w| w.len() >= 4).unwrap_or_default();
    let key = name.map(letters).unwrap_or_default() + year.unwrap_or_default() + &word;
    match key.is_empty() {
        true => "paper".into(),
        false => key,
    }
}

/// `text` with the characters that mean something to BibTeX or LaTeX written out. No brace is
/// left alone: BibTeX counts even those after a backslash.
fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '\\' => out += "\\textbackslash{}",
            '{' => out += "\\textbraceleft{}",
            '}' => out += "\\textbraceright{}",
            '~' => out += "\\textasciitilde{}",
            '^' => out += "\\textasciicircum{}",
            '&' | '%' | '$' | '#' | '_' => out.extend(['\\', c]),
            c => out.push(c),
        }
    }
    out
}

/// An escaped title, whose words such as BERT or DeepSeek are in braces: many styles put the rest
/// in lowercase.
fn cased(title: &str) -> String {
    let words = title
        .split(' ')
        .map(|w| match w.chars().skip(1).any(char::is_uppercase) {
            true => format!("{{{}}}", escape(w)),
            false => escape(w),
        });
    words.collect::<Vec<_>>().join(" ")
}

/// A DOI or arXiv id, which styles want as it is; None if it could break the entry.
fn identifier(id: &str) -> Option<String> {
    let safe = |c: char| c.is_ascii_graphic() && !matches!(c, '{' | '}' | '\\' | '%');
    (!id.is_empty() && id.len() <= 300 && id.chars().all(safe)).then(|| id.to_owned())
}

// ---------- Lookups ----------

/// Has the item looked up soon if it is a paper with an id. `page_summary` is the summary it got
/// from its page, if it did: the abstract takes its place. Wake [`keep_looking_up`] once this is
/// committed.
pub(crate) async fn queue(
    conn: &mut SqliteConnection,
    item_id: &str,
    kind: ItemType,
    canonical_url: &str,
    page_summary: Option<&str>,
) -> sqlx::Result<()> {
    if kind == ItemType::Paper && doi(canonical_url).is_some() {
        sqlx::query(
            "INSERT INTO papers (item_id, state, page_summary) VALUES (?, 'waiting', ?) \
             ON CONFLICT DO NOTHING",
        )
        .bind(item_id)
        .bind(page_summary)
        .execute(conn)
        .await?;
    }
    Ok(())
}

/// Forgets what was found: the item is no longer a paper.
pub(crate) async fn forget(conn: &mut SqliteConnection, item_id: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM papers WHERE item_id = ?")
        .bind(item_id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Looks up the papers that wait, for as long as the server runs, whenever some are added. After
/// [`RETRY`], given as `retry`, it goes on by itself when OpenAlex is busy or the database fails.
pub async fn keep_looking_up(state: AppState, retry: Duration) {
    loop {
        match look_up_waiting(&state).await {
            Ok(true) => {
                state.paper_added.notified().await;
                continue;
            }
            Ok(false) => {}
            Err(err) => tracing::error!(%err, "paper lookups failed"),
        }
        tokio::time::sleep(retry).await;
    }
}

/// Looks up the papers that wait, one at a time. A failed lookup is not tried again by itself.
/// False if OpenAlex had too many requests: the rest still waits.
pub async fn look_up_waiting(state: &AppState) -> anyhow::Result<bool> {
    while let Some((id, canonical_url)) = sqlx::query_as::<_, (String, String)>(
        "SELECT i.id, i.canonical_url FROM papers p JOIN items i ON i.id = p.item_id \
         WHERE p.state = 'waiting' ORDER BY p.rowid LIMIT 1",
    )
    .fetch_optional(&state.db)
    .await?
    {
        if look_up(state, &id, &canonical_url, true).await? == PaperState::Waiting {
            return Ok(false);
        }
        tokio::time::sleep(PAUSE).await;
    }
    Ok(true)
}

/// Asks OpenAlex about item `id` and stores the answer, if its row is still there. A failure
/// leaves what was found before. If it `can_wait`, too many requests are not a failure: nothing
/// changes. Says how it went.
async fn look_up(
    state: &AppState,
    id: &str,
    canonical_url: &str,
    can_wait: bool,
) -> anyhow::Result<PaperState> {
    let Some(doi) = doi(canonical_url) else {
        // Queued by a version that saw one.
        forget(&mut *state.db.acquire().await?, id).await?;
        return Ok(PaperState::NoId);
    };
    let key = admin::openalex_key(&state.db).await?;
    let answer = state.fetcher.openalex(&doi, key.as_deref()).await;
    if can_wait && matches!(answer, Err(Fault::Http(429))) {
        tracing::warn!("too many requests to OpenAlex, papers wait");
        return Ok(PaperState::Waiting);
    }
    let now = state.clock.now().to_string();
    let (paper, summary) = match read(answer, canonical_url) {
        Ok(answer) => answer,
        Err(reason) => {
            tracing::warn!(item = id, reason, "paper lookup failed");
            sqlx::query(
                "UPDATE papers SET state = 'failed', looked_up_at = ? \
                 WHERE item_id = ? AND state <> 'found'",
            )
            .bind(now)
            .bind(id)
            .execute(&state.db)
            .await?;
            return Ok(PaperState::Failed);
        }
    };
    let mut tx = db::write(&state.db).await?;
    if summary.is_some() {
        // Never over one that somebody wrote.
        sqlx::query(
            "UPDATE items SET summary = ?1, updated_at = ?2 FROM papers p \
             WHERE items.id = ?3 AND p.item_id = items.id AND summary IS NOT ?1 \
             AND (summary IS NULL OR summary = p.page_summary)",
        )
        .bind(summary)
        .bind(&now)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE papers SET state = ?, venue = ?, archive = ?, authors = ?, year = ?, \
         retracted = ?, bibtex = ?, looked_up_at = ? WHERE item_id = ?",
    )
    .bind(paper.state)
    .bind(paper.venue)
    .bind(paper.archive)
    .bind(paper.authors.map(SqlJson))
    .bind(paper.year)
    .bind(paper.retracted)
    .bind(paper.bibtex)
    .bind(now)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(item = id, state = ?paper.state, "paper looked up");
    Ok(paper.state)
}

/// Looks up the paper that `item` is at once. False if that failed.
pub(crate) async fn refresh(state: &AppState, item: &Item) -> anyhow::Result<bool> {
    let url = &item.canonical_url;
    queue(
        &mut *state.db.acquire().await?,
        &item.id,
        item.kind,
        url,
        None,
    )
    .await?;
    Ok(look_up(state, &item.id, url, false).await? != PaperState::Failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn a_doi_comes_from_the_address_alone() {
        for (url, expected) in [
            (
                "https://arxiv.org/abs/1706.03762v7",
                "10.48550/arXiv.1706.03762",
            ),
            (
                "https://arxiv.org/pdf/hep-th/9711200",
                "10.48550/arXiv.hep-th/9711200",
            ),
            (
                "https://doi.org/10.48550/arXiv.1706.03762",
                "10.48550/arXiv.1706.03762",
            ),
            (
                "https://dx.doi.org/10.1038/Nature14539",
                "10.1038/nature14539",
            ),
            (
                "https://doi.org/10.1016/S0140-6736(97)11096-0",
                "10.1016/s0140-6736(97)11096-0",
            ),
            (
                "https://dl.acm.org/doi/pdf/10.1145/3292500.3330701",
                "10.1145/3292500.3330701",
            ),
            (
                "https://www.frontiersin.org/articles/10.3389/fnins.2020.00001/full",
                "10.3389/fnins.2020.00001",
            ),
            (
                "https://www.biorxiv.org/content/10.1101/2020.12.15.422761v1.full.pdf",
                "10.1101/2020.12.15.422761",
            ),
            (
                "https://journals.plos.org/plosone/article?id=10.1371/journal.pone.0000308&utm_source=x",
                "10.1371/journal.pone.0000308",
            ),
        ] {
            let canonical = items::canonical_url(url).unwrap();
            assert_eq!(doi(&canonical).as_deref(), Some(expected), "{url}");
        }
        for url in [
            "https://www.nature.com/articles/nature14539",
            "https://openreview.net/forum?id=rJXMpikCZ",
            "https://10.0.4.210/paper",
            "https://example.org/v10.1234/x",
            "https://example.org/10.12/x",
            "https://doi.org/10.1234/",
            "https://arxiv.org/list/cs.CL/recent",
        ] {
            assert_eq!(doi(&items::canonical_url(url).unwrap()), None, "{url}");
        }
    }

    #[test]
    fn a_doi_stays_in_its_place_in_the_request() {
        for url in [
            "https://doi.org/10.1234/%2e%2e%2Fx",
            "https://doi.org/10.1234%2F..%2F..%2F..%2Fauthors",
            "https://example.org/10.1234/%2E%2E%2f%2e%2e%2f",
            "https://example.org/?id=10.1234/../../authors",
            "https://doi.org/10.1234/a%3Fselect=id%23b%25c%zz",
            "https://arxiv.org/abs/x%2F..%2F..%2Fauthors",
        ] {
            let doi = doi(&items::canonical_url(url).unwrap()).unwrap();
            stays(&doi);
        }
        for doi in [
            "10.1/../../x",
            "10.1/a?b=c",
            "10.1/a#b",
            "10.1/a%",
            "10.1/a\\..\\..\\x",
        ] {
            stays(doi);
        }
    }

    fn stays(doi: &str) {
        let url = url::Url::parse(&crate::fetch::openalex_url(doi)).unwrap();
        assert_eq!(url.host_str(), Some("api.openalex.org"));
        let path: Vec<&str> = url.path_segments().unwrap().collect();
        assert_eq!((path.len(), path[0]), (2, "works"), "{url}");
        assert!(path[1].starts_with("doi:10."), "{url}");
        assert!(url.query().unwrap().starts_with("select=doi,"), "{url}");
        assert_eq!(url.fragment(), None);
    }

    fn work(changes: Value) -> Work {
        let mut work = json!({
            "doi": "https://doi.org/10.1000/a_b",
            "title": "Deep learning",
            "type": "article",
            "publication_year": 2015,
            "is_retracted": false,
            "primary_location": {"source": {"display_name": "Nature", "type": "journal"}},
            "authorships": [{"author": {"display_name": "Yann LeCun"}},
                            {"author": {"display_name": "Geoffrey E. Hinton"}}],
            "biblio": {"volume": "521", "issue": "7553", "first_page": "436", "last_page": "444"},
        });
        let all = work.as_object_mut().unwrap();
        all.extend(changes.as_object().unwrap().clone());
        serde_json::from_value(work).unwrap()
    }

    #[test]
    fn a_bibtex_entry_has_what_is_known() {
        assert_eq!(
            bibtex(&work(json!({})), Some("1234.5678")),
            "@article{lecun2015deep,\n  author = {Yann LeCun and Geoffrey E. Hinton},\n  \
             title = {Deep learning},\n  journal = {Nature},\n  year = {2015},\n  \
             volume = {521},\n  number = {7553},\n  pages = {436--444},\n  \
             doi = {10.1000/a_b},\n  eprint = {1234.5678},\n  archivePrefix = {arXiv}\n}"
        );
        let nothing = json!({"doi": null, "title": null, "publication_year": null,
            "primary_location": null, "authorships": [], "biblio": null});
        assert_eq!(bibtex(&work(nothing), None), "@misc{paper\n}");
        for (kind, source, start, field) in [
            ("article", "journal", "@article{", "journal = {V}"),
            (
                "conference-paper",
                "conference",
                "@inproceedings{",
                "booktitle = {V}",
            ),
            (
                "conference-paper",
                "book series",
                "@inproceedings{",
                "booktitle = {V}",
            ),
            (
                "book-chapter",
                "book series",
                "@incollection{",
                "booktitle = {V}",
            ),
            ("preprint", "repository", "@misc{", "howpublished = {V}"),
        ] {
            let location = json!({"source": {"display_name": "V", "type": source}});
            let work = work(json!({"type": kind, "primary_location": location}));
            let entry = bibtex(&work, None);
            assert!(entry.starts_with(start) && entry.contains(field), "{entry}");
        }
    }

    #[test]
    fn a_bibtex_entry_is_escaped() {
        let entry = bibtex(
            &work(json!({
                "doi": "https://doi.org/10.1000/a}b",
                "title": "<i>In vivo</i> 5% &amp; $x_1$ {a\\b} #~^ of\n LLMs}",
                "authorships": [{"author": {"display_name": "Zoë Ångström-Müller"}},
                                {"author": {"display_name": "ATLAS and CMS"}},
                                {"author": {"display_name": "Google, Inc."}}],
            })),
            None,
        );
        assert!(
            entry.starts_with("@article{angstrommuller2015vivo,"),
            "{entry}"
        );
        assert!(
            entry.contains(
                "title = {In vivo 5\\% \\& \\$x\\_1\\$ \\textbraceleft{}a\\textbackslash{}b\
             \\textbraceright{} \\#\\textasciitilde{}\\textasciicircum{} of \
             {LLMs\\textbraceright{}}}"
            ),
            "{entry}"
        );
        assert!(entry.contains("Zoë Ångström-Müller and {ATLAS and CMS} and {Google, Inc.}"));
        assert!(!entry.contains("doi ="), "{entry}");
        assert_eq!(entry.matches('{').count(), entry.matches('}').count());
        let many: Vec<Value> = (0..3000)
            .map(|n| json!({"author": {"display_name": format!("A{n}")}}))
            .collect();
        let entry = bibtex(&work(json!({"authorships": many})), None);
        assert!(entry.contains(" and A99 and others}"), "{entry}");
    }

    #[test]
    fn only_a_404_is_not_found() {
        let url = "https://doi.org/10.1000/x";
        let none = read(Err(Fault::Http(404)), url).unwrap();
        assert_eq!(none.0.state, PaperState::NotFound);
        for fault in [
            Fault::Unreachable,
            Fault::TooLarge,
            Fault::Http(401),
            Fault::Http(429),
            Fault::Http(503),
        ] {
            assert!(read(Err(fault), url).is_err(), "{fault:?}");
        }
        for body in ["", "<html>", "{}", "null", r#"{"is_retracted": "no"}"#] {
            assert!(read(Ok(body.into()), url).is_err(), "{body}");
        }
        let least = read(Ok(r#"{"is_retracted": true}"#.into()), url);
        assert!(least.unwrap().0.retracted == Some(true));
    }

    #[test]
    fn an_abstract_is_put_back_in_order() {
        let summary = |words: Value| work(json!({"abstract_inverted_index": words})).summary();
        let words = json!({"n<k": [2], "if": [1], "true": [0, 3]});
        assert_eq!(summary(words).unwrap(), "true if n<k true");
        assert_eq!(
            summary(json!({"<i>In": [0], "vivo</i>": [1]})).unwrap(),
            "In vivo"
        );
        assert_eq!(summary(json!({})), None);
        assert_eq!(summary(Value::Null), None);
    }

    #[test]
    fn a_paper_is_by_three_authors_at_most() {
        let by = |authors: &[&str], year| {
            let authors = Some(authors.iter().map(|a| a.to_string()).collect());
            Paper {
                authors,
                year,
                ..Paper::default()
            }
            .by()
        };
        assert_eq!(by(&["A", "B", "C"], Some(2020)).unwrap(), "A, B, C · 2020");
        assert_eq!(by(&["A", "B", "C", "D"], None).unwrap(), "A, B, C et al.");
        assert_eq!(by(&[], Some(2020)).unwrap(), "2020");
        assert_eq!(by(&[], None), None);
    }
}
