//! Local logs select a set of requests. Only the public guides determine the answers.
use crate::{
    catalog::{self, Crosswalk, Database},
    episodes::{self, Candidate, Guide, Mapping, Request},
    evidence::{self, Id},
    fetch::Cache,
    pack::{self, Case, Judgment, Outcome, Pack},
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use percent_encoding::percent_decode_str;
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs::File,
    io::{self, BufRead, BufReader},
    path::Path,
};

const CREDIT: &str = concat!(
    "Series from Cinemeta, local guides from AniZip. ",
    "Series links use Fribb/anime-lists aeaaf9b5. ",
    "Split checks use manami-project/anime-offline-database 2026-27."
);
type Audit = BTreeMap<String, usize>;
type Episodes = BTreeMap<String, BTreeSet<(u32, u32)>>;

fn count(audit: &mut Audit, key: &str) {
    *audit.entry(key.to_owned()).or_default() += 1;
}

fn completions(journal: impl BufRead, audit: &mut Audit) -> Result<HashSet<(i64, String, u16)>> {
    let mut lookups = HashSet::new();
    let mut titles: HashMap<String, HashSet<(String, String)>> = HashMap::new();
    for line in journal.lines() {
        // journalctl also emits systemd lifecycle messages.
        let Ok(row) = serde_json::from_str::<Value>(&line?) else {
            continue;
        };
        let fields = &row["fields"];
        match fields["event"].as_str() {
            Some(event @ ("playback_lookup_started" | "playback_ready")) => {
                let Some(spans) = row["spans"].as_array() else {
                    continue;
                };
                let span = |name: &str| spans.iter().find(|s| s["name"] == name);
                let Some(method @ ("HEAD" | "GET")) =
                    span("http_request").and_then(|s| s["method"].as_str())
                else {
                    continue;
                };
                count(audit, &format!("{method} {event}"));
                if method == "GET"
                    && let Some(release) = span("playback_release")
                    && let (Some(slug), Some(title)) = (
                        release["show_slug"].as_str(),
                        release["release_title"].as_str(),
                    )
                    && !slug.is_empty()
                    && !title.is_empty()
                {
                    titles
                        .entry(event.to_owned())
                        .or_default()
                        .insert((slug.to_owned(), title.to_owned()));
                }
            }
            Some("stream_lookup_completed") => {
                let span = &row["span"];
                if span["name"] != "stream_lookup" || span["content_type"] != "series" {
                    continue;
                }
                count(audit, "series completions");
                let status = match fields["outcome"].as_str() {
                    Some("found" | "empty") => 200,
                    Some("bad_request") => 400,
                    Some("not_found") => 404,
                    Some("error") => 500,
                    _ => continue,
                };
                let time = DateTime::parse_from_rfc3339(
                    row["timestamp"]
                        .as_str()
                        .context("missing journal timestamp")?,
                )?;
                let video = span["video_id"].as_str().context("missing video ID")?;
                lookups.insert((time.timestamp(), video.to_owned(), status));
            }
            _ => {}
        }
    }
    for (event, distinct) in titles {
        audit.insert(
            format!("distinct SubsPlease titles at GET {event}"),
            distinct.len(),
        );
    }
    Ok(lookups)
}

