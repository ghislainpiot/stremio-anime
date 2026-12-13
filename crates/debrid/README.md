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
   to poll. If the next poll exceeds the budget, the result is
   `State::Pending(reason)`. An incomplete HTTP read can still time out.
   In either case, inspect the same transfer again.
3. Use [anime-playback](../anime-playback/README.md) to offer file choices.
   For `State::NeedsSelection`, call `transfer.select(&ids).await` with the
   files to download. TorBox skips selection. Wait again if pending.
4. For `State::Available`, check `file.can_link()` and call
   `transfer.link(file.id()).await`. Keep this temporary URL private.

Select one file for Real-Debrid playback. The client returns
`UnverifiedMapping` unless it can match one selected file to one link.

## Check availability

Use `provider.supports_lookup()` and `provider.supports_cached_only()`
independently. For TorBox, `client.cache_batch(&hashes)` checks up to 16
hashes in one request. Only a successful report establishes a miss.
A cache hit does not establish file identity or readiness. TorBox can report
`checking` while it verifies the download. The client returns
`Pending::Processing` until the file is present or the state changes.

Use `client.submit_with(magnet, SubmitPolicy::CachedOnly)` to require a
cached copy on creation. A definite refusal returns `Kind::NotCached`.
The client never retries it as a download. Ordinary `submit` allows a
download. Both policies share one submission per account and hash.

Use `client.known(hash)` to read the local ledger without claiming a
submission. Use `transfer.inspect_once()` for a single read without
retries or queue scans. To check for queue promotion, use `inspect()`.
Store `transfer.reference()` for a resume action. If
`client.resume(hash, reference)` returns `None`, the original handle
is gone. Request a new choice from the user.

## Diagnose a transfer

Use a `tracing` subscriber at INFO. Check `event=debrid.operation` for
`pending`, `polls` and `elapsed_ms` on stalls or `phase`, `kind`,
`http_status` and `retry_after_ms` on failures. Use `debrid=debug`
to group attempts by `request_id`.

If `outcome_unknown` is true, check the account before another write.
The client blocks repeat submissions for that hash. For selection, repeat
the same choice to check provider state without another write. These
safeguards apply to clones and end when the process exits.
