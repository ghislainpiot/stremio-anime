//! Protect evaluation splits across tasks, including aliases of the same work.
use crate::{
    catalog::{self, Crosswalk, Database, Link},
    pack,
};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};

#[derive(Eq, PartialEq, Hash, Debug, Clone)]
pub(crate) enum Id {
    AniList(u64),
    Mal(u64),
    Tvdb(u64),
    Imdb(String),
    TmdbTv(u64),
    TmdbMovie(u64),
    Tvmaze(u64),
    Release(u64),
    Metadata(String),
}

pub(crate) fn aliases(link: &Link) -> impl Iterator<Item = Id> + '_ {
    link.mal_id
        .map(Id::Mal)
        .into_iter()
        .chain(link.tvdb_id.map(Id::Tvdb))
        .chain(link.imdb_id.iter().cloned().map(Id::Imdb))
        .chain(link.themoviedb_id.tv.map(Id::TmdbTv))
        .chain(link.themoviedb_id.movie.iter().copied().map(Id::TmdbMovie))
}

#[derive(Deserialize)]
struct Batch {
    release: u64,
    anilist: Option<u64>,
    metadata_sha256: Option<String>,
}
#[derive(Deserialize)]
struct Guide {
    anilist: u64,
}
#[derive(Deserialize)]
struct Inventories {
    inventories: Vec<Batch>,
    #[serde(default)]
    guides: Vec<Guide>,
}
#[derive(Deserialize)]
struct Work {
    anilist: u64,
    split: String,
}
#[derive(Deserialize)]
struct Label {
    reason: String,
}

fn sources(split: &str) -> Result<HashSet<Id>> {
    let original = split == "development";
    let suffix = if original {
        String::new()
    } else {
        format!("-{split}")
    };
    let files: Inventories = pack::load(format!("benchmarks/files{suffix}/sources.json"))?;
    let mapping = fs::read_to_string(format!("benchmarks/mapping{suffix}/sources.sha256"))?;
    let mut ids = HashSet::new();
    for cap in Regex::new(r"anilist_id=(\d+)")?.captures_iter(&mapping) {
        ids.insert(Id::AniList(cap[1].parse()?));
    }
    for cap in Regex::new(r"tvmaze\.com/shows/(\d+)/")?.captures_iter(&mapping) {
        ids.insert(Id::Tvmaze(cap[1].parse()?));
    }
    let releases: Vec<Batch> = if original {
        ids.extend(files.guides.into_iter().map(|g| Id::AniList(g.anilist)));
        let re = Regex::new(r"(?:AniList |anilist:)(\d+)")?;
        for name in ["streamline", "search"] {
            for label in pack::rows::<Label>(format!("benchmarks/{name}/judgments.jsonl"))? {
                for cap in re.captures_iter(&label.reason) {
                    ids.insert(Id::AniList(cap[1].parse()?));
                }
            }
        }
        // These secondary labels cite a provider page without the catalog ID.
        ids.extend(
            [
                140660, 158895, 147216, 146321, 235, 157692, 112649, 206875, 137667, 171026,
                141774, 123474, 132055, 135866, 21613,
            ]
            .map(Id::AniList),
        );
        ids.insert(Id::Mal(40750));
        pack::load("benchmarks/ranking/sources.json")?
    } else {
        for work in pack::rows::<Work>("benchmarks/catalogue/works.jsonl")? {
            if work.split == split {
                ids.insert(Id::AniList(work.anilist));
            }
        }
        for family in catalog::memberships()? {
            if family.split == split {
                ids.extend(family.groups.into_iter().flatten().map(Id::AniList));
            }
        }
        for [_, guides, reference, ..] in pack::table(
            format!("benchmarks/guides/{split}.tsv"),
            [
                "group",
                "guides",
                "reference",
                "season",
                "offset",
                "episodes",
            ],
        )? {
            ids.extend(catalog::numbers(&guides)?.into_iter().map(Id::AniList));
            ids.insert(Id::AniList(reference.parse()?));
        }
        pack::rows(format!("benchmarks/ranking{suffix}/sources.jsonl"))?
    };
    for batch in files.inventories.into_iter().chain(releases) {
        if !original {
            ids.insert(Id::AniList(
                batch.anilist.context("batch missing AniList ID")?,
            ));
        }
        ids.insert(Id::Release(batch.release));
        if let Some(hash) = batch.metadata_sha256 {
            ids.insert(Id::Metadata(hash));
        }
    }
    Ok(ids)
}

fn works(ids: &HashSet<Id>) -> Vec<u64> {
    ids.iter()
        .filter_map(|id| {
            if let Id::AniList(a) = id {
                Some(*a)
            } else {
                None
            }
        })
        .collect()
}

pub(crate) fn reserved(db: &Database, map: &Crosswalk) -> Result<HashSet<Id>> {
    let mut ids = sources("validation")?;
    ids.extend(sources("holdout")?);
    let mut links = HashSet::new();
    let mut neighbors = HashSet::new();
    for id in works(&ids) {
        if let Some(row) = map.get(&id) {
            ids.extend(aliases(row));
        }
        let record = db
            .records
            .get(&id)
            .with_context(|| format!("unknown work {id}"))?;
        links.extend(&record.sources);
        neighbors.extend(&record.related);
    }
    for (&id, row) in &db.records {
        if row.related.iter().any(|u| links.contains(u))
            || row.sources.iter().any(|u| neighbors.contains(u))
        {
            ids.insert(Id::AniList(id));
        }
    }
    Ok(ids)
}

pub(crate) fn check(database: Option<&Path>, mapping: Option<&Path>) -> Result<()> {
    let db = database.map(Database::read).transpose()?;
    let map = mapping
        .map(catalog::crosswalk)
        .transpose()?
        .unwrap_or_default();
    let mut owners = HashMap::new();
    let mut links = HashMap::new();
    for split in ["development", "validation", "holdout"] {
        let mut ids = sources(split)?;
        let titles = works(&ids);
        for id in &titles {
            if let Some(row) = map.get(id) {
                ids.extend(aliases(row));
            }
            if let Some(db) = &db {
                let work = db
                    .records
                    .get(id)
                    .with_context(|| format!("unknown work {id}"))?;
                for url in &work.sources {
                    links.insert(url, *id);
                }
            }
        }
        let batches = ids.iter().filter(|id| matches!(id, Id::Release(_))).count();
        for id in ids {
            if let Some(other) = owners.get(&id) {
                anyhow::bail!("{id:?} belongs to {other} and {split}");
            }
            owners.insert(id, split);
        }
        println!(
            "{split}: {} AniList IDs, {batches} source batches",
            titles.len()
        );
    }
    // Only direct edges count. An unrelated crossover can join many series.
    if let Some(db) = &db {
        for &id in links.values() {
            for url in &db.records[&id].related {
                if let Some(&j) = links.get(url) {
                    ensure!(
                        owners[&Id::AniList(id)] == owners[&Id::AniList(j)],
                        "related titles in different splits: {id} and {j}"
                    );
                }
            }
        }
    }
    Ok(())
}
