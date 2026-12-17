pub(crate) mod capture;
pub(crate) mod ranking;

use crate::{
    Split,
    pack::{self, Case, Judgment, Outcome, Pack, file_key},
};
use anime_benchmark::{File, Target};
use anyhow::{Context, Result, ensure};
use caseless::Caseless;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    num::NonZeroU32,
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    release: u64,
    group: String,
    #[serde(default)]
    tags: String,
    requests: Vec<Request>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Episodes {
        season: Option<u32>,
        numbers: Vec<u32>,
        markers: Vec<String>,
        reason: String,
        #[serde(default)]
        tags: String,
        source: Option<u64>,
    },
    Titles {
        numbers: Vec<u32>,
        label: Option<String>,
    },
    Path {
        marker: String,
        #[serde(default)]
        basename: bool,
        source: Option<u64>,
    },
}

#[derive(Deserialize, Serialize)]
struct Inventory {
    id: String,
    files: Vec<File>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Origin {
    inventory: String,
    release: u64,
    detail_date: NaiveDate,
    mal: u64,
    anidb: u64,
    anilist: u64,
    reported: usize,
    detail_sha256: String,
    metadata_sha256: String,
    guide_sha256: String,
}

#[derive(Deserialize, Serialize)]
struct Capture {
    inventory: Inventory,
    source: Origin,
    #[serde(default)]
    titles: BTreeMap<u32, String>,
}

#[derive(Deserialize, Serialize)]
struct ReviewedSource {
    #[serde(flatten)]
    origin: Origin,
    group: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    titles: BTreeMap<u32, String>,
}

#[derive(Deserialize, Serialize)]
struct Evidence {
    inventories: Vec<ReviewedSource>,
}

fn captures(frozen: &Path, extra: Option<&Path>) -> Result<HashMap<u64, Capture>> {
    let mut all = HashMap::new();
    if frozen.exists() {
        let evidence: Evidence = pack::load(frozen.join("sources.json"))?;
        let mut inventories: HashMap<_, _> =
            pack::rows::<Inventory>(frozen.join("inventories.jsonl"))?
                .into_iter()
                .map(|inv| (inv.id.clone(), inv))
                .collect();
        for row in evidence.inventories {
            let source = row.origin;
            let release = source.release;
            let inventory = inventories
                .remove(&source.inventory)
                .context("missing batch")?;
            ensure!(
                all.insert(
                    release,
                    Capture {
                        inventory,
                        source,
                        titles: row.titles,
                    }
                )
                .is_none(),
                "duplicate release {release}"
            );
        }
        ensure!(inventories.is_empty(), "missing source record");
    }
    if let Some(path) = extra {
        for capture in pack::rows::<Capture>(path)? {
            all.insert(capture.source.release, capture);
        }
    }
    Ok(all)
}

fn expand(pattern: &str, n: u32) -> String {
    pattern
        .replace("{n:02}", &format!("{n:02}"))
        .replace("{n}", &n.to_string())
}

fn video(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "mkv" | "mp4" | "avi" | "m4v" | "webm" | "ts"
            )
        })
}

impl Inventory {
    fn verify(&self, release: u64) -> Result<()> {
        ensure!(
            self.id == file_key(&["inventory", &release.to_string()]),
            "wrong batch ID"
        );
        let mut paths = HashSet::new();
        for f in &self.files {
            ensure!(
                paths.insert(&f.path) && f.id == file_key(&[&self.id, &f.path]),
                "duplicate or invalid file"
            );
        }
        Ok(())
    }

    fn one(&self, snippet: &str) -> Result<&File> {
        let mut matches = self.files.iter().filter(|f| f.path.contains(snippet));
        let file = matches
            .next()
            .with_context(|| format!("no file containing {snippet:?}"))?;
        ensure!(
            matches.next().is_none(),
            "multiple files containing {snippet:?}"
        );
        Ok(file)
    }
}

struct Batch<'a> {
    review: &'a Review,
    capture: &'a Capture,
    sources: &'a HashMap<u64, Capture>,
    groups: &'a BTreeMap<u64, &'a str>,
}

