use super::*;
use crate::Choice;
use axum::body::Body;
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use futures_util::stream;
use proptest::prelude::*;
use std::sync::Arc;
use std::{future, io, iter, ptr};
use tokio::sync::Notify;
use tokio::{net::TcpListener, time};

fn native(label: &str) -> Value {
    json!({"answers":{"pick":{"type":"choice","choice":label}}})
}

fn chat(content: &Value) -> Value {
    json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":content.to_string()}}]})
}

proptest! {
    #[test]
    fn each_label_identifies_the_original_object(
        ids in prop::collection::btree_set(any::<u64>(), 1..=16).prop_map(Vec::from_iter).prop_shuffle(),
        text in "x.{0,24}",
        bad in "(c0[0-9]+|C[0-9]+| .+|[0-9]+|other.*)",
    ) {
        let question = || Question::new("pick", "state", ids.iter().map(|id| (id, text.as_str()))).unwrap();
        for (i, id) in ids.iter().enumerate() {
            let label = format!("c{i}");
            let (key, evidence) = decode_native(native(&label)).unwrap();
            let pick: Pick = decode_chat(chat(&json!({"choice":label}))).unwrap();
            for answer in [question().resolve(&key, evidence), question().resolve(&pick.choice, Evidence::Structured)] {
                prop_assert!(matches!(answer.unwrap().choice, Choice::Pick(actual) if ptr::eq(actual, id)));
            }
        }
        prop_assert!(matches!(question().resolve(&bad, Evidence::Structured), Err(Error::Malformed)));
        prop_assert_eq!(question().options.len(), ids.len()+2);
        prop_assert_eq!(question().resolve("no_match", Evidence::Structured).unwrap().choice, Choice::NoMatch);
        prop_assert_eq!(question().resolve("uncertain", Evidence::Structured).unwrap().choice, Choice::Uncertain);
    }

    #[test]
    fn only_selected_probability_counts(value in any::<f64>(), confidence in 0.0..=1.0, score in 0.0..=1.0) {
        prop_assert_eq!(Probability::try_from(value).is_ok(), value.is_finite() && value == value.clamp(0.0, 1.0));
        let mut reply = native("c0");
        let answer = &mut reply["answers"]["pick"];
        answer["confidence"] = json!(confidence);
        answer["probabilities"] = json!({"c1":confidence});
        prop_assert_eq!(decode_native(reply.clone()).unwrap().1, Evidence::Native(None));
        reply["answers"]["pick"]["probabilities"]["c0"] = json!(score);
        prop_assert_eq!(decode_native(reply).unwrap().1, Evidence::Native(Some(Probability(score))));
    }

    #[test]
    fn bounded_questions(count in 0usize..64) {
        prop_assert_eq!(Question::new("pick","state",iter::repeat_n((&1,"a"),count)).is_ok(), (1..=16).contains(&count));
    }
}

#[test]
fn malformed_and_refused_answers_are_never_negative_matches() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.1, 1.1] {
        assert!(Probability::try_from(value).is_err());
    }
    for value in [0.0, 1.0] {
        assert_eq!(Probability::try_from(value).unwrap().get(), value);
    }
    for bad in [
        json!({"type":"score"}),
        json!({"type":"choice","choice":"c0","probabilities":{"c0":1.1}}),
    ] {
        assert!(matches!(
            decode_native(json!({"answers":{"pick":bad}})),
            Err(Error::Malformed)
        ));
    }
    assert!(matches!(
        decode_native(json!({"answers":{"pick":{"type":"refusal"}}})),
        Err(Error::Refused)
    ));
    let mut reply = chat(&json!({"choice":"c0","extra":1}));
    assert!(matches!(
        decode_chat::<Pick>(reply.clone()),
        Err(Error::Malformed)
    ));
    reply["choices"][0]["finish_reason"] = json!("length");
    assert!(matches!(
        decode_chat::<Pick>(reply.clone()),
        Err(Error::Incomplete)
    ));
    reply["choices"][0]["message"]["refusal"] = json!("private");
    assert!(matches!(decode_chat::<Pick>(reply), Err(Error::Refused)));
    assert!(matches!(
        decode_chat::<Pick>(json!({"choices":[{"error":{}}]})),
        Err(Error::Provider)
    ));
}

async fn local(app: Router) -> Client {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = Client::new("secret", Duration::from_secs(5)).unwrap();
    client.base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    client
}

const NATIVE: Model<'static> = Model::Decisions("native");
const CHAT: ChatModel<'static> = ChatModel("chat");

fn question(id: &u32) -> Question<'_, 'static, u32> {
    Question::new("pick", "season 2", [(id, "c1"), (&9, "no_match")]).unwrap()
}

