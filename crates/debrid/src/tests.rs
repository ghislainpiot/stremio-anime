use super::*;
use axum::{
    Router,
    body::Bytes,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    serve,
};
use serde_json::{Value, json};
use std::{collections::VecDeque, io, sync::Mutex as SyncMutex};
use tokio::net::TcpListener;
use tracing::subscriber;

const HASH: &str = "60d45cea77cd4ff9f86c9ee42af6925ec917085f";
fn magnet() -> Magnet {
    format!("magnet:?xt=urn:btih:{HASH}&dn=private-title")
        .parse()
        .unwrap()
}

struct Step {
    path: &'static str,
    status: u16,
    body: Value,
    expected: Option<&'static str>,
}

fn step(path: &'static str, body: Value) -> Step {
    Step {
        path,
        status: 200,
        body,
        expected: None,
    }
}
fn tb(path: &'static str, data: Value) -> Step {
    let mut body = json!({"success":true});
    body["data"] = data;
    step(path, body)
}

async fn mock(provider: Provider, script: Vec<Step>) -> (Client, Arc<SyncMutex<VecDeque<Step>>>) {
    let queue = Arc::new(SyncMutex::new(VecDeque::from(script)));
    let steps = queue.clone();
    let handler = move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
        let steps = steps.clone();
        async move {
            let mut steps = steps.lock().unwrap();
            let expected = steps.front().expect("unexpected extra request");
            assert_eq!(format!("{method} {}", uri.path()), expected.path);
            if uri.path() == "/requestdl" {
                assert!(uri.query().unwrap().contains("token=private-token"));
            } else {
                assert_eq!(headers["authorization"], "Bearer private-token");
            }
            if let Some(value) = expected.expected {
                if method == Method::GET {
                    assert!(uri.query().unwrap().contains(value));
                } else {
                    assert_eq!(body.as_ref(), value.as_bytes());
                }
            }
            let response = steps.pop_front().unwrap();
            let status = StatusCode::from_u16(response.status).unwrap();
            if status == StatusCode::NO_CONTENT {
                return status.into_response();
            }
            let mut reply: Response = (status, response.body.to_string()).into_response();
            if response.status == 429 {
                reply
                    .headers_mut()
                    .insert("retry-after", "60".parse().unwrap());
            }
            reply
        }
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = Client::with_builder(
        provider,
        "private-token".to_owned(),
        Duration::from_secs(5),
        ClientBuilder::new().no_proxy(),
    )
    .unwrap();
    Arc::get_mut(&mut client.account).unwrap().base =
        format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        serve(listener, Router::new().fallback(handler))
            .await
            .unwrap();
    });
    (client, queue)
}

fn rd(status: &str, selected: [u8; 2], links: &[&str]) -> Step {
    step(
        "GET /torrents/info/R1",
        json!({"status":status,"files":[
        {"id":4,"path":"/episode-01.mkv","bytes":1000,"selected":selected[0]},
        {"id":8,"path":"/episode-02.mkv","bytes":900,"selected":selected[1]},
        {"id":9,"path":"/episode-01.srt","bytes":20,"selected":0}
    ],"links":links}),
    )
}
fn waiting() -> Step {
    rd("waiting_files_selection", [0, 0], &[])
}
fn selected() -> Step {
    rd("downloaded", [0, 1], &["https://host.invalid/a"])
}
fn selection(ids: &'static str) -> Step {
    Step {
        status: 204,
        expected: Some(ids),
        ..step("POST /torrents/selectFiles/R1", Value::Null)
    }
}

