//! Pinned public crosswalks and the reviewed grouping decisions.
use crate::{
    Split,
    pack::{self, Case, Judgment, Outcome, Pack, key},
};
use anime_benchmark::{Entry, Input, Relation};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::Path,
    rc::Rc,
};

const DB_HASH: &str = "8a63189782176fe19e00eca275288ba855ce54d6cb4d7ae97ec71450f861b1aa";
const CROSSWALK_HASH: &str = "4e64548dfe023af4d978f303d10179610bb8b512c31ab1c6731dac756083ef19";
const CREDIT: &str = concat!(
    "Adapted from manami-project/anime-offline-database 2026-27 ",
    "(ODbL 1.0, DbCL 1.0, https://github.com/manami-project/anime-offline-database/blob/2026-27/LICENSE). ",
    "Membership checks use Fribb/anime-lists at aeaaf9b5."
);

#[derive(Deserialize)]
pub(crate) struct Season {
    pub year: Option<i32>,
    pub season: String,
}
#[derive(Deserialize)]
pub(crate) struct Duration {
    pub value: u64,
}
#[derive(Deserialize)]
pub(crate) struct Record {
    pub sources: Vec<String>,
    #[serde(rename = "relatedAnime")]
    pub related: Vec<String>,
    pub title: String,
    pub synonyms: Vec<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub status: String,
    #[serde(rename = "animeSeason")]
    pub season: Season,
    pub episodes: u32,
    pub picture: String,
    pub tags: Vec<String>,
    pub duration: Option<Duration>,
}

pub(crate) struct Database {
    pub records: BTreeMap<u64, Rc<Record>>,
    pub families: BTreeMap<u64, u64>,
}

impl Database {
    pub(crate) fn read(path: &Path) -> Result<Self> {
        let raw = pack::pinned(path, DB_HASH)?;
        let rows = str::from_utf8(&raw)?
            .lines()
            .skip(1)
            .map(|s| serde_json::from_str::<Record>(s).map(Rc::new))
            .collect::<serde_json::Result<Vec<_>>>()?;
        // Components can cross records with no AniList entry. Build all edges
        // before projecting the connected components onto the requested IDs.
        let index: HashMap<_, _> = rows
            .iter()
            .enumerate()
            .flat_map(|(i, row)| row.sources.iter().map(move |url| (url, i)))
            .collect();
        let mut links = vec![vec![]; rows.len()];
        for (i, row) in rows.iter().enumerate() {
            for url in &row.related {
                if let Some(&j) = index.get(url) {
                    links[i].push(j);
                    links[j].push(i);
                }
            }
        }
        let mut ids = BTreeMap::new();
        for (url, &i) in &index {
            if let Some(id) = url.strip_prefix("https://anilist.co/anime/") {
                ids.insert(id.parse::<u64>()?, i);
            }
        }
        let mut owners = vec![None; rows.len()];
        let mut records = BTreeMap::new();
        let mut families = BTreeMap::new();
        for (id, i) in ids {
            let mut stack = vec![i];
            while let Some(node) = stack.pop() {
                if owners[node].is_none() {
                    owners[node] = Some(id);
                    stack.extend_from_slice(&links[node]);
                }
            }
            // A record may list more than one AniList ID.
            records.insert(id, Rc::clone(&rows[i]));
            families.insert(id, owners[i].context("missing component")?);
        }
        Ok(Self { records, families })
    }
}

#[derive(Deserialize, Default)]
pub(crate) struct Tmdb {
    pub tv: Option<u64>,
    #[serde(default)]
    pub movie: Vec<u64>,
}
#[derive(Deserialize, Default)]
pub(crate) struct Seasons {
    pub tvdb: Option<u32>,
}
#[derive(Deserialize)]
pub(crate) struct Link {
    anilist_id: Option<u64>,
    pub mal_id: Option<u64>,
    pub tvdb_id: Option<u64>,
    #[serde(default)]
    pub imdb_id: Vec<String>,
    #[serde(default)]
    pub themoviedb_id: Tmdb,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub season: Seasons,
}
pub(crate) type Crosswalk = HashMap<u64, Link>;

pub(crate) fn crosswalk(path: &Path) -> Result<Crosswalk> {
    let rows: Vec<Link> = serde_json::from_slice(&pack::pinned(path, CROSSWALK_HASH)?)?;
    Ok(rows
        .into_iter()
        .filter_map(|r| r.anilist_id.map(|id| (id, r)))
        .collect())
}

pub(crate) fn numbers(text: &str) -> Result<Vec<u64>> {
    text.split(',').map(|n| Ok(n.parse()?)).collect()
}