#[derive(Serialize)]
struct Selection<'a> {
    inventory: &'a str,
    target: Target,
}

impl Batch<'_> {
    fn origin(&self, source: Option<u64>) -> Result<&Inventory> {
        match source {
            None => Ok(&self.capture.inventory),
            Some(id) => {
                ensure!(
                    self.groups.get(&id) == Some(&self.review.group.as_str()),
                    "wrong witness franchise for {id}"
                );
                Ok(&self
                    .sources
                    .get(&id)
                    .context("missing witness batch")?
                    .inventory)
            }
        }
    }

    fn case(&self, target: Target, witnesses: &[&File], reason: &str, tags: &str) -> Result<Case> {
        let mut seen = HashSet::new();
        ensure!(
            witnesses
                .iter()
                .all(|f| video(&f.path) && seen.insert(&f.id)),
            "invalid video witnesses"
        );
        let mut canonical = serde_json::to_value(&target)?;
        canonical.sort_all_objects();
        let inv = &self.capture.inventory.id;
        let id = file_key(&[inv, &canonical.to_string()]);
        let (verdict, acceptable) = match witnesses {
            [] => ("no_match", vec![]),
            [file] => ("pick", vec![&file.id]),
            _ => ("uncertain", vec![]),
        };
        let tags: BTreeSet<_> = self
            .review
            .tags
            .split_whitespace()
            .chain(tags.split_whitespace())
            .chain(["verified"])
            .collect();
        Case::new(
            id,
            Selection {
                inventory: inv,
                target,
            },
            Judgment {
                outcome: Outcome::Decision {
                    expected: verdict,
                    acceptable,
                },
                group: &self.review.group,
                tags,
                reason,
                related: None,
            },
        )
    }

    fn path(&self, marker: &str, basename: bool, source: Option<u64>) -> Result<Case> {
        let original = self.origin(source)?.one(marker)?;
        let name = capture::filename(&original.path)?;
        let mut matches: Vec<_> = self
            .capture
            .inventory
            .files
            .iter()
            .filter(|f| video(&f.path) && Path::new(&f.path).file_name().is_some_and(|s| s == name))
            .collect();
        let mut tags = String::from(if basename {
            "path basename"
        } else {
            "path full-path"
        });
        let reason = if let Some(other) = source {
            ensure!(
                matches.is_empty() && video(&original.path),
                "bad external witness"
            );
            tags.push_str(" other-release");
            format!("Release {other} has this video. Its basename is absent here.")
        } else if !video(&original.path) {
            ensure!(matches.is_empty(), "sidecar matches a video");
            tags.push_str(" non-video");
            "The requested path names a non-video file in this inventory.".to_owned()
        } else if matches.len() > 1 {
            tags.push_str(" duplicate-basename");
            let detail = if basename {
                "The request omits the folder."
            } else {
                "The folder identifies one video."
            };
            format!("{} videos share this basename. {detail}", matches.len())
        } else {
            "Only one video in this batch has this basename.".to_owned()
        };
        if !basename {
            matches.retain(|f| f.path == original.path);
        }
        let target = if basename { name } else { &original.path };
        self.case(
            Target::Path {
                path: target.to_owned(),
            },
            &matches,
            &reason,
            &tags,
        )
    }

    fn cases(&self, output: &mut Vec<Case>) -> Result<ReviewedSource> {
        let inventory = &self.capture.inventory;
        inventory.verify(self.review.release)?;
        ensure!(
            self.capture.source.inventory == inventory.id,
            "inventory ID mismatch"
        );
        let mut evidence = ReviewedSource {
            origin: self.capture.source.clone(),
            group: self.review.group.clone(),
            titles: BTreeMap::new(),
        };
        for request in &self.review.requests {
            match request {
                Request::Path {
                    marker,
                    basename,
                    source,
                } => output.push(self.path(marker, *basename, *source)?),
                Request::Episodes {
                    season,
                    numbers,
                    markers,
                    reason,
                    tags,
                    source,
                } => {
                    ensure!(
                        !numbers.is_empty() && !markers.is_empty(),
                        "missing episode evidence"
                    );
                    let batch = self.origin(*source)?;
                    for &n in numbers {
                        let mut why = expand(reason, n);
                        let mut witnesses = markers
                            .iter()
                            .map(|m| batch.one(&expand(m, n)))
                            .collect::<Result<Vec<_>>>()?;
                        if let Some(other) = source {
                            let marker = expand(&markers[0], n);
                            ensure!(
                                witnesses.len() == 1
                                    && video(&witnesses[0].path)
                                    && !inventory.files.iter().any(|f| f.path.contains(&marker)),
                                "invalid external witness"
                            );
                            witnesses.clear();
                            why.push_str(&format!(" Release {other} has episode {n}."));
                        }
                        let kind = if season.is_some() {
                            "season"
                        } else {
                            "number-only"
                        };
                        let target = Target::Episode {
                            season: season.map(TryInto::try_into).transpose()?,
                            episode: n.try_into()?,
                        };
                        output.push(self.case(
                            target,
                            &witnesses,
                            &why,
                            &format!("episode {kind} {tags}"),
                        )?);
                    }
                }
                Request::Titles { numbers, label } => {
                    let fold = |s: &str| {
                        s.chars()
                            .default_case_fold()
                            .filter(|c| c.is_alphanumeric())
                            .collect::<String>()
                    };
                    let mal = evidence.origin.mal;
                    for &n in numbers {
                        let title = self.capture.titles.get(&n).context("missing title")?;
                        let token = fold(title);
                        let mut matching = inventory.files.iter().filter(|f| {
                            Path::new(&f.path)
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .is_some_and(|s| fold(s).contains(&token))
                        });
                        let file =
                            inventory.one(&expand(label.as_deref().unwrap_or("S01E{n:02}"), n))?;
                        ensure!(
                            !token.is_empty()
                                && matching.next().is_some_and(|f| f.id == file.id)
                                && matching.next().is_none(),
                            "title mismatch at episode {n}"
                        );
                        evidence.titles.insert(n, title.clone());
                        let reason = format!(
                            "AniZip MAL {mal} lists “{title}” at episode {n}. One filename agrees."
                        );
                        output.push(self.case(
                            Target::Episode {
                                season: NonZeroU32::new(1),
                                episode: n.try_into()?,
                            },
                            &[file],
                            &reason,
                            "episode season title-check",
                        )?);
                    }
                }
            }
        }
        Ok(evidence)
    }
}