#[tokio::test]
async fn selection_is_explicit_scoped_and_serialized() {
    let (client, steps) = mock(
        Provider::RealDebrid,
        vec![
            step("POST /torrents/addMagnet", json!({"id":"R1"})),
            waiting(),
            waiting(),
            selection("files=8"),
            selected(),
            selected(),
            selected(),
            selected(),
            Step {
                expected: Some("link=https%3A%2F%2Fhost.invalid%2Fa"),
                ..step(
                    "POST /unrestrict/link",
                    json!({"download":"https://cdn.invalid/private-link"}),
                )
            },
        ],
    )
    .await;
    assert_eq!(
        client.cache(magnet().hash()).await.unwrap(),
        Cache::Unsupported
    );
    let (logs, _guard) = capture();
    let (a, b) = tokio::join!(client.submit(magnet()), client.submit(magnet()));
    let (a, b) = (a.unwrap(), b.unwrap());
    client.submit(magnet()).await.unwrap();
    let events = logs.events();
    assert_eq!(events.len(), 3);
    assert!(events.iter().any(|e| e["fields"]["submission"] == "joined"));
    assert_eq!(events[2]["fields"]["submission"], "reused");
    let State::NeedsSelection(files) = a.inspect().await.unwrap() else {
        panic!()
    };
    assert_eq!(files.len(), 3);
    assert_eq!(files[2].bytes(), Some(20));
    let one = [files[1].id().clone()];
    let other = Transfer::new(
        client.account,
        TransferId::Active("R2".into()),
        magnet().hash(),
    );
    assert!(matches!(
        other.select(&one).await,
        Err(Error {
            kind: Kind::InvalidSelection,
            ..
        })
    ));
    assert!(a.select(&[]).await.is_err());
    assert!(a.select(&[one[0].clone(), one[0].clone()]).await.is_err());
    let (x, y) = tokio::join!(a.select(&one), b.select(&one));
    assert!(matches!(x, Ok(State::Available(_))));
    assert!(y.is_ok());
    assert!(matches!(
        b.select(&[files[0].id().clone()]).await,
        Err(Error {
            kind: Kind::Conflict,
            ..
        })
    ));
    let link = b.link(&one[0]).await.unwrap();
    assert_eq!(link.as_str(), "https://cdn.invalid/private-link");
    assert!(!format!("{link:?}").contains("private"));
    assert!(steps.lock().unwrap().is_empty());
}

#[tokio::test]
async fn explicit_pack_download_does_not_imply_link_order() {
    let pack = || rd("downloaded", [1, 1], &["b", "a"]);
    let (client, steps) = mock(
        Provider::RealDebrid,
        vec![
            waiting(),
            waiting(),
            selection("files=4%2C8"),
            pack(),
            pack(),
        ],
    )
    .await;
    let transfer = Transfer::new(
        client.account,
        TransferId::Active("R1".into()),
        magnet().hash(),
    );
    let State::NeedsSelection(files) = transfer.inspect().await.unwrap() else {
        panic!()
    };
    let State::Available(files) = transfer
        .select(&[files[1].id().clone(), files[0].id().clone()])
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(files.iter().all(|f| !f.can_link()));
    assert_eq!(
        transfer.link(files[0].id()).await.unwrap_err().kind,
        Kind::UnverifiedMapping
    );
    assert!(steps.lock().unwrap().is_empty());
}

#[tokio::test]
async fn torbox_checks_readiness_and_rechecks_identity() {
    let info = |files: Value| {
        tb(
            "GET /mylist",
            json!({"download_present":true,"download_state":"cached","files":files}),
        )
    };
    let a = json!({"id":11,"name":"episode-01.mkv","size":1024});
    let b = json!({"id":18,"name":"episode-04.mp4","size":1000});
    let (client, steps) = mock(
        Provider::TorBox,
        vec![
            tb("GET /checkcached", json!({})),
            tb("GET /checkcached", json!({HASH:{"hash":HASH}})),
            tb("POST /createtorrent", json!({"torrent_id":77})),
            tb(
                "GET /mylist",
                json!({"download_state":"checking","download_present":false,"files":null}),
            ),
            tb(
                "GET /mylist",
                json!({"download_state":"completed","download_present":false,"files":null}),
            ),
            info(json!([a, b])),
            info(json!([b, a])),
            Step {
                expected: Some("torrent_id=77&file_id=18"),
                ..tb("GET /requestdl", json!("https://cdn.invalid/04"))
            },
            info(json!([{"id":18,"name":"changed.mkv","size":1000}])),
        ],
    )
    .await;
    assert_eq!(client.cache(magnet().hash()).await.unwrap(), Cache::Miss);
    assert_eq!(client.cache(magnet().hash()).await.unwrap(), Cache::Hit);
    let t = client.submit(magnet()).await.unwrap();
    for _ in 0..2 {
        assert!(matches!(
            t.inspect().await,
            Ok(State::Pending(Pending::Processing))
        ));
    }
    let State::Available(files) = t.inspect().await.unwrap() else {
        panic!()
    };
    assert!(matches!(
        t.select(&[]).await,
        Err(Error {
            kind: Kind::Unsupported,
            ..
        })
    ));
    assert_eq!(
        t.link(files[1].id()).await.unwrap().as_str(),
        "https://cdn.invalid/04"
    );
    assert_eq!(
        t.link(files[1].id()).await.unwrap_err().kind,
        Kind::InvalidSelection
    );
    assert!(steps.lock().unwrap().is_empty());
}

