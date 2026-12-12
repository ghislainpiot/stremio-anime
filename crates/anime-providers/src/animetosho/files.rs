use super::{Detail, Error, InfoHash, Result};
use bendy::decoding;
use bendy::decoding::{Decoder, DictDecoder, Object};
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct ReportedFile {
    pub path: String,
    pub audio: Vec<String>,
    pub subtitles: Vec<Subtitle>,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    Full,
    SignsOnly,
    Uncertain,
}
#[derive(PartialEq, Eq, Debug)]
pub struct Subtitle {
    pub language: String,
    pub scope: Scope,
}

pub struct Verified {
    hash: InfoHash,
    paths: Vec<String>,
}
impl Verified {
    pub fn hash(&self) -> InfoHash {
        self.hash
    }
    pub fn paths(&self) -> &[String] {
        &self.paths
    }
    /// Return evidence in verified path order, omitting ambiguous matches.
    /// # Errors
    /// Rejects details from a different torrent.
    pub fn evidence<'a>(&self, detail: &'a Detail) -> Result<Vec<Option<&'a ReportedFile>>> {
        if self.hash != detail.release.magnet.hash() {
            return Err(Error::Conflict);
        }
        let mut index = HashMap::new();
        for file in &detail.reported {
            index
                .entry(file.path.as_str())
                .and_modify(|v| *v = None)
                .or_insert(Some(file));
        }
        // Anime Tosho can omit the torrent root. Only use that convention
        // when the whole inventory agrees, including all subdirectories.
        if detail.reported.len() == self.paths.len()
            && let Some(relative) = self
                .paths
                .iter()
                .map(|path| {
                    let (_, suffix) = path.split_once('/')?;
                    index.get(suffix).copied().flatten()
                })
                .collect::<Option<Vec<_>>>()
        {
            return Ok(relative.into_iter().map(Some).collect());
        }
        Ok(self
            .paths
            .iter()
            .map(|path| index.get(path.as_str()).copied().flatten())
            .collect())
    }
}
impl From<decoding::Error> for Error {
    fn from(_: decoding::Error) -> Self {
        Self::Unverified
    }
}

// Hash the original info dictionary. Re-encoding can change its identity.
fn raw_info(bytes: &[u8]) -> Result<&[u8]> {
    let mut decoder = Decoder::new(bytes).with_max_depth(32);
    let mut raw = None;
    {
        let mut root = decoder
            .next_object()?
            .ok_or(Error::Unverified)?
            .try_into_dictionary()?;
        while let Some((key, value)) = root.next_pair()? {
            if key == b"info" {
                raw = Some(value.try_into_dictionary()?.into_raw()?);
            }
        }
    }
    if decoder.next_object()?.is_some() {
        return Err(Error::Unverified);
    }
    raw.ok_or(Error::Unverified)
}

fn segment(bytes: &[u8]) -> Result<&str> {
    let name = str::from_utf8(bytes).map_err(|_| Error::Unverified)?;
    if name.is_empty() || matches!(name, "." | "..") || name.contains(['/', '\\', '\0']) {
        return Err(Error::Unverified);
    }
    Ok(name)
}

fn length(value: Object<'_, '_>) -> Result<u64> {
    value
        .try_into_integer()?
        .parse()
        .map_err(|_| Error::Unverified)
}

fn file(mut dict: DictDecoder<'_, '_>) -> Result<(String, u64)> {
    let mut size = None;
    let mut path = String::new();
    while let Some((key, value)) = dict.next_pair()? {
        match key {
            b"length" => size = Some(length(value)?),
            b"path" => {
                let mut parts = value.try_into_list()?;
                while let Some(part) = parts.next_object()? {
                    path.push('/');
                    path.push_str(segment(part.try_into_bytes()?)?);
                }
            }
            _ => {}
        }
    }
    if path.is_empty() {
        return Err(Error::Unverified);
    }
    Ok((path, size.ok_or(Error::Unverified)?))
}

