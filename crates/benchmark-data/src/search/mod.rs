//! Build page lookup requests from reviewed spellings, independent of the target catalog.
mod audit;
mod capture;
pub(crate) use audit::audit;
pub(crate) use capture::capture;

use crate::{
    Split,
    pack::{self, Case, Catalog, Judgment, Outcome, Pack, key},
};
use anime_benchmark::Input;
use anyhow::{Context, Result, ensure};
use caseless::default_case_fold_str;
use chrono::NaiveDate;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::Path,
};

const CREDIT: &str = concat!(
    "Titles from AniList (https://anilist.co/). Pages from SubsPlease ",
    "(https://subsplease.org/shows/). Adapted from Anime Offline Database ",
    "2026-27 (https://github.com/manami-project/anime-offline-database/",
    "blob/2026-27/LICENSE), ODbL 1.0 and DbCL 1.0."
);

#[derive(Deserialize)]
struct Card {
    id: String,
    titles: Vec<String>,
}

#[derive(Deserialize, PartialEq, Eq)]
struct Page {
    slug: String,
    post: u64,
    created: NaiveDate,
    poster: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Evidence {
    Edition { slug: String, release: String },
    Page(Page),
}

#[derive(Deserialize, PartialEq, Eq)]
struct Titles {
    romaji: String,
    english: Option<String>,
    native: String,
}
impl Titles {
    fn fields(&self) -> impl Iterator<Item = (&'static str, &String)> {
        [
            ("romaji", Some(&self.romaji)),
            ("english", self.english.as_ref()),
            ("native", Some(&self.native)),
        ]
        .into_iter()
        .filter_map(|(s, v)| v.map(|t| (s, t)))
    }
}

#[derive(Deserialize)]
struct Work {
    anilist: u64,
    group: String,
    split: String,
    cohort: String,
    mal: u64,
    format: String,
    start: NaiveDate,
    titles: Titles,
    #[serde(default)]
    synonyms: Vec<String>,
    page: Option<Evidence>,
    aliases_checked: Option<usize>,
    review: Option<String>,
    anchor: Option<u64>,
}

impl Work {
    fn slug(&self) -> Option<&str> {
        Some(match self.page.as_ref()? {
            Evidence::Page(page) => &page.slug,
            Evidence::Edition { slug, .. } => slug,
        })
    }

    fn variants(&self) -> BTreeMap<String, (&String, Vec<&'static str>)> {
        let mut queries = BTreeMap::new();
        for (field, title) in self
            .titles
            .fields()
            .chain(self.synonyms.iter().map(|s| ("synonym", s)))
        {
            queries
                .entry(default_case_fold_str(title))
                .or_insert_with(|| (title, vec![]))
                .1
                .push(field);
        }
        queries
    }

    fn reason(&self) -> Result<String> {
        let mut reason = format!(
            "AniList {} ({}, {}). ",
            self.anilist, self.format, self.start
        );
        let proof = match &self.page {
            Some(Evidence::Edition { release, .. }) => {
                format!("The series page also lists the release “{release}”.")
            }
            Some(Evidence::Page(p)) => format!(
                "SubsPlease page {} dates from {}. Its poster number {} matches MyAnimeList {}.",
                p.post, p.created, p.poster, self.mal
            ),
            None => match &self.review {
                Some(s) => s.clone(),
                None => format!(
                    "None of {} normalized names occurs in a catalog label or slug.",
                    self.aliases_checked.context("missing alias count")?
                ),
            },
        };
        reason.push_str(&proof);
        Ok(reason)
    }
}

fn related_pages(
    catalog: &HashMap<String, Vec<String>>,
) -> Result<HashMap<String, BTreeSet<String>>> {
    let mut pages = HashMap::new();
    let mut used = HashSet::new();
    for [group, slugs] in pack::table("benchmarks/catalogue/related.tsv", ["group", "pages"])? {
        let ids: BTreeSet<_> = slugs.split_whitespace().map(key).collect();
        ensure!(
            ids.len() >= 2
                && ids
                    .iter()
                    .all(|id| catalog.contains_key(id) && used.insert(id.clone())),
            "invalid related pages for {group}"
        );
        ensure!(pages.insert(group, ids).is_none(), "duplicate group");
    }
    Ok(pages)
}

pub(crate) fn build(output: &Path) -> Result<()> {
    let catalog: HashMap<_, _> = pack::rows::<Card>("benchmarks/search/catalog.jsonl")?
        .into_iter()
        .map(|r| (r.id, r.titles))
        .collect();
    let related = related_pages(&catalog)?;
    let works = pack::rows::<Work>("benchmarks/catalogue/works.jsonl")?;
    let mut pages = HashMap::new();
    for w in &works {
        ensure!(
            Split::BOTH.iter().any(|s| s.name() == w.split),
            "unexpected search split"
        );
        if let Some(s) = w.slug() {
            *pages.entry(s).or_insert(0) += 1;
        }
    }
    let mut seen = HashSet::new();
    for split in Split::BOTH.map(Split::name) {
        let mut pack = Pack::new("search", split);
        pack.credit = Some(CREDIT);
        pack.catalog = Some(Catalog::Shared);
        for w in works.iter().filter(|w| w.split == split) {
            let accepted: Vec<_> = w.slug().map(key).into_iter().collect();
            let targets = accepted
                .first()
                .map(|id| catalog.get(id).context("missing catalog page"))
                .transpose()?;
            let reason = w.reason()?;
            for (folded, (query, fields)) in w.variants() {
                ensure!(seen.insert(folded), "repeated query {query:?}");
                let mut tags = vec![match targets {
                    None => "absent",
                    Some(t) if t.contains(query) => "exact",
                    Some(_) => "alternate",
                }];
                tags.extend(fields);
                tags.push(if w.cohort == "edition" {
                    "edition"
                } else {
                    "sampled"
                });
                if w.format == "MOVIE" {
                    tags.push("movie");
                }
                if w.slug().is_some_and(|slug| pages[slug] > 1) {
                    tags.push("shared");
                }
                if w.review.is_some() {
                    tags.push("near-miss");
                }
                if tags.contains(&"synonym")
                    && query.chars().filter(|c| c.is_alphanumeric()).count() <= 10
                {
                    tags.push("short");
                }
                let id = key(&format!("search\n{query}"));
                let related = if let (Some(target), Some(siblings)) =
                    (accepted.first(), related.get(&w.group))
                {
                    ensure!(siblings.contains(target), "missing target in {}", w.group);
                    Some(siblings.iter().filter(|s| *s != target).collect())
                } else {
                    None
                };
                pack.cases.push(Case::new(
                    id,
                    Input::Search {
                        query: query.to_owned(),
                        media_type: None,
                    },
                    Judgment {
                        outcome: Outcome::Search {
                            acceptable: &accepted,
                        },
                        group: &w.group,
                        tags,
                        reason: &reason,
                        related,
                    },
                )?);
            }
        }
        pack.write(&output.join(format!("search-{split}")))?;
    }
    Ok(())
}
