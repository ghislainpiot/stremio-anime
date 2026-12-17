//! Verify seasonal positions against full guides. Keep crosswalk IDs and titles out of adapter inputs.
use crate::{
    Split,
    catalog::numbers,
    fetch::Cache,
    pack::{self, Case, Judgment, Outcome, Pack, normalize, sha},
};
use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, hash_map::Entry},
    path::Path,
};

const CREDIT: &str = concat!(
    "Adapted from TVmaze (https://www.tvmaze.com/api#licensing), ",
    "CC BY-SA 4.0 (https://creativecommons.org/licenses/by-sa/4.0/), and AniZip."
);

pub(crate) fn key(text: &str) -> String {
    sha(text)[..12].to_owned()
}

#[derive(Deserialize)]
struct Mappings {
    anilist_id: u64,
    thetvdb_id: Option<u64>,
}
#[derive(Deserialize)]
struct Names {
    en: Option<String>,
    ja: Option<String>,
}
#[derive(Deserialize)]
struct AniZip {
    mappings: Mappings,
    titles: Option<Names>,
    #[serde(rename = "episodeCount")]
    count: Option<u32>,
    episodes: Option<BTreeMap<String, Value>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Episode {
    episode: String,
    air_date: Option<NaiveDate>,
    title: Option<Names>,
    season_number: Option<u32>,
    episode_number: Option<u32>,
    tvdb_id: Option<u64>,
}

#[derive(Serialize)]
pub(crate) struct Candidate {
    pub id: String,
    pub show: String,
    pub number: u32,
    pub air_date: Option<NaiveDate>,
    #[serde(skip)]
    pub season: Option<u32>,
    #[serde(skip)]
    pub episode: Option<u32>,
    #[serde(skip)]
    pub tvdb_id: Option<u64>,
    #[serde(skip)]
    title: Option<String>,
}
#[derive(Serialize)]
pub(crate) struct Request<'a> {
    pub show: &'a str,
    pub season: u32,
    pub number: u32,
    pub air_date: NaiveDate,
}

#[derive(Serialize)]
pub(crate) struct Mapping<'a> {
    pub episode: Request<'a>,
    pub candidates: &'a [&'a Candidate],
}

pub(crate) struct Guide {
    pub tvdb: Option<u64>,
    pub episodes: BTreeMap<u32, Candidate>,
}

impl Guide {
    pub(crate) fn load(cache: &mut Cache<'_>, aid: u64) -> Result<Self> {
        let g: AniZip = cache.json(
            &format!("anilist-{aid}"),
            &format!("https://api.ani.zip/mappings?anilist_id={aid}"),
        )?;
        ensure!(g.mappings.anilist_id == aid, "wrong AniList guide");
        let title = g
            .titles
            .and_then(|t| t.en.filter(|n| !n.is_empty()).or(t.ja));
        let mut episodes = BTreeMap::new();
        for (label, raw) in g.episodes.unwrap_or_default() {
            if !label.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let number = label.parse::<u32>()?;
            let row: Episode = serde_json::from_value(raw)?;
            ensure!(
                row.episode == number.to_string() && label == row.episode,
                "inconsistent guide numbering"
            );
            let candidate = Candidate {
                id: key(&format!("anilist-{aid}-local-{number}")),
                show: title.clone().context("missing series title")?,
                number,
                air_date: row.air_date,
                season: row.season_number,
                episode: row.episode_number,
                tvdb_id: row.tvdb_id,
                title: row.title.and_then(|t| t.en.filter(|s| !s.is_empty())),
            };
            episodes.insert(number, candidate);
        }
        ensure!(
            episodes.keys().copied().eq(1..=g.count.unwrap_or_default()),
            "incomplete local guide {aid}"
        );
        Ok(Self {
            tvdb: g.mappings.thetvdb_id,
            episodes,
        })
    }
}

pub(crate) fn order(rows: &mut [&Candidate]) -> Result<()> {
    let mut fields = HashSet::new();
    ensure!(
        rows.iter()
            .all(|c| fields.insert((&c.show, c.number, c.air_date))),
        "indistinguishable options need manual review"
    );
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(())
}

#[derive(Deserialize)]
struct TvEpisode {
    id: u64,
    name: String,
    season: u32,
    number: u32,
    airdate: NaiveDate,
}
struct Series {
    name: String,
    episodes: HashMap<(u32, u32), TvEpisode>,
}