#[tokio::test]
async fn uncertain_submission_is_not_replayed() {
    let (client, steps) = mock(
        Provider::RealDebrid,
        vec![Step {
            status: 503,
            ..step("POST /torrents/addMagnet", Value::Null)
        }],
    )
    .await;
    let (logs, _guard) = capture();
    for _ in 0..2 {
        let Err(error) = client.submit(magnet()).await else {
            panic!()
        };
        assert!(error.outcome_unknown);
        assert_eq!(error.http_status, Some(503));
    }
    let events = logs.events();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["fields"]["submission"], "created");
    assert_eq!(events[1]["fields"]["submission"], "blocked");
    assert_eq!(events[1]["fields"]["attempts"], 0);
    assert_ne!(
        events[0]["fields"]["request_id"],
        events[1]["fields"]["request_id"]
    );
    assert!(steps.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failures_are_distinct_and_diagnostics_are_private() {
    let denied = |status, code| Step {
        status,
        ..step(
            "GET /checkcached",
            json!({
                "success": false, "error": code, "detail": "private-detail", "data": "private-content"
            }),
        )
    };
    let (client, steps) = mock(
        Provider::TorBox,
        vec![
            denied(200, "AUTH_ERROR"),
            denied(429, "RATE_LIMIT_EXCEEDED"),
            denied(403, "PLAN_RESTRICTED_FEATURE"),
            denied(429, "ACTIVE_LIMIT"),
            denied(403, "private-data"),
        ],
    )
    .await;
    let (logs, _guard) = capture();
    let error = client.cache(magnet().hash()).await.unwrap_err();
    assert_eq!(error.kind, Kind::Authentication);
    assert_eq!(error.api_code, Some("AUTH_ERROR"));
    let error = client.cache(magnet().hash()).await.unwrap_err();
    assert_eq!(error.kind, Kind::RateLimited);
    for expected in [Kind::PlanRestricted, Kind::ActiveLimit, Kind::AccessDenied] {
        assert_eq!(
            client.cache(magnet().hash()).await.unwrap_err().kind,
            expected
        );
    }
    assert!(!format!("{error:?}").contains("private"));
    let events = logs.events();
    assert_eq!(events.len(), 5);
    assert_eq!(events[2]["fields"]["kind"], "PlanRestricted");
    assert_eq!(events[3]["fields"]["kind"], "ActiveLimit");
    let fields = &events[1]["fields"];
    assert_eq!(events[1]["level"], "WARN");
    assert_eq!(fields["kind"], "RateLimited");
    assert!(fields["elapsed_ms"].is_number());
    assert!(fields["request_id"].is_number());
    assert_eq!(fields["phase"], "Cache");
    assert_eq!(fields["http_status"], 429);
    assert_eq!(fields["retry_after_ms"], 60000);
    assert_eq!(fields["attempts"], 1);
    assert!(steps.lock().unwrap().is_empty());
}

fn capture() -> (Arc<Log>, (subscriber::DefaultGuard, tracing::Dispatch)) {
    // A second dispatcher prevents concurrent subscriber-free tests from disabling this callsite.
    let other = tracing::Dispatch::new(tracing_subscriber::registry());
    let logs = Arc::new(Log::default());
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(logs.clone())
        .finish();
    let guard = subscriber::set_default(subscriber);
    (logs, (guard, other))
}

impl Log {
    fn events(&self) -> Vec<Value> {
        let output = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
        assert!(!output.contains("private"));
        assert!(!output.contains(HASH));
        output
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|event| event["fields"]["event"] == "debrid.operation")
            .collect()
    }
}

