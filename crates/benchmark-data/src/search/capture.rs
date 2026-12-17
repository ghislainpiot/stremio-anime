use crate::{
    fetch::Http,
    pack::{self, sha},
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use regex::Regex;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::{BufWriter, Write},
    path::{Component, Path},
    time::SystemTime,
};

#[derive(Deserialize)]
pub(super) struct Request {
    pub file: String,
    url: String,
    post: Option<Value>,
    pub sha256: String,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Edition {
    pub group: String,
    pub slug: String,
    sid: u64,
    pub observed_utc: String,
    sha256: String,
    episodes: usize,
    batches: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub named: Vec<String>,
}

pub(super) fn requests() -> Result<Vec<Request>> {
    let items = pack::rows::<Request>("benchmarks/catalogue/search-sources.jsonl")?;
    for r in &items {
        ensure!(
            matches!(
                Path::new(&r.file)
                    .components()
                    .collect::<Vec<_>>()
                    .as_slice(),
                [Component::Normal(_)]
            ),
            "invalid capture path"
        );
        ensure!(
            matches!(
                Url::parse(&r.url)?.host_str(),
                Some("github.com" | "subsplease.org" | "graphql.anilist.co")
            ),
            "unexpected search source"
        );
    }
    Ok(items)
}

pub(crate) fn capture(directory: &Path) -> Result<()> {
    pack::new_dir(directory)?;
    let http = Http::catalog()?;
    for item in requests()? {
        let raw = http.download(&item.url, item.post.as_ref())?;
        fs::write(directory.join(&item.file), &raw)?;
        if sha(&raw) != item.sha256 {
            eprintln!("{} changed after review", item.file);
        }
    }
    let numbered = Regex::new(r" - [0-9.]+(v[0-9]+)?$")?;
    let mut out = BufWriter::new(fs::File::create(directory.join("editions.jsonl"))?);
    for item in pack::rows::<Edition>("benchmarks/catalogue/editions.jsonl")? {
        let sid = item.sid;
        let raw = http.download(
            &format!("https://subsplease.org/api/?f=show&tz=UTC&sid={sid}"),
            None,
        )?;
        let releases: Value = serde_json::from_slice(&raw)?;
        let episodes = releases["episode"]
            .as_object()
            .context("missing episodes")?;
        let batches = releases["batch"]
            .as_object()
            .map_or_else(
                || releases["batch"].as_array().map(Vec::len),
                |m| Some(m.len()),
            )
            .context("missing batches")?;
        let mut named: Vec<_> = episodes
            .keys()
            .filter(|s| !numbered.is_match(s))
            .cloned()
            .collect();
        named.sort_unstable();
        let entry = Edition {
            observed_utc: DateTime::<Utc>::from(SystemTime::now())
                .to_rfc3339_opts(SecondsFormat::Secs, true),
            sha256: sha(&raw),
            episodes: episodes.len(),
            batches,
            named,
            ..item
        };
        if entry.sha256 != item.sha256 {
            eprintln!("check releases on {}", entry.slug);
        }
        serde_json::to_writer(&mut out, &entry)?;
        writeln!(out)?;
    }
    out.flush()?;
    Ok(())
}