fn select(journal: impl BufRead, access: impl BufRead) -> Result<(Episodes, Audit)> {
    let mut audit = Audit::new();
    let lookups = completions(journal, &mut audit)?;
    let request = Regex::new(
        r#"^(?:\S+ ){3}\[([^\]]+)\] "GET /stream/series/([^ ?/]+)\.json(?:\?[^ ]*)? HTTP/[\d.]+" (\d{3}) "#,
    )?;
    let episode = Regex::new(r"^(tt[0-9]+):([1-9][0-9]*):([1-9][0-9]*)$")?;
    let mut episodes = Episodes::new();
    for line in access.lines() {
        let line = line?;
        let Some(parts) = request.captures(&line) else {
            continue;
        };
        count(&mut audit, "series requests");
        let time = DateTime::parse_from_str(&parts[1], "%d/%b/%Y:%H:%M:%S %z")?;
        let video = percent_decode_str(&parts[2])
            .decode_utf8_lossy()
            .into_owned();
        let lookup = (time.timestamp(), video, parts[3].parse::<u16>()?);
        if !lookups.contains(&lookup) {
            count(&mut audit, "requests without a matching completion");
            continue;
        }
        let Some(e) = episode.captures(&lookup.1) else {
            count(&mut audit, "requests outside seasonal numbering");
            continue;
        };
        episodes
            .entry(e[1].to_owned())
            .or_default()
            .insert((e[2].parse()?, e[3].parse()?));
    }
    ensure!(
        audit.contains_key("series requests"),
        "no series requests in the combined access log"
    );
    audit.insert(
        "distinct seasonal episodes".to_owned(),
        episodes.values().map(BTreeSet::len).sum(),
    );
    Ok((episodes, audit))
}

enum Selection {
    Reserved,
    Pool { tvdb: u64, guides: Vec<u64> },
}

fn index(links: &Crosswalk, blocked: &HashSet<Id>) -> HashMap<String, Selection> {
    let mut series: HashMap<_, HashSet<_>> = HashMap::new();
    let mut guides: HashMap<_, Vec<_>> = HashMap::new();
    for (&id, row) in links {
        let Some(tvdb) = row.tvdb_id.filter(|v| *v > 0) else {
            continue;
        };
        if row.kind == "MOVIE" {
            continue;
        }
        for imdb in &row.imdb_id {
            series.entry(imdb).or_default().insert(tvdb);
        }
        if matches!(row.kind.as_str(), "TV" | "ONA" | "TV Short")
            && row.season.tvdb.is_some_and(|n| n > 0)
        {
            guides.entry(tvdb).or_default().push(id);
        }
    }
    let mut result = HashMap::new();
    for (imdb, choices) in series {
        if choices.len() != 1 {
            continue;
        }
        let Some(&tvdb) = choices.iter().next() else {
            continue;
        };
        let Some(pool) = guides.get_mut(&tvdb) else {
            continue;
        };
        let reserved = blocked.contains(&Id::Imdb(imdb.clone()))
            || pool.iter().any(|i| {
                blocked.contains(&Id::AniList(*i))
                    || evidence::aliases(&links[i]).any(|key| blocked.contains(&key))
            });
        pool.sort_unstable();
        let selection = if reserved {
            Selection::Reserved
        } else {
            Selection::Pool {
                tvdb,
                guides: pool.clone(),
            }
        };
        result.insert(imdb.clone(), selection);
    }
    result
}

#[derive(Deserialize)]
struct Response {
    meta: Series,
}
#[derive(Deserialize)]
struct Series {
    id: String,
    name: String,
    tvdb_id: u64,
    videos: Vec<Video>,
}
#[derive(Deserialize)]
struct Video {
    id: String,
    season: Option<u32>,
    episode: Option<u32>,
    tvdb_id: Option<u64>,
    released: Option<String>,
}

fn unique<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

