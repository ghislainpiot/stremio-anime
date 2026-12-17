//! One deterministic writer for all packs. Field order is part of every digest.
use anime_benchmark::{Row, Title};
use anyhow::{Context, Result, ensure};
use caseless::Caseless;
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, path::Path};
use unicode_normalization::UnicodeNormalization;

pub(crate) fn sha(data: impl AsRef<[u8]>) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(data))
}

pub(crate) fn key(text: &str) -> String {
    sha(text)[..14].to_owned()
}

pub(crate) fn file_key(fields: &[&str]) -> String {
    sha(fields.join("\0"))[..16].to_owned()
}

pub(crate) fn normalize(text: &str) -> String {
    text.nfkc()
        .default_case_fold()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

pub(crate) fn read(path: impl AsRef<Path>) -> Result<Vec<u8>> {
    let path = path.as_ref();
    fs::read(path).with_context(|| format!("read {}", path.display()))
}

pub(crate) fn pinned(path: impl AsRef<Path>, expected: &str) -> Result<Vec<u8>> {
    let bytes = read(&path)?;
    ensure!(
        sha(&bytes) == expected,
        "{} changed after review",
        path.as_ref().display()
    );
    Ok(bytes)
}

pub(crate) fn load<T: DeserializeOwned>(path: impl AsRef<Path>) -> Result<T> {
    serde_json::from_slice(&read(&path)?).with_context(|| path.as_ref().display().to_string())
}

pub(crate) fn rows<T: DeserializeOwned>(path: impl AsRef<Path>) -> Result<Vec<T>> {
    let path = path.as_ref();
    let bytes = read(path)?;
    str::from_utf8(&bytes)?
        .lines()
        .enumerate()
        .map(|(i, s)| {
            serde_json::from_str(s).with_context(|| format!("{} line {}", path.display(), i + 1))
        })
        .collect()
}

pub(crate) fn table<const N: usize>(
    path: impl AsRef<Path>,
    header: [&str; N],
) -> Result<Vec<[String; N]>> {
    let path = path.as_ref();
    let bytes = read(path)?;
    let mut lines = str::from_utf8(&bytes)?.lines();
    ensure!(
        lines.next() == Some(header.join("\t").as_str()),
        "invalid header in {}",
        path.display()
    );
    lines
        .enumerate()
        .map(|(i, s)| {
            s.split('\t')
                .map(str::to_owned)
                .collect::<Vec<_>>()
                .try_into()
                .map_err(|_| {
                    anyhow::anyhow!("{} line {}: expected {N} columns", path.display(), i + 2)
                })
        })
        .collect()
}

pub(crate) fn pretty(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    fs::write(path, bytes)?;
    Ok(())
}

pub(crate) fn new_dir(dir: &Path) -> Result<()> {
    if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(dir)
        .with_context(|| format!("create a new directory at {}", dir.display()))
}

// Serialize structs in schema order, independently of the JSON map implementation.
#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Outcome<'a> {
    Search {
        acceptable: &'a [String],
    },
    Groups {
        groups: Vec<Vec<&'a String>>,
    },
    Decision {
        expected: &'static str,
        acceptable: Vec<&'a String>,
    },
    Ranking {
        tiers: Vec<BTreeSet<&'a str>>,
        forbidden: BTreeSet<&'a String>,
    },
}

#[derive(Serialize)]
pub(crate) struct Judgment<'a, Tags> {
    #[serde(flatten)]
    pub outcome: Outcome<'a>,
    pub group: &'a str,
    pub tags: Tags,
    pub reason: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related: Option<Vec<&'a String>>,
}

pub(crate) struct Case {
    id: String,
    input: Vec<u8>,
    label: Vec<u8>,
}

impl Case {
    pub(crate) fn new(
        id: String,
        input: impl Serialize,
        judgment: Judgment<'_, impl Serialize>,
    ) -> Result<Self> {
        let input = serde_json::to_vec(&Row {
            id: id.clone(),
            data: input,
        })?;
        let label = serde_json::to_vec(&Row {
            id: id.clone(),
            data: judgment,
        })?;
        Ok(Self { id, input, label })
    }
}

pub(crate) enum Catalog {
    Shared,
    Inline(Vec<Title>),
}

#[derive(Serialize)]
struct Manifest<'a> {
    schema_version: u8,
    task: &'a str,
    revision: u32,
    split: &'a str,
    name: &'a str,
    cases: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    attribution: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    private: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    limit: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    catalog: Option<&'a str>,
    sha256: Hashes,
}

#[derive(Serialize)]
struct Hashes {
    #[serde(rename = "catalog.jsonl", skip_serializing_if = "Option::is_none")]
    catalog: Option<String>,
    #[serde(rename = "inventories.jsonl", skip_serializing_if = "Option::is_none")]
    inventories: Option<String>,
    #[serde(rename = "inputs.jsonl")]
    inputs: String,
    #[serde(rename = "judgments.jsonl")]
    judgments: String,
}

pub(crate) struct Pack {
    task: &'static str,
    split: &'static str,
    pub revision: u32,
    pub credit: Option<&'static str>,
    pub private: bool,
    pub catalog: Option<Catalog>,
    pub inventories: Option<Vec<u8>>,
    pub cases: Vec<Case>,
}

pub(crate) fn lines(rows: impl IntoIterator<Item = impl Serialize>) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    for row in rows {
        serde_json::to_writer(&mut bytes, &row)?;
        bytes.push(b'\n');
    }
    Ok(bytes)
}

impl Pack {
    pub(crate) fn new(task: &'static str, split: &'static str) -> Self {
        Self {
            task,
            split,
            revision: 1,
            credit: None,
            private: false,
            catalog: None,
            inventories: None,
            cases: vec![],
        }
    }

    pub(crate) fn write(mut self, dir: &Path) -> Result<()> {
        ensure!(!self.cases.is_empty(), "empty pack for {}", dir.display());
        self.cases.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        let (mut inputs, mut judgments) = (Vec::new(), Vec::new());
        let mut previous = None;
        for case in &self.cases {
            ensure!(previous != Some(&case.id), "duplicate case {}", case.id);
            previous = Some(&case.id);
            inputs.extend_from_slice(&case.input);
            inputs.push(b'\n');
            judgments.extend_from_slice(&case.label);
            judgments.push(b'\n');
        }
        let name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .context("missing pack name")?;
        new_dir(dir)?;
        let write = |file: &str, data: &[u8]| -> Result<String> {
            fs::write(dir.join(file), data)?;
            Ok(sha(data))
        };
        let limit = self.catalog.as_ref().map(|_| 50);
        let (catalog, digest) = match self.catalog {
            Some(Catalog::Shared) => (
                Some("search"),
                Some(sha(read("benchmarks/search/catalog.jsonl")?)),
            ),
            Some(Catalog::Inline(rows)) => (None, Some(write("catalog.jsonl", &lines(rows)?)?)),
            None => (None, None),
        };
        let sha256 = Hashes {
            catalog: digest,
            inventories: self
                .inventories
                .as_deref()
                .map(|data| write("inventories.jsonl", data))
                .transpose()?,
            inputs: write("inputs.jsonl", &inputs)?,
            judgments: write("judgments.jsonl", &judgments)?,
        };
        let manifest = Manifest {
            schema_version: 1,
            task: self.task,
            revision: self.revision,
            split: self.split,
            name,
            cases: self.cases.len(),
            attribution: self.credit,
            private: self.private.then_some(true),
            limit,
            catalog,
            sha256,
        };
        pretty(&dir.join("manifest.json"), &manifest)
    }
}
