//! Validate original batch metadata before extracting any public file paths.
use super::{Capture, Inventory, Origin};
use crate::{
    CaptureMode,
    fetch::Http,
    pack::{file_key, read, sha},
};
use anime_benchmark::File;
use anyhow::{Context, Result, ensure};
use bendy::{decoding::Decoder, serde::from_bytes};
use chrono::{DateTime, Utc};
use reqwest::Url;
use serde::Deserialize;
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Deserialize)]
struct Detail {
    id: u64,
    deleted: bool,
    is_batch: bool,
    anidb_aid: u64,
    torrent_url: String,
    info_hash: String,
    total_size: u64,
    num_files: usize,
    files: Vec<Reported>,
}

#[derive(Deserialize)]
pub(super) struct Reported {
    pub id: u64,
    pub filename: String,
    pub size: u64,
    pub info: Option<MediaInfo>,
}
#[derive(Deserialize)]
pub(super) struct MediaInfo {
    pub mediainfo: Option<String>,
}

#[derive(Deserialize)]
struct Info<'a> {
    name: String,
    files: Vec<Entry>,
    #[serde(rename = "piece length")]
    piece_length: u64,
    pieces: &'a [u8],
}
#[derive(Deserialize)]
struct Entry {
    length: u64,
    path: Vec<String>,
}

pub(super) struct Release {
    pub sizes: BTreeMap<String, u64>,
    pub files: Vec<Reported>,
    pub detail_sha256: String,
    pub metadata_sha256: String,
}

fn raw_info(bytes: &[u8]) -> Result<&[u8]> {
    let mut decoder = Decoder::new(bytes).with_max_depth(32);
    let mut info = None;
    {
        let mut root = decoder
            .next_object()?
            .context("missing metadata")?
            .try_into_dictionary()?;
        while let Some((key, value)) = root.next_pair()? {
            if key == b"info" {
                info = Some(value.try_into_dictionary()?.into_raw()?);
            }
        }
    }
    ensure!(decoder.next_object()?.is_none(), "trailing metadata");
    info.context("missing info dictionary")
}

fn segment(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', '\0'])
}

fn verified_files(metadata: &[u8], detail: &Detail) -> Result<BTreeMap<String, u64>> {
    // Hash the exact bytes from the canonical dictionary, before deserialization.
    let raw = raw_info(metadata)?;
    ensure!(
        data_encoding::HEXLOWER
            .encode(&Sha1::digest(raw))
            .eq_ignore_ascii_case(&detail.info_hash),
        "v1 hash mismatch"
    );
    let info: Info<'_> = from_bytes(raw)?;
    ensure!(
        segment(&info.name) && info.files.len() > 1 && info.files.len() == detail.num_files,
        "invalid batch root or file count"
    );
    let mut sizes = BTreeMap::new();
    let mut total = 0_u64;
    for entry in info.files {
        ensure!(
            !entry.path.is_empty() && entry.path.iter().all(|s| segment(s)),
            "invalid file path"
        );
        let path = format!("{}/{}", info.name, entry.path.join("/"));
        ensure!(
            sizes.insert(path, entry.length).is_none(),
            "duplicate file path"
        );
        total = total
            .checked_add(entry.length)
            .context("batch size overflow")?;
    }
    ensure!(
        total == detail.total_size && info.piece_length > 0,
        "invalid total or piece size"
    );
    ensure!(
        info.pieces.len().is_multiple_of(20)
            && u64::try_from(info.pieces.len() / 20)? == total.div_ceil(info.piece_length),
        "piece count mismatch"
    );
    let names: HashSet<_> = detail.files.iter().map(|f| &f.filename).collect();
    ensure!(names.len() == detail.files.len(), "duplicate reported file");
    // A partial report is valid only if all paths use one convention.
    ensure!(
        detail
            .files
            .iter()
            .all(|f| sizes.get(&f.filename) == Some(&f.size))
            || detail
                .files
                .iter()
                .all(|f| sizes.get(&format!("{}/{}", info.name, f.filename)) == Some(&f.size)),
        "file report mismatch"
    );
    Ok(sizes)
}

pub(crate) enum Source {
    Archive(PathBuf),
    Live(Http),
}

impl Source {
    pub(crate) fn open(mode: &CaptureMode) -> Result<Option<Self>> {
        Ok(if let Some(dir) = &mode.archive {
            Some(Self::Archive(dir.clone()))
        } else if mode.fetch {
            Some(Self::Live(Http::inventory()?))
        } else {
            None
        })
    }

    fn data(&self, file: &str, url: &str) -> Result<Vec<u8>> {
        match self {
            Self::Archive(path) => read(path.join(file)),
            Self::Live(http) => http.download(url, None),
        }
    }

