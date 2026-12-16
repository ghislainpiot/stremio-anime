use anime_benchmark::{File, Input, RequestHeader, Row, Target, Task, Title};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{BufRead, Write},
    path::Path,
    sync::Arc,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manifest {
    pub schema_version: u32,
    pub name: String,
    pub revision: u32,
    pub task: Task,
    pub split: String,
    pub cases: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribution: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog: Option<String>,
    pub sha256: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Judgment {
    pub id: String,
    pub group: String,
    pub tags: Vec<String>,
    pub reason: String,
    #[serde(flatten)]
    pub truth: Truth,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum Truth {
    Search {
        acceptable: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        related: Vec<String>,
    },
    Decision {
        expected: Verdict,
        acceptable: Vec<String>,
    },
    Grouping {
        groups: Vec<Vec<String>>,
    },
    Ranking {
        tiers: Vec<Vec<String>>,
        forbidden: Vec<String>,
    },
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Verdict {
    Pick,
    NoMatch,
    Uncertain,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    id: String,
    files: Arc<[File]>,
}

#[derive(Serialize)]
pub(crate) struct Case {
    pub input: Row<Input>,
    pub expected: Judgment,
    #[serde(skip)]
    pub allowed: Arc<HashSet<String>>,
}

pub(crate) struct Dataset {
    pub manifest: Manifest,
    pub header: RequestHeader,
    pub cases: Vec<Case>,
}

// Development examples and historical controls can share evidence. New
// evaluation sets must keep all views of the same work together.
#[derive(Default)]
pub(crate) struct Splits {
    owners: HashMap<(&'static str, String), String>,
}

impl Splits {
    pub(crate) fn register(&mut self, pack: &Dataset) -> Result<()> {
        let split = match pack.manifest.split.as_str() {
            "regression" => "development",
            name => name,
        };
        let mut check = |kind, id: &str| -> Result<()> {
            let owner = self
                .owners
                .entry((kind, id.to_owned()))
                .or_insert_with(|| split.to_owned());
            ensure!(
                owner == split,
                "{kind} {id:?} occurs in both {owner} and {split}"
            );
            Ok(())
        };
        for case in &pack.cases {
            check("franchise", &case.expected.group)?;
            check("case", &case.input.id)?;
            match &case.input.data {
                Input::Search { query, .. } => {
                    check("query", &query.to_lowercase())?;
                    // Only judged pages have to be disjoint. The catalog is shared.
                    if let Truth::Search {
                        acceptable,
                        related,
                    } = &case.expected.truth
                    {
                        for id in acceptable.iter().chain(related) {
                            check("judged page", id)?;
                        }
                    }
                }
                Input::Files { inventory, .. } => check("inventory", inventory)?,
                Input::Grouping { entries } => {
                    for entry in entries {
                        check("entry", &entry.id)?;
                    }
                }
                Input::Mapping { candidates, .. } => {
                    for candidate in candidates {
                        check("episode", &candidate.id)?;
                    }
                }
                Input::Ranking { releases, .. } => {
                    for release in releases {
                        check("release file", &release.id)?;
                    }
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn object<T: DeserializeOwned>(line: &str) -> Result<T> {
    // Serde can otherwise decode a struct from a positional array.
    ensure!(line.trim_start().starts_with('{'), "expected a JSON object");
    Ok(serde_json::from_str(line)?)
}

pub(crate) fn lines<T: DeserializeOwned>(
    reader: impl BufRead,
    offset: usize,
) -> impl Iterator<Item = Result<T>> {
    reader.lines().enumerate().map(move |(i, line)| {
        object(&line?).with_context(|| format!("invalid JSON record on line {}", i + 1 + offset))
    })
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(bytes))
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).with_context(|| format!("cannot read {}", path.display()))
}

impl Manifest {
    fn read_asset(&self, dir: &Path, name: &str) -> Result<Vec<u8>> {
        if let ("catalog.jsonl", Some(sibling)) = (name, &self.catalog) {
            ensure!(
                !sibling.is_empty()
                    && sibling
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
                "catalog must name a sibling pack"
            );
            return read(&dir.join("..").join(sibling).join(name));
        }
        read(&dir.join(name))
    }

    /// Check the proposed revision in memory before printing it for review.
    pub(crate) fn refresh(dir: &Path) -> Result<String> {
        let mut manifest: Self = object(str::from_utf8(&read(&dir.join("manifest.json"))?)?)?;
        let mut names = vec!["inputs.jsonl", "judgments.jsonl"];
        match manifest.task {
            Task::Search => names.push("catalog.jsonl"),
            Task::Files => names.push("inventories.jsonl"),
            _ => (),
        }
        manifest.sha256.clear();
        for name in names {
            let bytes = manifest.read_asset(dir, name)?;
            if name == "inputs.jsonl" {
                manifest.cases = str::from_utf8(&bytes)?.lines().count();
            }
            manifest.sha256.insert(name.into(), sha256(&bytes));
        }
        manifest.revision = manifest
            .revision
            .checked_add(1)
            .context("revision overflow")?;
        let proposed = serde_json::to_string_pretty(&manifest)?;
        Dataset::parse(dir, proposed.as_bytes())?;
        Ok(proposed)
    }

    fn rows<T: DeserializeOwned>(&self, dir: &Path, name: &str) -> Result<Vec<T>> {
        let bytes = self.read_asset(dir, name)?;
        ensure!(
            self.sha256.get(name) == Some(&sha256(&bytes)),
            "{name} does not match its SHA-256 in manifest.json"
        );
        lines(&bytes[..], 0)
            .collect::<Result<_>>()
            .with_context(|| name.to_owned())
    }
}

fn unique<'a>(ids: impl IntoIterator<Item = &'a str>) -> Result<HashSet<&'a str>> {
    let mut seen = HashSet::new();
    for id in ids {
        ensure!(!id.trim().is_empty(), "empty ID");
        ensure!(seen.insert(id), "duplicate ID {id:?}");
    }
    Ok(seen)
}

pub(crate) fn subset<'a>(
    ids: impl IntoIterator<Item = &'a String>,
    allowed: &HashSet<String>,
) -> Result<()> {
    for id in unique(ids.into_iter().map(String::as_str))? {
        ensure!(allowed.contains(id), "unknown or ineligible ID {id:?}");
    }
    Ok(())
}

fn valid_titles(titles: &[Title]) -> Result<()> {
    unique(titles.iter().map(|t| t.id.as_str()))?;
    ensure!(!titles.is_empty(), "empty catalog");
    for title in titles {
        ensure!(
            !title.titles.is_empty()
                && title.titles.iter().all(|s| !s.trim().is_empty())
                && title
                    .media_type
                    .as_ref()
                    .is_none_or(|s| !s.trim().is_empty()),
            "empty title or type in {}",
            title.id
        );
    }
    Ok(())
}

impl Dataset {
    pub(crate) fn open(dir: &Path) -> Result<Self> {
        Self::parse(dir, &read(&dir.join("manifest.json"))?)
    }

    fn parse(dir: &Path, bytes: &[u8]) -> Result<Self> {
        let manifest: Manifest = object(str::from_utf8(bytes)?).context("invalid manifest.json")?;
        ensure!(manifest.schema_version == 1, "unsupported schema version");
        ensure!(
            manifest.task == Task::Search || manifest.catalog.is_none(),
            "only search can share a catalog"
        );
        ensure!(
            !manifest.name.trim().is_empty()
                && !manifest.split.trim().is_empty()
                && manifest.revision > 0
                && manifest.cases > 0,
            "missing name, split, revision or cases"
        );
        let mut header = RequestHeader {
            task: manifest.task,
            limit: manifest.limit,
            fingerprint: sha256(bytes),
            attribution: manifest.attribution.clone(),
            catalog: Vec::new(),
        };
        let mut inventories = HashMap::new();
        let assets = match manifest.task {
            Task::Search => {
                header.catalog = manifest.rows(dir, "catalog.jsonl")?;
                valid_titles(&header.catalog)?;
                3
            }
            Task::Files => {
                for item in manifest.rows::<Inventory>(dir, "inventories.jsonl")? {
                    ensure!(
                        !item.id.trim().is_empty() && !item.files.is_empty(),
                        "empty inventory"
                    );
                    unique(item.files.iter().map(|f| f.id.as_str()))?;
                    ensure!(
                        item.files.iter().all(|f| !f.path.trim().is_empty()),
                        "empty file path"
                    );
                    ensure!(
                        inventories.insert(item.id, item.files).is_none(),
                        "duplicate inventory"
                    );
                }
                3
            }
            Task::Grouping | Task::Mapping | Task::Ranking => 2,
        };
        ensure!(
            manifest.sha256.len() == assets,
            "incorrect manifest asset list"
        );
        ensure!(
            match manifest.task {
                Task::Search => manifest.limit.is_some_and(|v| v >= 3),
                _ => manifest.limit.is_none(),
            },
            "only search requires a result limit of at least three"
        );
        let inputs: Vec<Row<Input>> = manifest.rows(dir, "inputs.jsonl")?;
        let judgments: Vec<Judgment> = manifest.rows(dir, "judgments.jsonl")?;
        ensure!(
            inputs.len() == manifest.cases && judgments.len() == manifest.cases,
            "case count mismatch"
        );
        unique(inputs.iter().map(|r| r.id.as_str()))?;
        unique(judgments.iter().map(|r| r.id.as_str()))?;
        let mut by_id: HashMap<_, _> = judgments.into_iter().map(|j| (j.id.clone(), j)).collect();
        let mut cases = Vec::with_capacity(inputs.len());
        // A full catalog can be much larger than the set of judgments.
        let mut catalogs: HashMap<Option<String>, Arc<HashSet<String>>> = HashMap::new();
        for mut input in inputs {
            let expected = by_id
                .remove(&input.id)
                .with_context(|| format!("missing judgment for {}", input.id))?;
            let allowed = match &mut input.data {
                Input::Search { media_type, .. } => catalogs
                    .entry(media_type.clone())
                    .or_insert_with(|| {
                        Arc::new(
                            header
                                .catalog
                                .iter()
                                .filter(|t| media_type.is_none() || t.media_type == *media_type)
                                .map(|t| t.id.clone())
                                .collect(),
                        )
                    })
                    .clone(),
                Input::Files {
                    inventory, files, ..
                } => {
                    ensure!(files.is_empty(), "unexpected inline files for {}", input.id);
                    *files = inventories
                        .get(inventory)
                        .with_context(|| format!("unknown inventory {inventory}"))?
                        .clone();
                    Arc::new(files.iter().map(|f| f.id.clone()).collect())
                }
                Input::Grouping { entries } => {
                    Arc::new(entries.iter().map(|e| e.id.clone()).collect())
                }
                Input::Mapping { candidates, .. } => {
                    Arc::new(candidates.iter().map(|c| c.id.clone()).collect())
                }
                Input::Ranking { releases, .. } => {
                    Arc::new(releases.iter().map(|r| r.id.clone()).collect())
                }
            };
            let case = Case {
                input,
                expected,
                allowed,
            };
            case.check(header.task)
                .with_context(|| format!("case {}", case.input.id))?;
            cases.push(case);
        }
        Ok(Self {
            manifest,
            header,
            cases,
        })
    }

    pub(crate) fn export(&self, mut writer: impl Write) -> Result<()> {
        serde_json::to_writer(&mut writer, &self.header)?;
        writeln!(writer)?;
        for case in &self.cases {
            serde_json::to_writer(&mut writer, &case.input)?;
            writeln!(writer)?;
        }
        writer.flush()?;
        Ok(())
    }
}

impl Case {
    fn check(&self, task: Task) -> Result<()> {
        let j = &self.expected;
        ensure!(
            !j.group.trim().is_empty() && !j.reason.trim().is_empty(),
            "missing group or reason"
        );
        unique(j.tags.iter().map(String::as_str))?;
        let allowed = &self.allowed;
        if let Truth::Decision {
            expected,
            acceptable,
        } = &j.truth
        {
            ensure!(
                (*expected == Verdict::Pick) != acceptable.is_empty(),
                "pick requires acceptable IDs and abstention forbids them"
            );
            subset(acceptable, allowed)?;
        }
        match (task, &self.input.data, &j.truth) {
            (
                Task::Search,
                Input::Search { query, media_type },
                Truth::Search {
                    acceptable,
                    related,
                },
            ) => {
                ensure!(
                    !query.trim().is_empty()
                        && media_type.as_ref().is_none_or(|s| !s.trim().is_empty()),
                    "empty query or type"
                );
                ensure!(
                    !acceptable.is_empty() || related.is_empty(),
                    "an absent work cannot have permitted alternatives"
                );
                subset(acceptable.iter().chain(related), allowed)
            }
            (Task::Files, Input::Files { target, .. }, Truth::Decision { .. }) => {
                if let Target::Path { path } = target {
                    ensure!(!path.trim().is_empty(), "empty path");
                }
                Ok(())
            }
            (
                Task::Mapping,
                Input::Mapping {
                    episode,
                    candidates,
                },
                Truth::Decision { .. },
            ) => {
                ensure!(
                    !episode.show.trim().is_empty() && !episode.air_date.trim().is_empty(),
                    "missing episode information"
                );
                ensure!(
                    candidates.len() == allowed.len()
                        && candidates.iter().all(|c| !c.id.trim().is_empty()
                            && !c.show.trim().is_empty()
                            && c.air_date
                                .as_ref()
                                .is_none_or(|date| !date.trim().is_empty())),
                    "invalid or duplicate candidate"
                );
                Ok(())
            }
            (
                Task::Ranking,
                Input::Ranking { policy, releases },
                Truth::Ranking { tiers, forbidden },
            ) => {
                ensure!(
                    releases.len() == allowed.len()
                        && releases.iter().all(|r| !r.id.trim().is_empty()),
                    "invalid or duplicate release"
                );
                ensure!(
                    policy.audio.as_ref().is_none_or(|s| !s.trim().is_empty()),
                    "empty audio requirement"
                );
                for audio in releases.iter().filter_map(|r| r.audio.as_ref()) {
                    unique(audio.iter().map(String::as_str))?;
                }
                ensure!(
                    tiers.iter().all(|tier| !tier.is_empty())
                        && tiers.iter().flatten().count() + forbidden.len() == releases.len(),
                    "tiers and exclusions must partition the releases"
                );
                subset(tiers.iter().flatten().chain(forbidden), allowed)
            }
            (Task::Grouping, Input::Grouping { entries }, Truth::Grouping { groups }) => {
                ensure!(
                    entries.len() == allowed.len() && !entries.is_empty(),
                    "empty or duplicate group entries"
                );
                ensure!(
                    entries.iter().all(|e| !e.id.trim().is_empty()
                        && !e.title.trim().is_empty()
                        && !e.format.trim().is_empty()
                        && e.year > 0),
                    "invalid group entry"
                );
                ensure!(
                    groups.iter().all(|g| !g.is_empty())
                        && groups.iter().flatten().count() == entries.len(),
                    "expected groups must partition all entries"
                );
                for e in entries {
                    ensure!(
                        e.relations.iter().all(|r| allowed.contains(r.id.as_str())
                            && r.id != e.id
                            && !r.kind.trim().is_empty()),
                        "invalid relation"
                    );
                }
                subset(groups.iter().flatten(), allowed)
            }
            _ => bail!("input or judgment has the wrong task"),
        }
    }
}
