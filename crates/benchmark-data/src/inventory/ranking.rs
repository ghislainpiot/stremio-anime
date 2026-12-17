use super::{
    capture::{Source, filename},
    expand,
};
use crate::{
    Split,
    pack::{self, Case, Judgment, Outcome, Pack, file_key},
};
use anyhow::{Context, Result, bail, ensure};
use caseless::default_case_fold_str;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
};

#[derive(Deserialize)]
struct Batch {
    group: String,
    release: u64,
    anidb: u64,
    first: u32,
    last: u32,
    marker: String,
    detail_sha256: String,
    metadata_sha256: String,
    files: Vec<Observation>,
}

#[derive(Deserialize, PartialEq)]
struct Observation {
    episode: u32,
    path: String,
    source_file_id: Option<u64>,
    bytes: u64,
    height: Option<u32>,
    audio: Option<Vec<String>>,
}

#[derive(Serialize)]
struct Release {
    id: String,
    bytes: u64,
    height: Option<u32>,
    audio: Option<Vec<String>>,
}

#[derive(Default)]
struct Tracks {
    height: Option<u32>,
    audio: BTreeSet<String>,
}

fn tracks(text: &str) -> Result<Tracks> {
    let mut found = Tracks::default();
    let mut lines = text.lines().map(str::trim);
    while let Some(heading) = lines.next() {
        if heading.is_empty() {
            continue;
        }
        let mut fields = HashMap::new();
        for line in lines.by_ref().take_while(|line| !line.is_empty()) {
            if let Some((key, value)) = line.split_once(" : ") {
                let key = key.trim();
                if matches!(key, "Height" | "Title" | "Language") {
                    ensure!(
                        fields.insert(key, value.trim()).is_none(),
                        "duplicate track field"
                    );
                }
            }
        }
        if heading.starts_with("Video")
            && let Some(h) = fields.get("Height")
        {
            ensure!(found.height.is_none(), "multiple video tracks");
            found.height = Some(h.trim_end_matches(" pixels").replace(' ', "").parse()?);
        }
        if heading.starts_with("Audio")
            && !fields
                .get("Title")
                .is_some_and(|t| t.to_lowercase().contains("commentary"))
            && let Some(&language) = fields.get("Language")
        {
            let code = match language {
                "" | "Unknown" => continue,
                "Japanese" | "日本語" => "ja",
                "English" => "en",
                "French" => "fr",
                "German" => "de",
                "Spanish" => "es",
                "Portuguese" => "pt",
                _ => bail!("unreviewed audio language {language}"),
            };
            found.audio.insert(code.to_owned());
        }
    }
    Ok(found)
}

fn verify(spec: &Batch, source: &Source) -> Result<()> {
    let batch = source.release(spec.release, spec.anidb)?;
    ensure!(
        spec.detail_sha256 == batch.detail_sha256 && spec.metadata_sha256 == batch.metadata_sha256,
        "capture hashes changed"
    );
    let reports: HashMap<_, _> = batch
        .files
        .iter()
        .map(|f| (f.filename.as_str(), f))
        .collect();
    let mut observed = vec![];
    for n in spec.first..=spec.last {
        let marker = default_case_fold_str(&expand(&spec.marker, n));
        let mut matches = batch.sizes.iter().filter(|(path, _)| {
            let name = default_case_fold_str(filename(path).unwrap_or_default());
            name.contains(&marker)
                && [".mkv", ".avi", ".mp4", ".m4v"]
                    .iter()
                    .any(|ext| name.ends_with(ext))
        });
        let (path, bytes) = matches
            .next()
            .with_context(|| format!("missing video for {n}"))?;
        ensure!(matches.next().is_none(), "ambiguous video for {n}");
        let report = reports
            .get(path.as_str())
            .or_else(|| reports.get(path.split_once('/')?.1));
        ensure!(
            report.is_none_or(|r| r.size == *bytes),
            "file size mismatch"
        );
        let media = report
            .and_then(|r| r.info.as_ref()?.mediainfo.as_deref())
            .unwrap_or_default();
        let track = tracks(media)?;
        observed.push(Observation {
            episode: n,
            path: path.clone(),
            source_file_id: report.map(|r| r.id),
            bytes: *bytes,
            height: track.height,
            audio: (!track.audio.is_empty()).then(|| track.audio.into_iter().collect()),
        });
    }
    ensure!(observed == spec.files, "file observations changed");
    Ok(())
}

#[derive(Serialize)]
struct Policy {
    max_bytes: u64,
    prefer: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio: Option<&'static str>,
}

fn policies(n: u32, releases: &[Release]) -> [Policy; 2] {
    let mut sizes: Vec<_> = releases.iter().map(|r| r.bytes).collect();
    sizes.sort_unstable();
    // Vary the cap separately from the preferred attribute, including exact boundaries.
    let (max_bytes, prefer, audio) = match n % 5 {
        0 => (500_000_000, "resolution", Some("ja")),
        1 => (1_000_000_000, "size", Some("en")),
        2 => (sizes[sizes.len() / 2], "resolution", None),
        3 => (350_000_000, "size", None),
        _ => (1_000_000_000, "resolution", Some("en")),
    };
    [
        Policy {
            max_bytes: 2_000_000_000,
            prefer: if n % 2 == 1 { "resolution" } else { "size" },
            audio: None,
        },
        Policy {
            max_bytes,
            prefer,
            audio,
        },
    ]
}

