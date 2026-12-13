//! Build Stremio choices without writing to the provider or issuing download links.

use debrid::{File, FileId, State};
use std::collections::HashSet;
use stremio_sdk::{Stream, StreamSource};

#[derive(Clone, Copy)]
pub enum Target<'a> {
    AllVideos,
    Path(&'a str),
    SubsPleaseEpisode(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChoiceError {
    Pending,
    NoMatch,
    Ambiguous,
    Blocked,
    UnverifiedMapping,
}

/// Return one stream for a unique match or a labeled stream per candidate.
/// The caller binds each opaque ID to its own playback route. When a stream is
/// opened, select that file if necessary and recheck it with `Transfer::link`.
///
/// # Errors
/// Returns an error if metadata, a matching file or a verified mapping is missing.
pub fn streams(
    state: &State,
    target: Target<'_>,
    mut register: impl FnMut(FileId) -> String,
) -> Result<Vec<Stream>, ChoiceError> {
    let choices = matching(state, target)?;
    Ok(choices
        .into_iter()
        .map(|(path, file)| {
            let mut stream = Stream::new(StreamSource::Url {
                url: register(file.id().clone()),
            });
            stream.title = Some(path.to_owned());
            stream
        })
        .collect())
}

/// Resolve a release that has already been chosen by the viewer.
///
/// # Errors
/// Reject pending transfers, ambiguous matches and files without a proven link.
pub fn unique_file<'a>(state: &'a State, target: Target<'_>) -> Result<&'a FileId, ChoiceError> {
    let choices = matching(state, target)?;
    let [(_, file)] = choices.as_slice() else {
        return Err(ChoiceError::Ambiguous);
    };
    Ok(file.id())
}

fn matching<'a>(
    state: &'a State,
    target: Target<'_>,
) -> Result<Vec<(&'a str, &'a File)>, ChoiceError> {
    let files = match state {
        State::Pending(_) => return Err(ChoiceError::Pending),
        State::NeedsSelection(files) => files,
        State::Available(files) => files,
    };
    // An unavailable exact match must still take precedence over another season's basename.
    let mut choices = candidates(files.iter().map(|file| (file.path(), file)), target)?;
    let mut labels = HashSet::new();
    if choices
        .iter()
        .any(|(path, _)| !labels.insert(normalize(path)))
    {
        return Err(ChoiceError::Ambiguous);
    }
    if matches!(state, State::Available(_)) {
        let blocked = choices.iter().any(|(_, file)| file.is_blocked());
        choices.retain(|(_, file)| file.can_link());
        if choices.is_empty() {
            return Err(if blocked {
                ChoiceError::Blocked
            } else {
                ChoiceError::UnverifiedMapping
            });
        }
    }
    Ok(choices)
}

fn normalize(path: &str) -> String {
    path.trim_start_matches(['/', '\\']).replace('\\', "/")
}

fn episode(path: &str) -> Option<u32> {
    let name = path
        .rsplit(['/', '\\'])
        .next()?
        .strip_prefix("[SubsPlease] ")?;
    let (_, suffix) = name.rsplit_once(" - ")?;
    let (token, _) = suffix.split_once(" (")?;
    let digits = match token.split_once('v') {
        Some((number, version))
            if !version.is_empty() && version.bytes().all(|b| b.is_ascii_digit()) =>
        {
            number
        }
        Some(_) => return None,
        None => token,
    };
    digits
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| digits.parse().ok())?
}

fn candidates<'a, T>(
    files: impl Iterator<Item = (&'a str, T)>,
    requested: Target<'_>,
) -> Result<Vec<(&'a str, T)>, ChoiceError> {
    let mut videos: Vec<_> = files
        .filter(|(path, _)| {
            path.rsplit_once('.').is_some_and(|(_, ext)| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "mkv" | "mp4" | "avi" | "webm" | "m4v" | "mov" | "ts" | "m2ts"
                )
            })
        })
        .collect();
    if let Target::SubsPleaseEpisode(number) = requested {
        videos.retain(|(path, _)| episode(path) == Some(number));
    }
    if let Target::Path(path) = requested {
        let target = normalize(path);
        if videos.iter().any(|(path, _)| normalize(path) == target) {
            videos.retain(|(path, _)| normalize(path) == target);
        } else {
            videos.retain(|(path, _)| {
                normalize(path).rsplit('/').next() == target.rsplit('/').next()
            });
        }
    }
    if videos.is_empty() {
        return Err(ChoiceError::NoMatch);
    }
    Ok(videos)
}