impl Series {
    fn load(cache: &mut Cache<'_>, tvdb: u64) -> Result<Self> {
        #[derive(Deserialize)]
        struct Show {
            id: u64,
            name: String,
            externals: Externals,
        }
        #[derive(Deserialize)]
        struct Externals {
            thetvdb: u64,
        }
        let show: Show = cache.json(
            &format!("lookup-{tvdb}"),
            &format!("https://api.tvmaze.com/lookup/shows?thetvdb={tvdb}"),
        )?;
        ensure!(show.externals.thetvdb == tvdb, "TVmaze identity conflict");
        let id = show.id;
        let rows: Vec<TvEpisode> = cache.json(
            &format!("episodes-{id}"),
            &format!("https://api.tvmaze.com/shows/{id}/episodes"),
        )?;
        let mut episodes = HashMap::new();
        for row in rows {
            ensure!(
                episodes.insert((row.season, row.number), row).is_none(),
                "duplicate TVmaze position"
            );
        }
        Ok(Self {
            name: show.name,
            episodes,
        })
    }

    fn verified<'a>(
        &'a self,
        guides: &BTreeMap<u64, &Guide>,
        reference: u64,
        season: u32,
        n: u32,
        offset: i32,
    ) -> Result<(&'a TvEpisode, u32)> {
        let ep = self
            .episodes
            .get(&(season, n))
            .context("missing TVmaze position")?;
        let number = n
            .checked_add_signed(offset)
            .context("invalid local position")?;
        let name = normalize(&ep.name);
        ensure!(
            !name.is_empty()
                && self
                    .episodes
                    .values()
                    .filter(|e| normalize(&e.name) == name)
                    .count()
                    == 1,
            "non-unique TVmaze title at {}",
            ep.id
        );
        let matches: Vec<_> = guides
            .iter()
            .flat_map(|(&id, guide)| guide.episodes.values().map(move |e| (id, e)))
            .filter(|(_, e)| e.title.as_deref().is_some_and(|s| normalize(s) == name))
            .map(|(i, e)| (i, e.number))
            .collect();
        ensure!(
            matches == [(reference, number)],
            "title disagreement at TVmaze {}",
            ep.id
        );
        // The Apocrypha guides differ on a leading article in an adjacent title.
        let adjacent = |title: &str| normalize(title.strip_prefix("The ").unwrap_or(title));
        for delta in [-1, 1] {
            if let Some(tv) = n
                .checked_add_signed(delta)
                .and_then(|i| self.episodes.get(&(season, i)))
                && let Some(other) = number
                    .checked_add_signed(delta)
                    .and_then(|i| guides[&reference].episodes.get(&i))
                && let Some(title) = &other.title
            {
                let current = adjacent(&tv.name);
                if !current.is_empty() && current == adjacent(title) {
                    return Ok((ep, number));
                }
            }
        }
        anyhow::bail!("no adjacent title confirms TVmaze {}", ep.id)
    }
}

fn describe(
    ep: &TvEpisode,
    reference: u64,
    local: u32,
    target: Option<&Candidate>,
    candidates: &[&Candidate],
) -> (Vec<&'static str>, String) {
    let title = if ep.name.chars().count() <= 65 {
        format!(" “{}”", ep.name)
    } else {
        String::new()
    };
    let mut reason = format!(
        "TVmaze {} matches AniZip {reference} episode {local} by the unique title{title} and an adjacent title.",
        ep.id
    );
    let gap = |date: NaiveDate| (date - ep.airdate).num_days().abs();
    let dates: Vec<_> = candidates.iter().filter_map(|e| e.air_date).collect();
    let nearest = dates.iter().copied().map(gap).min();
    let Some(target) = target else {
        let mut tags = vec!["outside-pool"];
        if nearest.is_some_and(|d| d <= 1) {
            tags.push("near-date-absence");
        }
        if dates.iter().any(|d| *d <= ep.airdate) && dates.iter().any(|d| *d >= ep.airdate) {
            tags.push("within-range-absence");
        }
        reason.push_str(" The supplied guides omit that entry.");
        return (tags, reason);
    };
    let mut tags = vec![if ep.number == local {
        "same-number"
    } else {
        "number-offset"
    }];
    if let Some(date) = target.air_date {
        if dates.iter().filter(|d| **d == date).count() > 1 {
            tags.push("shared-air-date");
        }
        let days = gap(date);
        if days > 0 {
            tags.push("date-shift");
            let unit = if days == 1 { "day" } else { "days" };
            reason.push_str(&format!(" The dates differ by {days} {unit}."));
            if nearest.is_some_and(|n| n > 1) {
                tags.push("distant-match");
            }
            if nearest.is_some_and(|n| n < days) {
                tags.push("misleading-date");
            }
        }
    } else {
        tags.push("missing-date");
        reason.push_str(" Its mapped date is missing.");
    }
    (tags, reason)
}