#[tokio::test]
async fn both_protocols_use_the_same_labels_and_keep_ids_local() {
    let criteria = json!({"c0":"c1","c1":"no_match","no_match":"All candidates conflict with the evidence","uncertain":"Insufficient evidence to decide"});
    let expected = criteria.clone();
    let app = Router::new().route("/alpha/decisions", post(async move |headers:HeaderMap, Json(body):Json<Value>| {
        assert_eq!(headers["authorization"],"Bearer secret");
        assert_eq!(body, json!({"model":"native","state":"season 2","questions":{"pick":{"type":"choice","instructions":"pick","criteria":expected}}}));
        Json(native("c0"))
    })).route("/v1/chat/completions", post(async move |Json(body):Json<Value>| {
        assert_eq!(body["provider"]["require_parameters"],true);
        let format = &body["response_format"]["json_schema"];
        assert_eq!(format["strict"],true);
        let schema = &format["schema"];
        assert_eq!(schema["additionalProperties"],false);
        if schema["properties"].get("choice").is_some() {
            assert_eq!(schema["properties"]["choice"]["enum"],json!(["c0","c1","no_match","uncertain"]));
            let context: Value = serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
            assert_eq!(context["options"],criteria);
            Json(chat(&json!({"choice":"c0"})))
        } else {
            assert_eq!(schema["required"],json!(["episode"]));
            Json(chat(&json!({"episode":4})))
        }
    }));
    let client = local(app).await;
    for model in [NATIVE, Model::Chat(CHAT)] {
        let answer = client.choose(model, question(&123456)).await.unwrap();
        assert_eq!(answer.choice, Choice::Pick(&123456));
        assert_eq!(
            answer.evidence,
            match model {
                Model::Chat(_) => Evidence::Structured,
                Model::Decisions(_) => Evidence::Native(None),
            }
        );
    }
    #[derive(Deserialize, schemars::JsonSchema)]
    #[serde(deny_unknown_fields)]
    struct Record {
        episode: u16,
    }
    let record: Record = client.structured(CHAT, "extract", "E04").await.unwrap();
    assert_eq!(record.episode, 4);
}

#[tokio::test]
async fn status_and_size_limits_do_not_expose_provider_text() {
    use axum::response::IntoResponse;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let client = local(Router::new().route(
        "/alpha/decisions",
        post(async move || {
            match calls.fetch_add(1, Ordering::Relaxed) {
                0 => (
                    StatusCode::TOO_MANY_REQUESTS,
                    [("retry-after", "7")],
                    "private",
                )
                    .into_response(),
                1 => Json(json!({"error":{"message":"private"}})).into_response(),
                _ => Body::from_stream(stream::iter([
                    Ok::<_, io::Error>(vec![b' '; RESPONSE_LIMIT]),
                    Ok(vec![b' ']),
                ]))
                .into_response(),
            }
        }),
    ))
    .await;
    let large = "a".repeat(REQUEST_LIMIT);
    let q = Question::new("pick", &large, [(&1, "option")]).unwrap();
    assert!(matches!(
        client.choose(NATIVE, q).await,
        Err(Error::TooLarge)
    ));
    let error = client.choose(NATIVE, question(&1)).await.unwrap_err();
    assert!(
        matches!(error, Error::Http {status:StatusCode::TOO_MANY_REQUESTS, retry_after:Some(d)} if d == Duration::from_secs(7))
    );
    let diagnostic = format!("{error:?} {error}");
    assert!(!diagnostic.contains("private") && !diagnostic.contains("secret"));
    assert!(matches!(
        client.choose(NATIVE, question(&1)).await,
        Err(Error::Provider)
    ));
    assert!(matches!(
        client.choose(NATIVE, question(&1)).await,
        Err(Error::TooLarge)
    ));
    assert_eq!(count.load(Ordering::Relaxed), 3);
}

#[tokio::test]
async fn pending_calls_are_independent_and_cancellable() {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let signal = started.clone();
    let gate = release.clone();
    let client = local(Router::new().route(
        "/alpha/decisions",
        post(async move |Json(body): Json<Value>| {
            if body["model"] == "slow" {
                signal.notify_one();
                gate.notified().await;
            }
            Json(native("c0"))
        }),
    ))
    .await;
    let slow = || {
        let client = client.clone();
        tokio::spawn(async move { client.choose(Model::Decisions("slow"), question(&1)).await })
    };
    let first = slow();
    time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    assert_eq!(
        client.choose(NATIVE, question(&2)).await.unwrap().choice,
        Choice::Pick(&2)
    );
    release.notify_one();
    assert_eq!(first.await.unwrap().unwrap().choice, Choice::Pick(&1));
    let cancelled = slow();
    time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    cancelled.abort();
    assert!(cancelled.await.unwrap_err().is_cancelled());
    assert_eq!(
        client.choose(NATIVE, question(&3)).await.unwrap().choice,
        Choice::Pick(&3)
    );
}

#[tokio::test]
async fn deadline_includes_a_stalled_response_body() {
    let started = Arc::new(Notify::new());
    let signal = started.clone();
    let client = local(Router::new().route(
        "/alpha/decisions",
        post(async move || {
            Body::from_stream(stream::once(async move {
                signal.notify_one();
                future::pending::<Result<String, io::Error>>().await
            }))
        }),
    ))
    .await;
    let call = tokio::spawn(async move { client.choose(NATIVE, question(&1)).await });
    time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    time::pause();
    time::advance(Duration::from_secs(6)).await;
    assert!(matches!(call.await.unwrap(), Err(Error::Timeout)));
}
