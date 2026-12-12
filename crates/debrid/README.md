# debrid

Create one [`Client::new(provider, token, budget)`](src/lib.rs) per account
in Tokio. Clones share connections and submissions. Each operation's budget
includes lock waits, retries and polling.

## From magnet to playback link

1. Parse `value.parse::<debrid::Magnet>()`. For a read-only TorBox cache
   check, call `client.cache(magnet.hash()).await`. Real-Debrid returns
   `Cache::Unsupported`.
2. Call `client.submit(magnet).await` to add a transfer. Keep the handle.
   Use `transfer.inspect().await` for one check or `transfer.wait().await`
   to poll. After a timeout, inspect the same transfer again.
3. Use [anime-playback](../anime-playback/README.md) to offer file choices.
   For `State::NeedsSelection`, call `transfer.select(&ids).await` with the
   files to download. TorBox skips selection. Wait again if pending.
4. For `State::Available`, check `file.can_link()` and call
   `transfer.link(file.id()).await`. Keep this temporary URL private.

Select one file for Real-Debrid playback. The client returns
`UnverifiedMapping` unless it can match one selected file to one link.

## Diagnose a transfer

Use a `tracing` subscriber at INFO. Check `event=debrid.operation` for
`pending`, `polls` and `elapsed_ms` on stalls or `phase`, `kind`,
`http_status` and `retry_after_ms` on failures. Use `debrid=debug`
to group attempts by `request_id`.

If `outcome_unknown` is true, check the account before another write.
The client blocks repeat submissions for that hash. For selection, repeat
the same choice to check provider state without another write. These
safeguards apply to clones and end when the process exits.