pub(super) fn verify(bytes: &[u8], hash: InfoHash) -> Result<Verified> {
    let raw = raw_info(bytes)?;
    let digest: [u8; 20] = Sha1::digest(raw).into();
    if InfoHash::from(digest) != hash {
        return Err(Error::Conflict);
    }
    let mut decoder = Decoder::new(raw).with_max_depth(32);
    let mut info = decoder
        .next_object()?
        .ok_or(Error::Unverified)?
        .try_into_dictionary()?;
    let mut paths = vec![];
    let mut name = None;
    let mut single = None;
    let mut multi = None;
    let mut piece_size = 0;
    let mut pieces = 0usize;
    while let Some((key, value)) = info.next_pair()? {
        match key {
            b"name" => name = Some(segment(value.try_into_bytes()?)?),
            b"piece length" => piece_size = length(value)?,
            b"pieces" => pieces = value.try_into_bytes()?.len(),
            b"length" => single = Some(length(value)?),
            b"files" => {
                let mut list = value.try_into_list()?;
                let mut sum = 0u64;
                while let Some(item) = list.next_object()? {
                    if paths.len() >= 10_000 {
                        return Err(Error::TooLarge);
                    }
                    let (path, size) = file(item.try_into_dictionary()?)?;
                    sum = sum.checked_add(size).ok_or(Error::TooLarge)?;
                    paths.push(path);
                }
                multi = Some(sum);
            }
            _ => {}
        }
    }
    let name = name.ok_or(Error::Unverified)?;
    let total = match (single, multi) {
        (Some(size), None) => {
            paths.push(name.to_owned());
            size
        }
        (None, Some(size)) if !paths.is_empty() => {
            let mut remaining = 8 * 1024 * 1024usize;
            for path in &mut paths {
                remaining = remaining
                    .checked_sub(name.len() + path.len())
                    .ok_or(Error::TooLarge)?;
                path.insert_str(0, name);
            }
            size
        }
        _ => return Err(Error::Unverified),
    };
    if piece_size == 0
        || !pieces.is_multiple_of(20)
        || total.div_ceil(piece_size) != (pieces / 20) as u64
        || paths.iter().collect::<HashSet<_>>().len() != paths.len()
    {
        return Err(Error::Unverified);
    }
    Ok(Verified { hash, paths })
}
pub(super) fn reported(value: &Value) -> Option<ReportedFile> {
    let path = non_empty_string(value.get("filename")?)?;
    let mut file = ReportedFile {
        path,
        ..ReportedFile::default()
    };
    let mut has_subtitle_attachments = false;
    if let Some(attachments) = value.get("attachments").and_then(Value::as_array) {
        for attachment in attachments {
            if attachment.get("type").and_then(Value::as_str) != Some("subtitle") {
                continue;
            }
            let Some(info) = attachment.get("info").and_then(Value::as_object) else {
                continue;
            };
            let language = info
                .get("language_code")
                .and_then(Value::as_str)
                .filter(|language| !language.trim().is_empty())
                .or_else(|| info.get("language").and_then(Value::as_str))
                .map(normalize_language)
                .filter(|language| !language.is_empty());
            let Some(language) = language else {
                continue;
            };
            has_subtitle_attachments = true;
            let descriptions = ["name", "language"].map(|key| {
                info.get(key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase()
            });
            let forced = info.get("forced").and_then(Value::as_bool) == Some(true);
            record_subtitle(
                &mut file,
                language,
                &descriptions.each_ref().map(String::as_str),
                forced,
            );
        }
    }
    if let Some(mediainfo) = value
        .get("info")
        .and_then(|info| info.get("mediainfo"))
        .and_then(Value::as_str)
        .filter(|mediainfo| !mediainfo.trim().is_empty())
    {
        // Language-tagged attachments take precedence even if their tracks are ignored.
        mediainfo_languages(mediainfo, &mut file, !has_subtitle_attachments);
    }
    Some(file)
}

fn mediainfo_languages(mediainfo: &str, file: &mut ReportedFile, use_text: bool) {
    let mut section = "";
    let mut language = None;
    let mut description = String::new();
    let mut forced = false;
    for line in mediainfo.lines().chain(["General"]) {
        let trimmed = line.trim();
        let heading = trimmed.split_whitespace().next().unwrap_or_default();
        if !trimmed.contains(':')
            && matches!(
                heading,
                "General" | "Video" | "Audio" | "Text" | "Menu" | "Image"
            )
        {
            if let Some(language) = language.take() {
                match section {
                    "Audio" if !description.contains("commentary") => {
                        push_unique(&mut file.audio, language);
                    }
                    // MediaInfo has historically omitted forced commentary as well.
                    "Text" if use_text && !(forced && description.contains("commentary")) => {
                        record_subtitle(file, language, &[&description], forced);
                    }
                    _ => {}
                }
            }
            section = heading;
            description.clear();
            forced = false;
            continue;
        }
        if !matches!(section, "Audio" | "Text") {
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        match key.trim() {
            "Language" => {
                let normalized = normalize_language(value);
                language = (!normalized.is_empty()).then_some(normalized);
            }
            "Title" | "Track name" | "Comment" => {
                description.push(' ');
                description.push_str(&value.to_ascii_lowercase());
            }
            "Forced" => forced = value.trim().eq_ignore_ascii_case("yes"),
            _ => {}
        }
    }
}

fn non_empty_string(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn normalize_language(language: &str) -> String {
    let language = language.trim();
    if language.is_empty() {
        return String::new();
    }
    let lower = language.to_ascii_lowercase();
    if lower == "en" || lower == "eng" || lower.starts_with("english") {
        "eng".to_owned()
    } else if lower == "ja" || lower == "jpn" || lower.starts_with("japanese") {
        "jpn".to_owned()
    } else if lower == "fr" || lower == "fra" || lower == "fre" || lower.starts_with("french") {
        "fra".to_owned()
    } else if lower == "es" || lower == "spa" || lower.starts_with("spanish") {
        "spa".to_owned()
    } else if lower == "de" || lower == "deu" || lower == "ger" || lower.starts_with("german") {
        "deu".to_owned()
    } else if lower == "pt" || lower == "por" || lower.starts_with("portuguese") {
        "por".to_owned()
    } else if lower == "it" || lower == "ita" || lower.starts_with("italian") {
        "ita".to_owned()
    } else if lower == "zh" || lower == "zho" || lower == "chi" || lower.starts_with("chinese") {
        "zho".to_owned()
    } else {
        lower
    }
}

fn has_full_dialogue(description: &str) -> bool {
    if description.contains("commentary") {
        return false;
    }
    let words: Vec<_> = description
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    if words
        .iter()
        .any(|word| matches!(*word, "partial" | "selected"))
    {
        return false;
    }
    words.iter().enumerate().any(|(index, word)| {
        let scope = *word == "dialogue"
            || (*word == "full"
                && words
                    .get(index + 1)
                    .is_some_and(|word| matches!(*word, "subs" | "subtitles")));
        scope
            && !words[..index]
                .iter()
                .any(|word| matches!(*word, "no" | "not" | "without"))
    })
}

fn is_signs_only(description: &str) -> bool {
    if !(description.contains("sign")
        || description.contains("song")
        || description.contains("lyrics"))
    {
        return false;
    }
    let words: Vec<_> = description
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let signs_only = words.windows(2).any(|pair| {
        (matches!(pair[0], "sign" | "signs" | "song" | "songs" | "lyrics") && pair[1] == "only")
            || (pair[0] == "only"
                && matches!(pair[1], "sign" | "signs" | "song" | "songs" | "lyrics"))
    });
    !has_full_dialogue(description) || signs_only
}

fn push_unique(values: &mut Vec<String>, value: String) {
    if !values.contains(&value) {
        values.push(value);
    }
}

fn record_subtitle(file: &mut ReportedFile, language: String, descriptions: &[&str], forced: bool) {
    let commentary = descriptions.iter().any(|s| s.contains("commentary"));
    if commentary && !forced {
        return;
    }
    let scope = if descriptions.iter().any(|s| is_signs_only(s)) {
        Scope::SignsOnly
    } else if forced && (commentary || !descriptions.iter().any(|s| has_full_dialogue(s))) {
        Scope::Uncertain
    } else {
        Scope::Full
    };
    let track = Subtitle { language, scope };
    if !file.subtitles.contains(&track) {
        file.subtitles.push(track)
    }
}