pub(crate) struct Membership {
    pub split: String,
    name: String,
    pub groups: Vec<Vec<u64>>,
}
pub(crate) fn memberships() -> Result<Vec<Membership>> {
    pack::table(
        "benchmarks/catalogue/groups.tsv",
        ["split", "group", "groups"],
    )?
    .into_iter()
    .map(|[split, name, groups]| {
        Ok(Membership {
            split,
            name,
            groups: groups
                .split_whitespace()
                .map(numbers)
                .collect::<Result<_>>()?,
        })
    })
    .collect()
}

pub(crate) fn build(database: &Path, mapping: &Path, output: &Path) -> Result<()> {
    let db = Database::read(database)?;
    let links = crosswalk(mapping)?;
    let plans = memberships()?;
    let mut used = HashSet::new();
    for split in Split::BOTH.map(Split::name) {
        let mut pack = Pack::new("grouping", split);
        pack.credit = Some(CREDIT);
        for plan in plans.iter().filter(|p| p.split == split) {
            let mut ids = BTreeMap::new();
            let mut families = BTreeSet::new();
            let mut series = vec![];
            let mut movie = false;
            let mut bonus = false;
            for (group, items) in plan.groups.iter().enumerate() {
                for &id in items {
                    let record = db
                        .records
                        .get(&id)
                        .with_context(|| format!("missing record {id}"))?;
                    families.insert(db.families[&id]);
                    ensure!(
                        ids.insert(id, key(&format!("entry:anilist:{id}")))
                            .is_none(),
                        "duplicate record {id}"
                    );
                    bonus |= matches!(record.kind.as_str(), "OVA" | "SPECIAL");
                    if record.kind == "MOVIE" {
                        ensure!(items.len() == 1, "movie {id} shares a group");
                        movie = true;
                        continue;
                    }
                    let row = links.get(&id).context("missing crosswalk")?;
                    let tvdb = row.tvdb_id.filter(|n| *n > 0).context("missing TVDB ID")?;
                    let tmdb = row
                        .themoviedb_id
                        .tv
                        .filter(|n| *n > 0)
                        .context("missing TMDB ID")?;
                    for &(other, a, b) in &series {
                        ensure!(
                            (other == group) == (a == tvdb) && (other == group) == (b == tmdb),
                            "disputed membership for {id}"
                        );
                    }
                    series.push((group, tvdb, tmdb));
                }
            }
            ensure!(
                families.len() == 1 && used.insert(families),
                "{} spans or reuses a component",
                plan.name
            );
            let urls: HashMap<_, _> = ids
                .iter()
                .flat_map(|(i, item)| db.records[i].sources.iter().map(move |url| (url, item)))
                .collect();
            let mut entries = vec![];
            for (i, item) in &ids {
                let row = &db.records[i];
                let related: BTreeSet<_> = row
                    .related
                    .iter()
                    .filter_map(|url| urls.get(url).copied())
                    .filter(|x| *x != item)
                    .collect();
                let relations: Vec<_> = related
                    .into_iter()
                    .map(|id| Relation {
                        id: id.clone(),
                        kind: "RELATED".into(),
                    })
                    .collect();
                entries.push(Entry {
                    id: item.clone(),
                    title: row.title.clone(),
                    year: row
                        .season
                        .year
                        .context("missing release year")?
                        .try_into()?,
                    format: row.kind.clone(),
                    relations,
                });
            }
            entries.sort_unstable_by(|a, b| a.id.cmp(&b.id));
            let n = series
                .iter()
                .map(|(group, ..)| group)
                .collect::<HashSet<_>>()
                .len();
            let mut tags = vec![if n > 1 {
                "multiple-series"
            } else {
                "one-series"
            }];
            let mut reason = format!(
                "The TVDB and TMDB fields agree on {n} series. Keep the seasons and bonus entries with their series."
            );
            if movie {
                tags.push("movie");
                reason.push_str(" Give each film its own group.");
            }
            if bonus {
                tags.push("bonus");
            }
            if plan.groups.iter().any(|g| g.len() > 1) {
                tags.push("join");
            }
            let groups: Vec<_> = plan
                .groups
                .iter()
                .map(|g| g.iter().map(|i| &ids[i]).collect::<Vec<_>>())
                .collect();
            let id = key(&format!("group:{}", plan.name));
            pack.cases.push(Case::new(
                id,
                Input::Grouping { entries },
                Judgment {
                    outcome: Outcome::Groups { groups },
                    group: &plan.name,
                    tags,
                    reason: &reason,
                    related: None,
                },
            )?);
        }
        pack.write(&output.join(format!("grouping-{split}")))?;
    }
    Ok(())
}
