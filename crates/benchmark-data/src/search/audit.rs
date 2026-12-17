//! Reconstruct the original sample from public source captures and the pinned draw.
use super::{
    Card, Evidence, Page, Titles, Work,
    capture::{Edition, requests},
};
use crate::{
    catalog::{Database, Record},
    pack::{self, key, normalize, sha},
};
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, NaiveDate};
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

type Names = HashSet<String>;
#[derive(Deserialize)]
struct SourcePage {
    slug: String,
    id: u64,
    date_gmt: String,
    featured_media: u64,
}
#[derive(Deserialize)]
struct Media {
    id: u64,
    source_url: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Title {
    id: u64,
    id_mal: u64,
    format: String,
    start_date: Date,
    title: Titles,
    synonyms: Vec<String>,
}
#[derive(Deserialize)]
struct Date {
    year: i32,
    month: u32,
    day: u32,
}

struct Captures {
    catalog: HashMap<String, Vec<String>>,
    posters: HashMap<String, Vec<Page>>,
    titles: HashMap<u64, Title>,
}

fn stem(path: &str) -> Result<&str> {
    Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .context("missing poster name")
}

fn captures(directory: &Path) -> Result<Captures> {
    let href = Regex::new(r#"href="/shows/([^?#/"]+)/?""#)?;
    let mut slugs = HashMap::new();
    let mut titles = HashMap::new();
    let mut pages = vec![];
    let mut media = HashMap::new();
    for item in requests()? {
        if item.file == "aod.jsonl" {
            continue;
        }
        let raw = pack::pinned(directory.join(&item.file), &item.sha256)?;
        if item.file == "listing.html" {
            for cap in href.captures_iter(str::from_utf8(&raw)?) {
                slugs.insert(key(&cap[1]), cap[1].to_owned());
            }
        } else if item.file.starts_with("anilist") {
            let mut reply: Value = serde_json::from_slice(&raw)?;
            for t in serde_json::from_value::<Vec<Title>>(reply["data"]["Page"]["media"].take())? {
                titles.insert(t.id, t);
            }
        } else if item.file.starts_with("pages") {
            pages.extend(serde_json::from_slice::<Vec<SourcePage>>(&raw)?);
        } else {
            for m in serde_json::from_slice::<Vec<Media>>(&raw)? {
                media.insert(m.id, stem(&m.source_url)?.to_owned());
            }
        }
    }
    let mut catalog = HashMap::new();
    for card in pack::rows::<Card>("benchmarks/search/catalog.jsonl")? {
        let slug = slugs
            .remove(&card.id)
            .context("page missing from captured listing")?;
        catalog.insert(slug, card.titles);
    }
    let mut posters: HashMap<_, Vec<_>> = HashMap::new();
    for p in pages {
        if catalog.contains_key(&p.slug) && p.featured_media != 0 {
            let poster = media.get(&p.featured_media).context("missing poster")?;
            let created = p.date_gmt.get(..10).context("invalid page date")?.parse()?;
            posters.entry(poster.clone()).or_default().push(Page {
                slug: p.slug,
                post: p.id,
                created,
                poster: poster.clone(),
            });
        }
    }
    Ok(Captures {
        catalog,
        posters,
        titles,
    })
}

fn in_season(row: &Record, page: &Page) -> bool {
    let month = match row.season.season.as_str() {
        "WINTER" => 2,
        "SPRING" => 5,
        "SUMMER" => 8,
        "FALL" => 11,
        _ => 0,
    };
    let delta = 12 * i64::from(page.created.year() - row.season.year.unwrap_or_default())
        + i64::from(page.created.month())
        - month;
    delta.abs() <= if row.kind == "MOVIE" { 22 } else { 3 }
}

fn eligible(row: &Record) -> bool {
    matches!(row.kind.as_str(), "TV" | "ONA" | "MOVIE")
        && row.status == "FINISHED"
        && row
            .season
            .year
            .is_some_and(|year| (2000..=2026).contains(&year))
        && row.episodes > 0
        && row.sources.len() >= 6
        && !row.tags.iter().any(|t| t == "hentai")
        && row
            .sources
            .iter()
            .any(|s| s.starts_with("https://myanimelist.net/anime/"))
}

fn absent(row: &Record, names: &Names) -> bool {
    let film = row.kind == "MOVIE";
    row.duration
        .as_ref()
        .is_some_and(|d| d.value >= if film { 3000 } else { 1080 })
        && (film || row.episodes >= 6)
        && names.iter().all(|n| n.chars().count() >= 3)
        && names
            .iter()
            .any(|n| n.chars().any(|c| matches!(c,'あ'..='ん'|'ァ'..='ン')))
        && !row.tags.iter().any(|t| t == "chinese animation")
        && row.picture.starts_with("https://cdn.myanimelist.net/")
}

fn no_substring(names: &Names, labels: &Names) -> bool {
    names
        .iter()
        .all(|name| !labels.iter().any(|label| label.contains(name)))
}
fn ordered(ids: &mut [u64], seed: &str) {
    ids.sort_by_cached_key(|id| sha(format!("{seed}\n{id}")));
}

#[derive(Deserialize)]
struct Plan {
    excluded_components: HashSet<u64>,
    edition_anchors: Vec<u64>,
    rejected: HashMap<u64, String>,
}

struct Draw<'a> {
    assignments: HashMap<u64, (&'static str, &'static str)>,
    matches: HashMap<u64, &'a Page>,
    aliases: HashMap<u64, Names>,
    index: Names,
}

fn draw<'a>(db: &Database, data: &'a Captures) -> Result<Draw<'a>> {
    let plan: Plan = pack::load("benchmarks/catalogue/sampling.json")?;
    let labels: HashMap<_, Names> = data
        .catalog
        .iter()
        .map(|(slug, names)| {
            (
                slug,
                names.iter().chain([slug]).map(|t| normalize(t)).collect(),
            )
        })
        .collect();
    let index: Names = labels.values().flatten().cloned().collect();
    let mut aliases = HashMap::new();
    let mut matches = HashMap::new();
    let mut listed = HashSet::new();
    for (&i, row) in &db.records {
        let names: Names = row
            .synonyms
            .iter()
            .chain([&row.title])
            .map(|s| normalize(s))
            .collect();
        let art = if row.picture.starts_with("https://cdn.myanimelist.net/") {
            data.posters.get(stem(&row.picture)?)
        } else {
            None
        };
        if let Some(pages) = art {
            for page in pages {
                if !names.is_disjoint(&labels[&page.slug]) {
                    matches.insert(i, page);
                }
            }
        }
        if art.is_some() || !names.is_disjoint(&index) {
            listed.insert(db.families[&i]);
        }
        aliases.insert(i, names);
    }
    let mut pools: HashMap<_, Vec<_>> = HashMap::new();
    let mut blocked = plan.excluded_components;
    for (&id, row) in &db.records {
        let family = db.families[&id];
        if blocked.contains(&family) || !eligible(row) {
            continue;
        }
        if let Some(page) = matches.get(&id) {
            if data.catalog[&page.slug].len() == 1 && in_season(row, page) {
                pools.entry("catalog").or_default().push(id);
            }
        } else if !listed.contains(&family)
            && absent(row, &aliases[&id])
            && no_substring(&aliases[&id], &index)
        {
            let cohort = if row.season.year < Some(2020) {
                "archive"
            } else {
                "recent"
            };
            pools.entry(cohort).or_default().push(id);
        }
    }
    let mut selected = vec![("edition", plan.edition_anchors)];
    for i in &selected[0].1 {
        blocked.insert(*db.families.get(i).context("missing edition anchor")?);
    }
    for (name, count) in [("catalog", 195), ("recent", 36), ("archive", 36)] {
        let mut ids = pools.remove(name).context("missing cohort")?;
        ordered(&mut ids, "search-2026-v1");
        let chosen: Vec<_> = ids
            .into_iter()
            .filter(|id| blocked.insert(db.families[id]))
            .take(count)
            .collect();
        ensure!(chosen.len() == count, "insufficient {name} candidates");
        selected.push((name, chosen));
    }
    let mut rejected = plan.rejected;
    let mut assignments = HashMap::new();
    let mut families = HashSet::new();
    for (cohort, mut ids) in selected {
        ids.retain(|id| rejected.remove(id).is_none());
        ordered(&mut ids, "search-split-2026-v1");
        for (j, id) in ids.into_iter().enumerate() {
            let split = if j % 3 == 2 { "holdout" } else { "validation" };
            ensure!(
                families.insert(db.families[&id]),
                "anchors share a component"
            );
            assignments.insert(id, (cohort, split));
        }
    }
    ensure!(
        rejected.is_empty(),
        "a rejected work was outside the sample"
    );
    Ok(Draw {
        assignments,
        matches,
        aliases,
        index,
    })
}