pub(crate) fn build(
    split: Split,
    extra: Option<&Path>,
    output: &Path,
    revision: u32,
) -> Result<()> {
    let split = split.name();
    let name = format!("files-{split}");
    let sources = captures(&Path::new("benchmarks").join(&name), extra)?;
    let reviews: Vec<Review> = pack::rows(format!("benchmarks/inventory/{split}.jsonl"))?;
    let groups: BTreeMap<_, _> = reviews
        .iter()
        .map(|r| (r.release, r.group.as_str()))
        .collect();
    ensure!(groups.len() == reviews.len(), "duplicate release");
    let mut pack = Pack::new("files", split);
    pack.revision = revision;
    let mut batches = BTreeMap::new();
    for review in &reviews {
        let id = review.release;
        let capture = sources
            .get(&id)
            .with_context(|| format!("no inventory for release {id}"))?;
        let batch = Batch {
            review,
            capture,
            sources: &sources,
            groups: &groups,
        };
        let before = pack.cases.len();
        let source = batch
            .cases(&mut pack.cases)
            .with_context(|| format!("release {id}"))?;
        ensure!(pack.cases.len() > before, "unused inventory {id}");
        batches.insert(&capture.inventory.id, (&capture.inventory, source));
    }
    let dest = output.join(name);
    pack.inventories = Some(pack::lines(
        batches.values().map(|(inventory, _)| inventory),
    )?);
    pack.write(&dest)?;
    pack::pretty(
        &dest.join("sources.json"),
        &Evidence {
            inventories: batches.into_values().map(|(_, source)| source).collect(),
        },
    )
}