#[cfg(test)]
mod tests {
    use super::*;
    use debrid::{File, Selection};
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn matching_preserves_file_ids_across_pack_permutations(
            ids in prop::collection::btree_set(any::<u64>(), 2..24)
                .prop_map(Vec::from_iter).prop_shuffle(),
            episode in 1u16..1000,
        ) {
            let name = format!("[SubsPlease] Show - {episode:02} (1080p).mkv");
            let paths: Vec<_> = ids.iter().map(|id| format!("/{id}/{name}")).collect();
            let index = usize::from(episode) % ids.len();
            let exact = format!("{}\\{name}", ids[index]);
            let files: Vec<_> = ids.iter().zip(&paths)
                .map(|(&id,path)| File::fixture(id,path,Selection::Unselected)).collect();
            let wanted = files[index].id().clone();
            let state = State::NeedsSelection(files.clone());
            for target in [Target::Path(&name), Target::SubsPleaseEpisode(episode.into())] {
                prop_assert_eq!(unique_file(&state,target).err(),Some(ChoiceError::Ambiguous));
                let mut registered = Vec::new();
                let choices = streams(&state, target, |id| {
                    registered.push(id);
                    format!("https://example.invalid/{}", registered.len())
                }).unwrap();
                prop_assert!(registered.iter().eq(files.iter().map(File::id)));
                prop_assert!(choices.iter().map(|s| s.title.as_ref()).eq(paths.iter().map(Some)));
            }
            let selected = (index + 1) % files.len();
            let mut available = files;
            available[selected] = File::fixture(ids[selected], &paths[selected], Selection::Selected);
            let result = streams(&State::Available(available), Target::Path(&exact),
                |_| panic!("registered a different season"));
            prop_assert_eq!(result.unwrap_err(), ChoiceError::UnverifiedMapping);
            let mut registered = Vec::new();
            streams(&state, Target::Path(&exact), |id| {
                registered.push(id);
                "https://example.invalid/play".to_owned()
            }).unwrap();
            prop_assert!(registered == [wanted]);
        }
    }

    #[test]
    fn indistinguishable_choices_do_not_register_routes() {
        let state = State::NeedsSelection(vec![
            File::fixture(1, "/S1/04.mkv", Selection::Unselected),
            File::fixture(2, "S1/04.mkv", Selection::Unselected),
        ]);
        let result = streams(&state, Target::AllVideos, |_| {
            panic!("registered ambiguous choice")
        });
        assert_eq!(result.unwrap_err(), ChoiceError::Ambiguous);
    }

    #[test]
    fn path_beats_basename_and_ties_keep_each_identity() {
        let files = [
            ("/A/04.mkv", 17),
            ("B/04.mkv", 4),
            ("04.srt", 9),
            ("05.MKV", 1),
        ];
        let choose = |target: Option<&str>| {
            candidates(
                files.into_iter(),
                target.map_or(Target::AllVideos, Target::Path),
            )
        };
        assert_eq!(choose(Some("B\\04.mkv")).unwrap(), [files[1]]);
        assert_eq!(choose(Some("04.mkv")).unwrap(), files[..2]);
        assert_eq!(choose(Some("missing.mkv")), Err(ChoiceError::NoMatch));
        assert_eq!(choose(None).unwrap(), [files[0], files[1], files[3]]);
    }

    #[test]
    fn episode_matches_only_the_release_token() {
        let one = "Season 1080/[SubsPlease] Show - 01v2 (1080p) [ABC12345].mkv";
        let files = [
            (one, 1),
            ("[SubsPlease] Show - 11 (1080p) [ABC12345].mkv", 11),
            ("[SubsPlease] Show - 01.5 (1080p).mkv", 2),
            ("[SubsPlease] Show - 01 (1080p).srt", 3),
            ("[SubsPlease] Show - 01v (1080p).mkv", 4),
        ];
        assert_eq!(
            candidates(files.into_iter(), Target::SubsPleaseEpisode(1)).unwrap(),
            [(one, 1)]
        );
    }
}
