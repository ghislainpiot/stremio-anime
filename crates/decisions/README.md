# decisions

Create a [Tokio client](src/lib.rs) with an OpenRouter key and a per-call
timeout. Keep instructions separate from evidence. Send only data you can
share with the provider.

- **Choose a candidate.** Pass 1–16 candidate references and descriptions
  to `Question::new`, then call `client.choose(model, question).await`.
  The model sees temporary labels and descriptions. A pick borrows the
  original candidate. `NoMatch` means all candidates conflict with the
  evidence. `Uncertain` means there is too little evidence.
- **Extract a record.** Call
  `client.structured::<Record>(ChatModel(name), task, text).await`.
  Derive `serde::Deserialize` and `schemars::JsonSchema` for the record.
  Use required fields and `#[serde(deny_unknown_fields)]`.

Each call sends at most one request. Limits are 64 KiB per JSON request,
256 KiB per decoded response and 512 output tokens for chat. Cancellation
can still incur a charge.

## Check live models

Set `OPENROUTER_API_KEY` and run from the repository root. The
[example](examples/live.rs) sends **nine billable requests** with fictional
titles and fails if any answer differs from the expected result.

```sh
devenv shell -- cargo build -p decisions --example live
DECISION_MODEL=typesafe/jev-1.14 CHAT_MODEL=openai/gpt-4.1-mini target/debug/examples/live
```