fn decimal(value: i128) -> String {
    let mut s = value.to_string();
    for pos in (1..s.len()).rev().skip(2).step_by(3) {
        s.insert(pos, ',');
    }
    s
}

#[derive(Serialize)]
struct Ranking<'a> {
    policy: &'a Policy,
    releases: Vec<&'a Release>,
}

fn judge(group: &str, episode: u32, releases: &[Release], policy: &Policy) -> Result<Case> {
    let mut ranks = BTreeMap::<i128, BTreeSet<&str>>::new();
    let mut excluded = BTreeSet::new();
    let mut tags = BTreeSet::from([policy.prefer]);
    if policy.audio.is_some() {
        tags.insert("audio");
    }
    for r in releases {
        let tracks = r.audio.as_deref().unwrap_or_default();
        if r.height.is_none() {
            tags.insert("unknown-height");
        }
        if tracks.is_empty() {
            tags.insert("unknown-audio");
        }
        if r.bytes > policy.max_bytes {
            tags.insert("over-budget");
        }
        if r.bytes == policy.max_bytes {
            tags.insert("inclusive-cap");
        }
        if r.bytes > policy.max_bytes
            || policy
                .audio
                .is_some_and(|lang| !tracks.iter().any(|t| t == lang))
        {
            excluded.insert(&r.id);
            continue;
        }
        let metric = if policy.prefer == "size" {
            i128::from(r.bytes)
        } else {
            -i128::from(r.height.unwrap_or_default())
        };
        ranks.entry(metric).or_default().insert(&r.id);
    }
    let best = ranks.first_key_value();
    if best.is_none() {
        tags.insert("none-eligible");
    }
    if best.is_some_and(|(_, ids)| ids.len() > 1) {
        tags.insert("tie");
    }
    if ranks.len() >= 3 {
        tags.insert("ordered-alternatives");
    }
    let text = match best {
        None => "No file meets all requirements.".to_owned(),
        Some((&size, _)) if policy.prefer == "size" => {
            format!("The smallest eligible file has {} bytes.", decimal(size))
        }
        Some((&0, _)) => "All eligible heights are unknown. The eligible files tie.".to_owned(),
        Some((&height, _)) => format!(
            "The highest confirmed eligible video has {} lines.",
            -height
        ),
    };
    let mut key = json!(policy);
    key.sort_all_objects();
    let id = file_key(&[group, "1", &episode.to_string(), &key.to_string()]);
    let mut ordered: Vec<_> = releases.iter().collect();
    ordered.sort_by_cached_key(|r| file_key(&[&id, &r.id]));
    let tiers: Vec<_> = ranks.into_values().collect();
    Case::new(
        id,
        Ranking {
            policy,
            releases: ordered,
        },
        Judgment {
            outcome: Outcome::Ranking {
                tiers,
                forbidden: excluded,
            },
            group,
            tags,
            reason: &format!("S1E{episode}. {text}"),
            related: None,
        },
    )
}

pub(crate) fn build(output: &Path, source: Option<&Source>) -> Result<()> {
    for split in Split::BOTH.map(Split::name) {
        let name = format!("ranking-{split}");
        let mut episodes: BTreeMap<_, Vec<Release>> = BTreeMap::new();
        for batch in pack::rows::<Batch>(format!("benchmarks/{name}/sources.jsonl"))? {
            if let Some(src) = source {
                verify(&batch, src).with_context(|| format!("check release {}", batch.release))?;
            }
            for file in batch.files {
                let id = file_key(&[&batch.release.to_string(), &file.path]);
                episodes
                    .entry((batch.group.clone(), file.episode))
                    .or_default()
                    .push(Release {
                        id,
                        bytes: file.bytes,
                        height: file.height,
                        audio: file.audio,
                    });
            }
        }
        let mut pack = Pack::new("ranking", split);
        for ((group, n), releases) in episodes {
            for policy in policies(n, &releases) {
                pack.cases.push(judge(&group, n, &releases, &policy)?);
            }
        }
        pack.write(&output.join(name))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn track_evidence_ignores_commentary_and_rejects_ambiguous_heights() {
        let info = "Video\nHeight : 1 080 pixels\n\nAudio #1\nLanguage : Japanese\n\nAudio #2\nTitle : Director commentary\nLanguage : English";
        let result = tracks(info).unwrap();
        assert_eq!(result.height, Some(1080));
        assert_eq!(result.audio, BTreeSet::from(["ja".to_owned()]));
        assert!(tracks(&format!("{info}\n\nVideo\nHeight : 480 pixels")).is_err());
    }
}