pub(crate) fn build(
    split: Split,
    dir: &Path,
    output: &Path,
    fetch: bool,
    revision: u32,
) -> Result<()> {
    let split = split.name();
    let mut cache = Cache::new(dir, fetch)?;
    let mut pack = Pack::new("mapping", split);
    pack.credit = Some(CREDIT);
    pack.revision = revision;
    let mut series = HashMap::new();
    let mut guides = HashMap::new();
    let mut positions = HashSet::new();
    let mut outcomes: HashMap<_, HashSet<bool>> = HashMap::new();
    let mut coverage = HashSet::new();
    for [group, ids, ref_id, season, offset, requests] in pack::table(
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
        let (reference, season, offset) = (
            ref_id.parse::<u64>()?,
            season.parse::<u32>()?,
            offset.parse::<i32>()?,
        );
        let supplied = numbers(&ids)?;
        let unique: BTreeSet<_> = supplied.iter().copied().collect();
        ensure!(unique.len() == supplied.len(), "duplicate guide");
        let suffix = unique
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join("-");
        for aid in unique.iter().copied().chain([reference]) {
            if let Entry::Vacant(entry) = guides.entry(aid) {
                let guide = Guide::load(&mut cache, aid)?;
                ensure!(
                    !guide.episodes.is_empty()
                        && guide.episodes.values().all(|e| e.title.is_some()),
                    "incomplete guide or titles for {aid}"
                );
                entry.insert(guide);
            }
        }
        let tvdb = guides[&reference].tvdb.context("missing series ID")?;
        if let Entry::Vacant(entry) = series.entry(tvdb) {
            entry.insert(Series::load(&mut cache, tvdb)?);
        }
        let tv = &series[&tvdb];
        let mut all: BTreeMap<_, _> = unique.iter().map(|i| (*i, &guides[i])).collect();
        let mut candidates: Vec<_> = all.values().flat_map(|g| g.episodes.values()).collect();
        order(&mut candidates)?;
        all.insert(reference, &guides[&reference]);
        for number in numbers(&requests)? {
            let number = number.try_into()?;
            ensure!(
                positions.insert((tv.name.clone(), season, number)),
                "repeated public episode"
            );
            let (ep, local) = tv.verified(&all, reference, season, number, offset)?;
            let target = unique
                .contains(&reference)
                .then(|| &guides[&reference].episodes[&local]);
            for scope in [format!("series {}", tv.name), format!("guides {suffix}")] {
                outcomes.entry(scope).or_default().insert(target.is_some());
            }
            let (mut tags, reason) = describe(ep, reference, local, target, &candidates);
            if candidates.iter().any(|c| c.air_date.is_none()) {
                tags.push("incomplete-dates");
            }
            coverage.extend(tags.iter().copied());
            let id = key(&format!("tvmaze-episode-{}-guide-{suffix}", ep.id));
            let episode = Request {
                show: &tv.name,
                season,
                number,
                air_date: ep.airdate,
            };
            let acceptable: Vec<_> = target.iter().map(|c| &c.id).collect();
            let expected = if target.is_some() { "pick" } else { "no_match" };
            pack.cases.push(Case::new(
                id,
                Mapping {
                    episode,
                    candidates: &candidates,
                },
                Judgment {
                    outcome: Outcome::Decision {
                        expected,
                        acceptable,
                    },
                    group: &group,
                    tags,
                    reason: &reason,
                    related: None,
                },
            )?);
        }
    }
    for (scope, variants) in outcomes {
        ensure!(
            variants.len() == 2,
            "include matches and absences for {scope}"
        );
    }
    for tag in [
        "near-date-absence",
        "distant-match",
        "number-offset",
        "incomplete-dates",
    ] {
        ensure!(coverage.contains(tag), "missing mapping coverage for {tag}");
    }
    let dest = output.join(format!("mapping-{split}"));
    pack.write(&dest)?;
    cache.save(&dest)
}
