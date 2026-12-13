# anime-playback

Call [`streams(&state, target, register)`](src/lib.rs) with a
[debrid transfer](../debrid/README.md) in `NeedsSelection` or `Available`.
Each eligible file produces a Stremio stream labeled with its path.

- `Target::AllVideos` lists video files.
- `Target::Path` prefers an exact path even if that file is unavailable.
- `Target::SubsPleaseEpisode` matches an episode number in SubsPlease filenames.

Duplicate normalized paths return `ChoiceError::Ambiguous` before registration.

In `register`, store the transfer and file ID together and return an opaque
playback URL. The add-on handles that route. Wait until the viewer opens
the stream to select the file if necessary and request its temporary link.

Use `unique_file` when the viewer has already chosen a release. It requires
one eligible match and returns the transfer's scoped file ID.
