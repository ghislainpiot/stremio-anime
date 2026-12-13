use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use reqwest::{Url, multipart::Form};
use serde::Deserialize;
use tokio::time::timeout_at;

use crate::{
    Access, Account, DownloadUrl, Error, File, FileId, InfoHash, Inner, Kind, MAX_BATCH, Magnet,
    Pending, Phase, Provider, Selection, SelectionState, State, SubmitPolicy, TransferId,
    http::{Call, Result},
};

#[derive(Deserialize)]
struct Cached {
    hash: String,
}
#[derive(Deserialize)]
struct Created {
    id: String,
}
#[derive(Deserialize)]
struct TorBoxCreated {
    torrent_id: Option<u64>,
    queued_id: Option<u64>,
}

#[derive(Deserialize)]
struct TorrentSummary {
    id: u64,
    hash: String,
}
#[derive(Deserialize)]
struct Unrestricted {
    download: String,
}

impl Account {
    pub(super) async fn cache(
        &self,
        call: &mut Call,
        hashes: &[InfoHash],
    ) -> Result<HashSet<InfoHash>> {
        if !self.provider.supports_lookup() {
            return Err(Error::new(Phase::Cache, Kind::Unsupported));
        }
        if hashes.is_empty() || hashes.len() > MAX_BATCH {
            return Err(Error::new(Phase::Cache, Kind::Configuration));
        }
        let mut request = self
            .http
            .get(format!("{}/checkcached", self.base))
            .bearer_auth(&self.token)
            .query(&[("format", "object"), ("list_files", "false")]);
        for hash in hashes {
            request = request.query(&[("hash", hash.hex())]);
        }
        let cached: HashMap<String, Cached> = call.send(Phase::Cache, request).await?;
        let invalid = Error::new(Phase::Cache, Kind::Malformed);
        let mut hits = HashSet::new();
        for (key, item) in cached {
            let hash = key.parse().map_err(|_| invalid)?;
            if !hashes.contains(&hash) || item.hash.parse().ok() != Some(hash) || !hits.insert(hash)
            {
                return Err(invalid);
            }
        }
        Ok(hits)
    }

