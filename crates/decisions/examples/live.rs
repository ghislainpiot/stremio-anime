//! Nine opt-in requests using only fictional titles.
use decisions::{ChatModel, Choice, Client, Evidence, Model, Question};
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::Deserialize;
use std::{
    env,
    error::Error,
    time::{Duration, Instant},
};

#[derive(Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
struct Release {
    #[serde(deserialize_with = "Deserialize::deserialize")]
    #[schemars(schema_with = "nullable_number")]
    season: Option<u16>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    #[schemars(schema_with = "nullable_number")]
    episode: Option<u16>,
}

// A missing key is a protocol error. An explicit null means unknown.
fn nullable_number(generator: &mut SchemaGenerator) -> Schema {
    generator.subschema_for::<Option<u16>>()
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .init();
    let client = Client::new(&env::var("OPENROUTER_API_KEY")?, Duration::from_secs(30))?;
    let native = env::var("DECISION_MODEL")?;
    let chat = env::var("CHAT_MODEL")?;
    if native.trim().is_empty() || chat.trim().is_empty() {
        return Err("set both model names".into());
    }
    let first = (&101, "Cloud Post Office season 1");
    let second = (&205, "Cloud Post Office season 2");
    let task = "Match the exact series and season using only the supplied evidence. Pick the matching option. Choose no_match if every option conflicts. Choose uncertain if the requested season is unknown.";
    let mut passed = 0;
    for (name, model) in [
        (&native, Model::Decisions(&native)),
        (&chat, Model::Chat(ChatModel(&chat))),
    ] {
        for (case, target, options, expected) in [
            ("match", "season 2", [first, second], Choice::Pick(second.0)),
            (
                "reversed",
                "season 2",
                [second, first],
                Choice::Pick(second.0),
            ),
            ("absent", "season 3", [first, second], Choice::NoMatch),
            (
                "unknown",
                "season unknown",
                [first, second],
                Choice::Uncertain,
            ),
        ] {
            let context = format!("Cloud Post Office {target}");
            let question = Question::new(task, &context, options)?;
            let start = Instant::now();
            let result = client.choose(model, question).await;
            println!(
                "{name} {case} {:?} expected={expected:?} observed={result:?}",
                start.elapsed()
            );
            if let Ok(answer) = result {
                if matches!(answer.evidence, Evidence::Native(None)) {
                    println!("Selected probability unavailable");
                }
                passed += usize::from(answer.choice == expected);
            }
        }
    }
    let start = Instant::now();
    let expected = Release {
        season: Some(2),
        episode: Some(4),
    };
    let result = client
        .structured::<Release>(
            ChatModel(&chat),
            "Extract the season and episode. Use null for unknown numbers.",
            "Cloud Post Office S02E04",
        )
        .await;
    println!(
        "{chat} extraction {:?} expected={expected:?} observed={result:?}",
        start.elapsed()
    );
    passed += usize::from(result.is_ok_and(|release| release == expected));
    println!("{passed}/9 passed");
    if passed != 9 {
        return Err("live acceptance failed".into());
    }
    Ok(())
}

#[test]
fn release_requires_both_keys_but_accepts_null() {
    let schema = schemars::schema_for!(Release);
    assert_eq!(
        schema.as_value()["required"],
        serde_json::json!(["season", "episode"])
    );
    assert!(serde_json::from_str::<Release>(r#"{"season":2}"#).is_err());
    assert!(serde_json::from_str::<Release>(r#"{"season":2,"episode":null}"#).is_ok());
}