fn verify<'a>(
    series: &Series,
    season: u32,
    number: u32,
    rows: &[&'a Candidate],
) -> Result<Option<(&'a str, Case)>> {
    let video_id = format!("{}:{season}:{number}", series.id);
    let Some(video) = unique(series.videos.iter().filter(|v| v.id == video_id)) else {
        return Ok(None);
    };
    let position = (Some(season), Some(number));
    if (video.season, video.episode) != position {
        return Ok(None);
    }
    let (Some(id), Some(released)) = (
        video.tvdb_id.filter(|id| *id > 0),
        video.released.as_deref().filter(|s| !s.is_empty()),
    ) else {
        return Ok(None);
    };
    let by_id = unique(rows.iter().copied().filter(|r| r.tvdb_id == Some(id)));
    let by_position = unique(
        rows.iter()
            .copied()
            .filter(|r| (r.season, r.episode) == position),
    );
    let Some(target) = by_id else { return Ok(None) };
    if by_position.is_none_or(|p| p.id != target.id) {
        return Ok(None);
    }
    let day = DateTime::parse_from_rfc3339(released)?
        .with_timezone(&Utc)
        .date_naive();
    let mut tags = vec![if target.number == number {
        "same-number"
    } else {
        "number-offset"
    }];
    match target.air_date {
        None => tags.push("missing-date"),
        Some(date) if date != day => tags.push("date-shift"),
        _ => {}
    }
    let id = episodes::key(&format!("observed-episode-{video_id}"));
    let episode = Request {
        show: &series.name,
        season,
        number,
        air_date: day,
    };
    let reason = "The TVDB episode ID and seasonal position in Cinemeta each identify the same unique AniZip entry.";
    let case = Case::new(
        id,
        Mapping {
            episode,
            candidates: rows,
        },
        Judgment {
            outcome: Outcome::Decision {
                expected: "pick",
                acceptable: vec![&target.id],
            },
            group: &series.name,
            tags,
            reason,
            related: None,
        },
    )?;
    Ok(Some((&target.id, case)))
}

fn write(
    episodes: Episodes,
    mut audit: Audit,
    lookup: &HashMap<String, Selection>,
    mut cache: Cache<'_>,
    output: &Path,
) -> Result<usize> {
    let mut pack = Pack::new("mapping", "development");
    pack.credit = Some(CREDIT);
    pack.private = true;
    let mut used = HashSet::new();
    for (imdb, requested) in episodes {
        let (tvdb, pool) = match lookup.get(&imdb) {
            None => {
                *audit
                    .entry("episodes without a unique series".into())
                    .or_default() += requested.len();
                continue;
            }
            Some(Selection::Reserved) => {
                *audit
                    .entry("episodes reserved for evaluation".into())
                    .or_default() += requested.len();
                continue;
            }
            Some(Selection::Pool { tvdb, guides }) => (*tvdb, guides),
        };
        let data: Response = cache.json(
            &format!("cinemeta-{imdb}"),
            &format!("https://v3-cinemeta.strem.io/meta/series/{imdb}.json"),
        )?;
        ensure!(
            data.meta.id == imdb && data.meta.tvdb_id == tvdb,
            "Cinemeta series conflicts with crosswalk"
        );
        let guides = pool
            .iter()
            .map(|id| Guide::load(&mut cache, *id))
            .collect::<Result<Vec<_>>>()?;
        let mut rows = vec![];
        for guide in &guides {
            if guide.episodes.is_empty() {
                continue;
            }
            ensure!(
                guide.tvdb == Some(tvdb),
                "guide belongs to a different series"
            );
            rows.extend(guide.episodes.values());
        }
        episodes::order(&mut rows)?;
        for (season, n) in requested {
            match verify(&data.meta, season, n, &rows)? {
                None => count(&mut audit, "unverified episodes"),
                Some((id, _)) if !used.insert(id.to_owned()) => {
                    count(&mut audit, "duplicate episode aliases")
                }
                Some((_, case)) => pack.cases.push(case),
            }
        }
    }
    let count = pack.cases.len();
    ensure!(count > 0, "no independently verified requests");
    pack.write(output)?;
    cache.save(output)?;
    audit.insert("verified episodes".into(), count);
    pack::pretty(&output.join("audit.json"), &audit)?;
    Ok(count)
}

pub(crate) fn build(
    database: &Path,
    mapping: &Path,
    cache: &Path,
    output: &Path,
    journal: &Path,
    fetch: bool,
) -> Result<()> {
    let (episodes, audit) = select(BufReader::new(File::open(journal)?), io::stdin().lock())?;
    let links = catalog::crosswalk(mapping)?;
    let blocked = evidence::reserved(&Database::read(database)?, &links)?;
    let lookup = index(&links, &blocked);
    let verified = write(episodes, audit, &lookup, Cache::new(cache, fetch)?, output)?;
    println!("Verified episodes {verified}");
    Ok(())
}

#[cfg(test)]
mod tests;