    pub(super) fn release(&self, id: u64, anidb: u64) -> Result<Release> {
        let raw = self.data(
            &format!("release-{id}.json"),
            &format!("https://feed.animetosho.net/json?show=torrent&id={id}"),
        )?;
        let detail: Detail = serde_json::from_slice(&raw)?;
        ensure!(
            detail.id == id && !detail.deleted && detail.is_batch && detail.anidb_aid == anidb,
            "unavailable or mismatched batch {id}"
        );
        let url = Url::parse(&detail.torrent_url)?;
        ensure!(
            url.scheme() == "https"
                && url.host_str() == Some("storage.animetosho.net")
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && url.path().ends_with(".torrent"),
            "invalid metadata origin"
        );
        let metadata = self.data(&format!("meta-{id}.bencode"), url.as_str())?;
        let sizes = verified_files(&metadata, &detail)?;
        Ok(Release {
            sizes,
            files: detail.files,
            detail_sha256: sha(&raw),
            metadata_sha256: sha(&metadata),
        })
    }

    pub(crate) fn capture(&self, mal: u64, releases: &[u64]) -> Result<()> {
        let raw = self.data(
            &format!("guide-{mal}.json"),
            &format!("https://api.ani.zip/mappings?mal_id={mal}"),
        )?;
        let guide: Value = serde_json::from_slice(&raw)?;
        let mapping = &guide["mappings"];
        ensure!(mapping["mal_id"] == mal, "guide identity mismatch");
        let anidb = mapping["anidb_id"].as_u64().context("missing AniDB ID")?;
        let anilist = mapping["anilist_id"]
            .as_u64()
            .context("missing AniList ID")?;
        let mut titles = BTreeMap::new();
        for (number, row) in guide["episodes"].as_object().context("missing episodes")? {
            if let Ok(n) = number.parse::<u32>()
                && row["seasonNumber"] == 1
                && row["episodeNumber"] == n
                && let Some(title) = row["title"]["en"].as_str().filter(|t| !t.is_empty())
            {
                titles.insert(n, title.to_owned());
            }
        }
        for id in releases {
            let batch = self
                .release(*id, anidb)
                .with_context(|| format!("release {id}"))?;
            let iid = file_key(&["inventory", &id.to_string()]);
            let mut files: Vec<_> = batch
                .sizes
                .keys()
                .map(|p| File {
                    id: file_key(&[&iid, p]),
                    path: p.clone(),
                })
                .collect();
            files.sort_unstable_by(|a, b| a.id.cmp(&b.id));
            let stamp = match self {
                Self::Archive(dir) => {
                    fs::metadata(dir.join(format!("release-{id}.json")))?.modified()?
                }
                Self::Live(_) => SystemTime::now(),
            };
            let source = Origin {
                inventory: iid.clone(),
                release: *id,
                detail_date: DateTime::<Utc>::from(stamp).date_naive(),
                mal,
                anidb,
                anilist,
                reported: batch.files.len(),
                detail_sha256: batch.detail_sha256,
                metadata_sha256: batch.metadata_sha256,
                guide_sha256: sha(&raw),
            };
            let capture = Capture {
                inventory: Inventory { id: iid, files },
                source,
                titles: titles.clone(),
            };
            println!("{}", serde_json::to_string(&capture)?);
        }
        Ok(())
    }
}

pub(super) fn filename(path: &str) -> Result<&str> {
    Path::new(path)
        .file_name()
        .and_then(|f| f.to_str())
        .context("missing file name")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_listing_must_agree_with_the_complete_batch() {
        let info = concat!(
            "d5:filesl",
            "d6:lengthi2e4:pathl5:a.mkvee",
            "d6:lengthi1e4:pathl5:b.mkvee",
            "e4:name4:root12:piece lengthi4e6:pieces20:01234567890123456789e"
        );
        let bytes = format!("d4:info{info}e").into_bytes();
        let mut detail: Detail = serde_json::from_str(
            r#"{
            "id":1,"deleted":false,"is_batch":true,"anidb_aid":1,"torrent_url":"",
            "num_files":2,"total_size":3,"info_hash":"",
            "files":[{"id":1,"filename":"a.mkv","size":2}]
        }"#,
        )
        .unwrap();
        assert!(verified_files(&bytes, &detail).is_err());
        detail.info_hash = data_encoding::HEXLOWER.encode(&Sha1::digest(info.as_bytes()));
        let full = verified_files(&bytes, &detail).unwrap();
        assert_eq!(full["root/b.mkv"], 1);
        detail.files[0].filename = "root/a.mkv".into();
        assert_eq!(verified_files(&bytes, &detail).unwrap(), full);
        detail.files[0].size += 1;
        assert!(verified_files(&bytes, &detail).is_err());
    }

    #[test]
    fn discard_noncanonical_and_trailing_metadata_before_hashing() {
        for invalid in [
            "d4:infod1:bi1e1:ai1eee",
            "d4:infod1:ai01eee",
            "d4:infodee0:",
            "d4:infode4:infodee",
        ] {
            assert!(raw_info(invalid.as_bytes()).is_err(), "{invalid}");
        }
    }
}