fn editions(dir: &Path) -> Result<HashMap<String, Edition>> {
    let mut map = HashMap::new();
    for mut row in pack::rows::<Edition>(dir.join("editions.jsonl"))? {
        // Repeating the same check changes the timestamp.
        row.observed_utc.clear();
        ensure!(
            map.insert(row.slug.clone(), row).is_none(),
            "duplicate edition evidence"
        );
    }
    Ok(map)
}

pub(crate) fn audit(dir: &Path) -> Result<()> {
    let data = captures(dir)?;
    let db = Database::read(&dir.join("aod.jsonl"))?;
    let sample = draw(&db, &data)?;
    let works: HashMap<_, _> = pack::rows::<Work>("benchmarks/catalogue/works.jsonl")?
        .into_iter()
        .map(|w| (w.anilist, w))
        .collect();
    let anchors: HashSet<_> = works
        .values()
        .filter(|w| w.anchor.is_none())
        .map(|w| w.anilist)
        .collect();
    ensure!(
        anchors == sample.assignments.keys().copied().collect(),
        "reviewed sample differs from pinned draw"
    );
    let releases = editions(dir)?;
    ensure!(
        releases == editions(Path::new("benchmarks/catalogue"))?,
        "release evidence changed"
    );
    for (&id, w) in &works {
        let anchor = w.anchor.unwrap_or(id);
        let m = data.titles.get(&id).context("missing AniList title")?;
        let d = &m.start_date;
        let start =
            NaiveDate::from_ymd_opt(d.year, d.month, d.day).context("invalid start date")?;
        ensure!(
            sample.assignments.get(&anchor) == Some(&(w.cohort.as_str(), w.split.as_str()))
                && db.families.get(&id) == db.families.get(&anchor)
                && works[&anchor].group == w.group
                && w.mal == m.id_mal
                && w.format == m.format
                && db.records[&id]
                    .sources
                    .contains(&format!("https://myanimelist.net/anime/{}", m.id_mal))
                && w.start == start
                && w.titles == m.title
                && w.synonyms.iter().all(|s| m.synonyms.contains(s)),
            "source or split conflict for AniList {id}"
        );
        let mut names = sample.aliases[&id].clone();
        names.extend(
            m.title
                .fields()
                .map(|(_, n)| n)
                .chain(m.synonyms.iter())
                .map(|s| normalize(s)),
        );
        let valid = match &w.page {
            Some(Evidence::Edition { slug, release }) => {
                releases
                    .get(slug)
                    .is_some_and(|r| r.named.contains(release))
                    && names.contains(&normalize(release))
            }
            Some(Evidence::Page(p)) => {
                let days = (p.created - start).num_days();
                let compatible = if m.format == "MOVIE" {
                    (0..=730).contains(&days)
                } else {
                    days.abs() <= 14
                };
                compatible && sample.matches.get(&id) == Some(&p)
            }
            None if w.review.is_some() => {
                names.is_disjoint(&sample.index) && releases.values().any(|e| e.group == w.group)
            }
            None => w.aliases_checked == Some(names.len()) && no_substring(&names, &sample.index),
        };
        ensure!(valid, "page evidence conflict for AniList {id}");
    }
    println!(
        "Verified {} works from {} families",
        works.len(),
        anchors.len()
    );
    Ok(())
}