    pub(super) async fn create(
        &self,
        call: &mut Call,
        magnet: &Magnet,
        policy: SubmitPolicy,
    ) -> Result<TransferId> {
        let guarded = policy == SubmitPolicy::CachedOnly;
        if guarded && !self.provider.supports_cached_only() {
            return Err(Error::new(Phase::Submit, Kind::Unsupported));
        }
        match self.provider {
            Provider::RealDebrid => {
                let request = self
                    .http
                    .post(format!("{}/torrents/addMagnet", self.base))
                    .bearer_auth(&self.token)
                    .form(&[("magnet", magnet.url.as_str())]);
                let created: Created = call.send(Phase::Submit, request).await?;
                if created.id.is_empty()
                    || !created
                        .id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                {
                    return Err(Error::new(Phase::Submit, Kind::OutcomeUnknown));
                }
                Ok(TransferId::Active(created.id))
            }
            Provider::TorBox => {
                let request = self
                    .http
                    .post(format!("{}/createtorrent", self.base))
                    .bearer_auth(&self.token)
                    .multipart(
                        Form::new()
                            .text("magnet", magnet.url.to_string())
                            .text("add_only_if_cached", guarded.to_string()),
                    );
                let created: TorBoxCreated =
                    call.send(Phase::Submit, request).await.map_err(|mut e| {
                        if guarded
                            && e.http_status == Some(404)
                            && e.api_code == Some("DOWNLOAD_NOT_CACHED")
                        {
                            e.kind = Kind::NotCached;
                        }
                        e
                    })?;
                match (created.torrent_id, created.queued_id) {
                    (Some(id), None) => Ok(TransferId::Active(id.to_string())),
                    (None, Some(_)) => Ok(TransferId::Queued {
                        promoted: Default::default(),
                    }),
                    _ => Err(Error::new(Phase::Submit, Kind::OutcomeUnknown)),
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct RdInfo {
    hash: Option<String>,
    id: Option<String>,
    status: String,
    #[serde(default)]
    files: Vec<RdFile>,
    #[serde(default)]
    links: Vec<String>,
}
#[derive(Deserialize)]
struct RdFile {
    id: u64,
    path: String,
    bytes: Option<u64>,
    selected: u8,
}

#[derive(Deserialize)]
struct TbInfo {
    id: Option<u64>,
    hash: Option<String>,
    download_present: bool,
    download_state: String,
    files: Option<Vec<TbFile>>,
}
#[derive(Deserialize)]
struct TbFile {
    id: u64,
    name: String,
    size: Option<u64>,
    #[serde(default)]
    infected: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Pending(Pending),
    NeedsSelection,
    Available,
}

pub(super) struct Snapshot {
    stage: Stage,
    files: Vec<File>,
    links: Vec<String>,
}

impl Snapshot {
    pub(super) fn state(self) -> State {
        match self.stage {
            Stage::Pending(reason) => State::Pending(reason),
            Stage::NeedsSelection => State::NeedsSelection(self.files),
            Stage::Available => State::Available(self.files),
        }
    }

    fn selected(&self) -> impl Iterator<Item = &FileId> {
        self.files
            .iter()
            .filter(|f| f.selection == Selection::Selected)
            .map(|f| &f.id)
    }

    fn reconcile(self, wanted: &HashSet<FileId>, state: &mut SelectionState) -> Result<State> {
        let count = self.selected().count();
        if count == 0 {
            *state = SelectionState::Uncertain;
            return Err(Error::new(Phase::Select, Kind::OutcomeUnknown));
        }
        *state = SelectionState::Confirmed;
        if count != wanted.len() || !self.selected().all(|id| wanted.contains(id)) {
            return Err(Error::new(Phase::Select, Kind::Conflict));
        }
        Ok(self.state())
    }
}

fn inspect_error(kind: Kind) -> Error {
    Error::new(Phase::Inspect, kind)
}

impl Inner {
    // Queue IDs and torrent IDs are separate namespaces. Only bind a queued
    // submission to a unique active transfer for the same account and hash.
    async fn resolve_id(&self, call: &mut Call) -> Result<Option<&str>> {
        let TransferId::Queued { promoted } = &self.id else {
            return Ok(self.id.active());
        };
        if let Some(id) = promoted.get() {
            return Ok(Some(id));
        }
        let hex = self.hash.hex();
        let mut found = None;
        let mut offset = 0;
        const PAGE: usize = 100;
        loop {
            let request = self
                .account
                .http
                .get(format!("{}/mylist", self.account.base))
                .bearer_auth(&self.account.token)
                .query(&[("files", "false"), ("bypass_cache", "true")])
                .query(&[("offset", offset), ("limit", PAGE)]);
            let page: Vec<TorrentSummary> = call.send(Phase::Inspect, request).await?;
            for entry in &page {
                if entry.hash.eq_ignore_ascii_case(&hex) && found.replace(entry.id).is_some() {
                    return Err(inspect_error(Kind::Conflict));
                }
            }
            if page.len() < PAGE {
                break;
            }
            offset += page.len();
        }
        if let Some(id) = found {
            let id = id.to_string();
            if promoted.get_or_init(|| id.clone()) != &id {
                return Err(inspect_error(Kind::Conflict));
            }
        }
        Ok(self.id.active())
    }

    fn file(&self, number: u64, path: String, bytes: Option<u64>, selection: Selection) -> File {
        File {
            id: FileId {
                scope: self.scope,
                number,
                path: Arc::from(path),
                bytes,
            },
            selection,
            access: Access::Unavailable,
        }
    }

    pub(super) async fn snapshot(&self, call: &mut Call) -> Result<Snapshot> {
        call.polls += 1;
        let account = &self.account;
        let Some(id) = self.resolve_id(call).await? else {
            return Ok(Snapshot {
                stage: Stage::Pending(Pending::Queued),
                files: vec![],
                links: vec![],
            });
        };
        let mut snapshot = match account.provider {
            Provider::RealDebrid => {
                let request = account
                    .http
                    .get(format!("{}/torrents/info/{}", account.base, id))
                    .bearer_auth(&account.token);
                let info: RdInfo = call.send(Phase::Inspect, request).await?;
                if info.id.as_deref().is_some_and(|actual| actual != id) {
                    return Err(inspect_error(Kind::Malformed));
                }
                if let Some(hash) = info.hash
                    && hash.parse().ok() != Some(self.hash)
                {
                    return Err(inspect_error(Kind::Conflict));
                }
                let stage = match info.status.as_str() {
                    "magnet_conversion" => Stage::Pending(Pending::Metadata),
                    "waiting_files_selection" => Stage::NeedsSelection,
                    "queued" => Stage::Pending(Pending::Queued),
                    "downloading" => Stage::Pending(Pending::Downloading),
                    "compressing" | "uploading" => Stage::Pending(Pending::Processing),
                    "downloaded" => Stage::Available,
                    "magnet_error" | "error" | "virus" | "dead" => {
                        return Err(inspect_error(Kind::TransferFailed));
                    }
                    _ => return Err(inspect_error(Kind::UnknownState)),
                };
                let files = info
                    .files
                    .into_iter()
                    .map(|file| {
                        let selection = match file.selected {
                            0 => Selection::Unselected,
                            1 => Selection::Selected,
                            _ => return Err(inspect_error(Kind::Malformed)),
                        };
                        Ok(self.file(file.id, file.path, file.bytes, selection))
                    })
                    .collect::<Result<Vec<_>>>()?;
                Snapshot {
                    stage,
                    files,
                    links: info.links,
                }
            }
            Provider::TorBox => {
                let request = account
                    .http
                    .get(format!("{}/mylist", account.base))
                    .bearer_auth(&account.token)
                    .query(&[("id", id), ("bypass_cache", "true")]);
                let info: TbInfo = call.send(Phase::Inspect, request).await?;
                if info.id.is_some_and(|actual| actual.to_string() != id) {
                    return Err(inspect_error(Kind::Malformed));
                }
                if info
                    .hash
                    .as_ref()
                    .is_some_and(|hash| hash.parse().ok() != Some(self.hash))
                    || (info.hash.is_none() && matches!(self.id, TransferId::Queued { .. }))
                {
                    return Err(inspect_error(Kind::Conflict));
                }
                let reason = match info.download_state.to_ascii_lowercase().as_str() {
                    "error" | "missingfiles" => return Err(inspect_error(Kind::TransferFailed)),
                    "metadl" | "forcedmetadl" => Pending::Metadata,
                    "queued" | "queueddl" | "queuedup" => Pending::Queued,
                    "paused" | "pauseddl" | "pausedup" | "stoppeddl" | "stoppedup" => {
                        Pending::Paused
                    }
                    "downloading" | "forceddl" | "stalled (no seeds)" | "stalleddl" => {
                        Pending::Downloading
                    }
                    "cached" | "completed" | "uploading" | "stalledup" | "forcedup"
                    | "checking" | "checkingresumedata" | "checkingdl" | "checkingup"
                    | "allocating" | "moving" => Pending::Processing,
                    _ => return Err(inspect_error(Kind::UnknownState)),
                };
                let stage = if info.download_present {
                    Stage::Available
                } else {
                    Stage::Pending(reason)
                };
                let files = info
                    .files
                    .unwrap_or_default()
                    .into_iter()
                    .map(|f| {
                        let mut file = self.file(f.id, f.name, f.size, Selection::NotApplicable);
                        if f.infected {
                            file.access = Access::Blocked;
                        }
                        file
                    })
                    .collect();
                Snapshot {
                    stage,
                    files,
                    links: Vec::new(),
                }
            }
        };
        let mut ids = HashSet::new();
        if (!matches!(snapshot.stage, Stage::Pending(_)) && snapshot.files.is_empty())
            || snapshot
                .files
                .iter()
                .any(|f| f.path().is_empty() || !ids.insert(f.id.number))
        {
            return Err(inspect_error(Kind::Malformed));
        }
        if snapshot.stage == Stage::Available {
            // Real-Debrid does not identify the file behind each restricted link.
            let verified = account.provider == Provider::TorBox
                || (snapshot.selected().count() == 1
                    && matches!(snapshot.links.as_slice(), [link] if !link.is_empty()));
            for file in &mut snapshot.files {
                if verified && file.selection != Selection::Unselected && !file.is_blocked() {
                    file.access = Access::Linkable;
                }
            }
        }
        Ok(snapshot)
    }

    pub(super) async fn select(&self, call: &mut Call, set: HashSet<FileId>) -> Result<State> {
        let mut previous = timeout_at(call.deadline, self.selection.lock())
            .await
            .map_err(|_| Error::new(Phase::Select, Kind::Deadline))?;
        let current = self.snapshot(call).await.map_err(|mut e| {
            e.outcome_unknown = matches!(*previous, SelectionState::Uncertain);
            e
        })?;
        if !matches!(*previous, SelectionState::Unselected) || current.selected().next().is_some() {
            return current.reconcile(&set, &mut previous);
        }
        if current.stage != Stage::NeedsSelection {
            return Err(Error::new(Phase::Select, Kind::NotReady));
        }
        let ids: Vec<_> = current
            .files
            .iter()
            .filter(|file| set.contains(&file.id))
            .map(|file| file.id.number.to_string())
            .collect();
        if ids.len() != set.len() {
            return Err(Error::new(Phase::Select, Kind::InvalidSelection));
        }
        let account = &self.account;
        let id = self
            .id
            .active()
            .ok_or(Error::new(Phase::Select, Kind::NotReady))?;
        let request = account
            .http
            .post(format!("{}/torrents/selectFiles/{}", account.base, id))
            .bearer_auth(&account.token)
            .form(&[("files", ids.join(","))]);
        // Leave the marker in place on cancellation or a lost acknowledgement.
        *previous = SelectionState::Uncertain;
        if let Err(e) = call.send::<()>(Phase::Select, request).await {
            if !e.outcome_unknown {
                *previous = SelectionState::Unselected;
            }
            return Err(e);
        }
        let updated = self.snapshot(call).await.map_err(|e| Error {
            outcome_unknown: true,
            ..e
        })?;
        updated.reconcile(&set, &mut previous)
    }

    pub(super) async fn link(&self, call: &mut Call, file: &FileId) -> Result<DownloadUrl> {
        let snapshot = self.snapshot(call).await?;
        if snapshot.stage != Stage::Available {
            return Err(Error::new(Phase::Link, Kind::NotReady));
        }
        let chosen = snapshot
            .files
            .iter()
            .find(|f| &f.id == file && f.selection != Selection::Unselected)
            .ok_or(Error::new(Phase::Link, Kind::InvalidSelection))?;
        if chosen.is_blocked() {
            return Err(Error::new(Phase::Link, Kind::BlockedFile));
        }
        if !chosen.can_link() {
            return Err(Error::new(Phase::Link, Kind::UnverifiedMapping));
        }
        let account = &self.account;
        let raw: String = match account.provider {
            Provider::RealDebrid => {
                let link = snapshot
                    .links
                    .first()
                    .ok_or(Error::new(Phase::Link, Kind::UnverifiedMapping))?;
                let request = account
                    .http
                    .post(format!("{}/unrestrict/link", account.base))
                    .bearer_auth(&account.token)
                    .form(&[("link", link)]);
                let response: Unrestricted = call.send(Phase::Link, request).await?;
                response.download
            }
            Provider::TorBox => {
                let request = account
                    .http
                    .get(format!("{}/requestdl", account.base))
                    .query(&[
                        ("token", account.token.as_str()),
                        (
                            "torrent_id",
                            self.id
                                .active()
                                .ok_or(Error::new(Phase::Link, Kind::NotReady))?,
                        ),
                        ("file_id", &file.number.to_string()),
                    ]);
                call.send(Phase::Link, request).await?
            }
        };
        let invalid = Error {
            outcome_unknown: true,
            ..Error::new(Phase::Link, Kind::Malformed)
        };
        let url = Url::parse(&raw).map_err(|_| invalid)?;
        if !matches!(url.scheme(), "https" | "http")
            || !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
            || raw.contains(char::is_control)
        {
            return Err(invalid);
        }
        Ok(DownloadUrl(url))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn selection_requires_the_exact_set_in_any_order(
            order in Just((0u64..8).collect::<Vec<_>>()).prop_shuffle(),
            requested in 1u8..=255,
            different in 1u8..=255,
        ) {
            let id = |number| FileId {
                scope: 1, number, path: format!("/{number}").into(), bytes: None,
            };
            let wanted = (0..8).filter(|n| requested & (1 << n) != 0).map(id).collect();
            let check = |reported: u8| {
                let files = order.iter().map(|&n| File {
                    id: id(n),
                    selection: if reported & (1 << n) == 0 {
                        Selection::Unselected
                    } else {
                        Selection::Selected
                    },
                    access: Access::Unavailable,
                }).collect();
                Snapshot { stage: Stage::Pending(Pending::Downloading), files, links: vec![] }
                    .reconcile(&wanted, &mut SelectionState::Unselected).err().map(|e| e.kind)
            };
            prop_assert_eq!(check(requested), None);
            prop_assert_eq!(check(0), Some(Kind::OutcomeUnknown));
            let changed = requested ^ different;
            if changed != 0 {
                prop_assert_eq!(check(changed), Some(Kind::Conflict));
            }
        }
    }
}