#[derive(Default)]
struct Log(SyncMutex<Vec<u8>>);
impl io::Write for &Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn cancelled_first_waiter_leaves_submission_running() {
    let (client, steps) = mock(
        Provider::RealDebrid,
        vec![step("POST /torrents/addMagnet", json!({"id":"R1"}))],
    )
    .await;
    // Poll once on this single-threaded runtime, then drop the waiting future.
    tokio::select! {
        biased;
        _ = client.submit(magnet())=>panic!("submission completed synchronously"),
        () = async {}=>{}
    }
    let mut completion = match client.submissions.lock().await.get(&magnet().hash()) {
        Some(Submission::Running(rx)) => rx.clone(),
        _ => panic!(),
    };
    completion.changed().await.unwrap();
    drop(completion);
    let hash = magnet().hash();
    let Known::Active(t) = client.known(hash).await else {
        panic!()
    };
    let generation = t.reference();
    drop(t);
    assert!(matches!(client.known(hash).await, Known::Active(_)));
    let resumed = client.resume(hash, generation).await.unwrap();
    assert!(client.submit(magnet()).await.unwrap().reference() == generation);
    drop(resumed);
    assert!(client.resume(hash, generation).await.is_none());
    assert!(steps.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn selection_queue_consumes_the_operation_budget() {
    let (client, steps) = mock(Provider::RealDebrid, vec![]).await;
    let transfer = Transfer::new(
        client.account,
        TransferId::Active("R1".into()),
        magnet().hash(),
    );
    let file = FileId {
        scope: transfer.0.scope,
        number: 1,
        path: "test".into(),
        bytes: None,
    };
    let _lock = transfer.0.selection.lock().await;
    let start = Instant::now();
    assert!(matches!(
        transfer.select(&[file]).await,
        Err(Error {
            kind: Kind::Deadline,
            outcome_unknown: false,
            ..
        })
    ));
    assert_eq!(start.elapsed(), Duration::from_secs(5));
    assert!(steps.lock().unwrap().is_empty());
}

#[tokio::test]
async fn transient_reads_retry_but_terminal_and_unknown_states_stop_polling() {
    let (client, steps) = mock(
        Provider::RealDebrid,
        vec![
            Step {
                status: 503,
                ..step("GET /torrents/info/R1", Value::Null)
            },
            rd("dead", [0, 0], &[]),
            rd("new-state", [0, 0], &[]),
        ],
    )
    .await;
    let transfer = Transfer::new(
        client.account,
        TransferId::Active("R1".into()),
        magnet().hash(),
    );
    for expected in [Kind::TransferFailed, Kind::UnknownState] {
        let Err(error) = transfer.wait().await else {
            panic!()
        };
        assert_eq!(error.kind, expected);
    }
    assert!(steps.lock().unwrap().is_empty());
}

#[tokio::test]
async fn lost_selection_acknowledgement_requires_reinspection() {
    let (client, steps) = mock(
        Provider::RealDebrid,
        vec![
            waiting(),
            waiting(),
            Step {
                status: 502,
                ..selection("files=8")
            },
            waiting(),
            selected(),
        ],
    )
    .await;
    let transfer = Transfer::new(
        client.account,
        TransferId::Active("R1".into()),
        magnet().hash(),
    );
    let State::NeedsSelection(files) = transfer.inspect().await.unwrap() else {
        panic!()
    };
    let ids = [files[1].id().clone()];
    for _ in 0..2 {
        assert!(matches!(
            transfer.select(&ids).await,
            Err(Error {
                outcome_unknown: true,
                ..
            })
        ));
    }
    assert!(matches!(
        transfer.select(&ids).await,
        Ok(State::Available(_))
    ));
    assert!(steps.lock().unwrap().is_empty());
}

#[tokio::test]
async fn selection_conflict_adopts_the_providers_confirmed_set() {
    let (client, steps) = mock(
        Provider::RealDebrid,
        vec![
            waiting(),
            waiting(),
            Step {
                status: 202,
                ..selection("files=4")
            },
            selected(),
            selected(),
        ],
    )
    .await;
    let t = Transfer::new(
        client.account,
        TransferId::Active("R1".into()),
        magnet().hash(),
    );
    let State::NeedsSelection(files) = t.inspect().await.unwrap() else {
        panic!()
    };
    assert!(matches!(
        t.select(&[files[0].id().clone()]).await,
        Err(Error {
            kind: Kind::Conflict,
            ..
        })
    ));
    assert!(matches!(
        t.select(&[files[1].id().clone()]).await,
        Ok(State::Available(_))
    ));
    assert!(steps.lock().unwrap().is_empty());
}

#[tokio::test]
async fn queued_torrent_uses_the_unique_active_id_and_rechecks_infection() {
    let info = |infected| Step {
        expected: Some("id=77"),
        ..tb(
            "GET /mylist",
            json!({"id":77,"hash":HASH,"download_present":true,"download_state":"cached",
            "files":[{"id":4,"name":"episode.mkv","infected":infected}]}),
        )
    };
    let (client, steps) = mock(
        Provider::TorBox,
        vec![
            tb("POST /createtorrent", json!({"queued_id":9,"hash":HASH})),
            tb("GET /mylist", json!([])),
            tb(
                "GET /mylist",
                json!([{"id":77,"hash":HASH},{"id":78,"hash":HASH}]),
            ),
            tb("GET /mylist", json!([{"id":77,"hash":HASH}])),
            info(false),
            info(true),
            info(true),
        ],
    )
    .await;
    let t = client.submit(magnet()).await.unwrap();
    assert!(matches!(
        t.inspect_once().await,
        Ok(State::Pending(Pending::Queued))
    ));
    assert!(matches!(
        t.inspect().await,
        Ok(State::Pending(Pending::Queued))
    ));
    drop(t);
    let t = client.submit(magnet()).await.unwrap();
    assert!(matches!(
        t.inspect().await,
        Err(Error {
            kind: Kind::Conflict,
            ..
        })
    ));
    let State::Available(files) = t.inspect().await.unwrap() else {
        panic!()
    };
    assert!(files[0].can_link());
    assert_eq!(
        t.link(files[0].id()).await.unwrap_err().kind,
        Kind::BlockedFile
    );
    let State::Available(files) = t.inspect().await.unwrap() else {
        panic!()
    };
    assert!(files[0].is_blocked() && !files[0].can_link());
    assert!(steps.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn submission_budget_includes_lock_and_shared_worker_waits() {
    let (client, steps) = mock(Provider::RealDebrid, vec![]).await;
    let mut map = client.submissions.lock().await;
    let start = Instant::now();
    assert!(matches!(
        client.submit(magnet()).await,
        Err(Error {
            kind: Kind::Deadline,
            outcome_unknown: false,
            ..
        })
    ));
    assert_eq!(start.elapsed(), Duration::from_secs(5));
    let (_sender, rx) = watch::channel(None);
    map.insert(magnet().hash(), Submission::Running(rx));
    drop(map);
    assert!(matches!(
        client.submit(magnet()).await,
        Err(Error {
            kind: Kind::Deadline,
            outcome_unknown: true,
            ..
        })
    ));
    assert_eq!(start.elapsed(), Duration::from_secs(10));
    assert!(steps.lock().unwrap().is_empty());
}

#[test]
fn summaries_report_final_state_and_deadline_phase() {
    let (logs, _guard) = capture();
    let call = |phase| Call::new(Provider::RealDebrid, phase, Duration::from_secs(1));
    call(Phase::Select)
        .finish_state(Ok(State::Pending(Pending::Queued)))
        .unwrap();
    let mut wait = call(Phase::Inspect);
    wait.pending = Some(Pending::Metadata);
    wait.finish_state(Ok(State::Available(vec![]))).unwrap();
    let _ =
        call(Phase::Link).finish::<()>(Err(Error::new(Phase::Inspect, Kind::Deadline)), "ready");
    let events = logs.events();
    assert_eq!(events[0]["fields"]["pending"], "Queued");
    assert!(events[1]["fields"].get("pending").is_none());
    assert_eq!(events[2]["fields"]["phase"], "Inspect");
    assert_eq!(events[2]["fields"]["operation"], "Link");
}

#[tokio::test]
async fn cache_misses_require_a_complete_consistent_report() {
    let other = "0123456789012345678901234567890123456789";
    let (client, steps) = mock(Provider::TorBox, vec![
        Step {expected:Some("hash=60d45cea77cd4ff9f86c9ee42af6925ec917085f&hash=0123456789012345678901234567890123456789"),
            ..tb("GET /checkcached", json!({HASH:{"hash":HASH.to_uppercase()}}))},
        tb("GET /checkcached",json!({other:{"hash":other}})),
        tb("GET /checkcached",json!({HASH:{"hash":other}})),
        Step {status:206,..tb("GET /checkcached",json!({}))},
        Step {status:503,..tb("GET /checkcached",json!({}))},
    ]).await;
    let hash = magnet().hash();
    let hits = client
        .cache_batch(&[hash, other.parse().unwrap()])
        .await
        .unwrap();
    assert!(hits == HashSet::from([hash]));
    for kind in [
        Kind::Malformed,
        Kind::Malformed,
        Kind::Malformed,
        Kind::Provider,
    ] {
        assert_eq!(client.cache(hash).await.unwrap_err().kind, kind);
    }
    assert!(client.cache_batch(&[hash; MAX_BATCH + 1]).await.is_err());
    assert!(steps.lock().unwrap().is_empty());
}

#[tokio::test]
async fn only_a_guarded_documented_refusal_is_a_cache_miss() {
    use SubmitPolicy::{AllowDownload, CachedOnly};
    let refusal = |status, code| Step {
        status,
        ..step("POST /createtorrent", json!({"success":false,"error":code}))
    };
    let (client, steps) = mock(
        Provider::TorBox,
        vec![
            refusal(404, "DOWNLOAD_NOT_FOUND"),
            refusal(400, "DOWNLOAD_NOT_CACHED"),
            refusal(404, "DOWNLOAD_NOT_CACHED"),
            refusal(404, "DOWNLOAD_NOT_CACHED"),
        ],
    )
    .await;
    for (policy, kind) in [
        (CachedOnly, Kind::Provider),
        (CachedOnly, Kind::Provider),
        (AllowDownload, Kind::Provider),
        (CachedOnly, Kind::NotCached),
    ] {
        let Err(error) = client.submit_with(magnet(), policy).await else {
            panic!()
        };
        assert_eq!(error.kind, kind);
        assert!(!error.outcome_unknown);
    }
    assert!(steps.lock().unwrap().is_empty());
    let (rd, _) = mock(Provider::RealDebrid, vec![]).await;
    assert!(matches!(
        rd.submit_with(magnet(), CachedOnly).await,
        Err(Error {
            kind: Kind::Unsupported,
            ..
        })
    ));
}

#[tokio::test]
async fn competing_intents_share_the_first_policy_and_cannot_change_the_release() {
    let (client,steps) = mock(Provider::TorBox,vec![
        tb("POST /createtorrent",json!({"torrent_id":77})),
        tb("GET /mylist",json!({"id":77,"hash":"0123456789012345678901234567890123456789",
            "download_present":true,"download_state":"cached","files":[{"id":1,"name":"other.mkv"}]}))
    ]).await;
    let (a, b) = tokio::join!(biased;client.submit_with(magnet(),SubmitPolicy::CachedOnly),client.submit(magnet()));
    let a = a.unwrap();
    assert!(a.reference() == b.unwrap().reference());
    assert!(matches!(
        a.inspect_once().await,
        Err(Error {
            kind: Kind::Conflict,
            ..
        })
    ));
    assert!(steps.lock().unwrap().is_empty());
}
