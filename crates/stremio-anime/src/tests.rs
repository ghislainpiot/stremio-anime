use super::*;
use axum::{
    body::Bytes,
    http::{HeaderMap, StatusCode, Uri},
    response::IntoResponse,
    routing::any,
    serve,
};
use debrid::Provider;
use reqwest::{Client, redirect::Policy};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::SeqCst},
};
use tokio::{task::JoinSet, time};

#[derive(Default)]
struct Calls {
    inventory: AtomicUsize,
    account: AtomicUsize,
    submits: AtomicUsize,
    selections: AtomicUsize,
    links: AtomicUsize,
}
const PATH: &str = "[SubsPlease] Show - 02 (720p).mkv";

#[derive(Clone, Copy)]
enum Scenario {
    Ready,
    Expired,
    Withdrawn,
    FailedRefresh,
    UncertainSubmit,
}

struct Fixture {
    calls: Arc<Calls>,
    http: Client,
    tickets: Vec<String>,
}

async fn fixture(provider: Provider, scenario: Scenario) -> Fixture {
    let calls = Arc::new(Calls::default());
    let log = calls.clone();
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = upstream.local_addr().unwrap();
    let handler = move |uri: Uri, headers: HeaderMap, body: Bytes| {
        let log = log.clone();
        async move {
            match uri.path() {
                "/shows/" => {
                    return include_str!("../../anime-providers/tests/fixtures/listing.html")
                        .replace("__ORIGIN__", &format!("http://{origin}"))
                        .into_response();
                }
                "/shows/sousou-no-frieren/" => {
                    return include_str!("../../anime-providers/tests/fixtures/show.html")
                        .into_response();
                }
                "/api/" => {
                    if log.inventory.fetch_add(1, SeqCst) > 0 {
                        match scenario {
                            Scenario::Withdrawn => return r#"{"episode":{}}"#.into_response(),
                            Scenario::FailedRefresh => return "malformed".into_response(),
                            _ => {}
                        }
                    }
                    return include_str!("../../anime-providers/tests/fixtures/inventory.json")
                        .into_response();
                }
                "/media" => {
                    assert_eq!(headers["range"], "bytes=1-3");
                    return (
                        StatusCode::PARTIAL_CONTENT,
                        [(header::CONTENT_RANGE, "bytes 1-3/5")],
                        "bcd",
                    )
                        .into_response();
                }
                _ => {}
            }
            log.account.fetch_add(1, SeqCst);
            let selected = log.selections.load(SeqCst) > 0;
            let data = match uri.path() {
                "/createtorrent" | "/torrents/addMagnet" => {
                    log.submits.fetch_add(1, SeqCst);
                    assert!(
                        String::from_utf8_lossy(&body).contains("RG4AGGQUMB4MGRUYN745JBZDJAOFWMNY")
                    );
                    if matches!(scenario, Scenario::UncertainSubmit) {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    json!({"torrent_id":77,"id":"R1"})
                }
                "/mylist" => {
                    json!({"download_present":true,"download_state":"cached","files":[{"id":8,"name":PATH,"size":900}]})
                }
                "/torrents/info/R1" => {
                    json!({"status":if selected{"downloaded"}else{"waiting_files_selection"},
                "files":[{"id":4,"path":"other.mkv","bytes":100,"selected":0},{"id":8,"path":PATH,"bytes":900,"selected":u8::from(selected)}],
                "links":if selected{vec!["https://host.invalid/media"]}else{vec![]}})
                }
                "/torrents/selectFiles/R1" => {
                    assert_eq!(&body[..], b"files=8");
                    log.selections.fetch_add(1, SeqCst);
                    return StatusCode::NO_CONTENT.into_response();
                }
                "/requestdl" | "/unrestrict/link" => {
                    let n = log.links.fetch_add(1, SeqCst);
                    let location = format!("http://{origin}/media?n={n}");
                    if provider == Provider::TorBox {
                        assert!(uri.query().unwrap().contains("file_id=8"));
                        json!(location)
                    } else {
                        json!({"download":location})
                    }
                }
                _ => panic!("unexpected route"),
            };
            let value = if provider == Provider::TorBox {
                json!({"success":true,"data":data})
            } else {
                data
            };
            value.to_string().into_response()
        }
    };
    tokio::spawn(async move {
        serve(upstream, Router::new().fallback(any(handler)))
            .await
            .unwrap()
    });
    let subs =
        subsplease::Client::with_origin(format!("http://{origin}").parse().unwrap()).unwrap();
    let account = debrid::Client::fixture(provider, origin).unwrap();
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap();
    let ttl = if matches!(scenario, Scenario::Expired) {
        Duration::ZERO
    } else {
        Duration::from_secs(1800)
    };
    let cache = Cache::builder().time_to_live(ttl).build();
    let base = format!("http://{addr}/");
    let router = routes(base.parse().unwrap(), "key", subs, account, cache);
    tokio::spawn(async move { serve(server, router).await.unwrap() });
    let http = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .build()
        .unwrap();
    let query = |path: String| {
        let request = http
            .get(format!("http://{addr}/a/key/{path}.json"))
            .header(header::HOST, "example.invalid")
            .header("x-forwarded-host", "example.invalid");
        async move {
            let body = request
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .bytes()
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&body).unwrap()
        }
    };
    let catalog = query("catalog/series/subsplease/search=Frieren".into()).await;
    let id = catalog["metas"][0]["id"].as_str().unwrap();
    let meta = query(format!("meta/series/{id}")).await;
    assert!(
        meta["meta"]["poster"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{base}poster/"))
    );
    let video = meta["meta"]["videos"][1]["id"].as_str().unwrap();
    let mut tickets = vec![];
    for _ in 0..2 {
        let streams = query(format!("stream/series/{video}")).await;
        assert!(streams["streams"].as_array().unwrap().iter().all(|s| {
            s["url"]
                .as_str()
                .unwrap()
                .starts_with(&format!("{base}play/"))
        }));
        let ticket = streams["streams"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "SubsPlease · 720p")
            .unwrap()["url"]
            .as_str()
            .unwrap()
            .to_owned();
        let status = if matches!(scenario, Scenario::Expired) {
            410
        } else {
            200
        };
        assert_eq!(http.head(&ticket).send().await.unwrap().status(), status);
        tickets.push(ticket);
    }
    assert_ne!(tickets[0], tickets[1]);
    assert_eq!(calls.account.load(SeqCst), 0);
    Fixture {
        calls,
        http,
        tickets,
    }
}

async fn exercise(provider: Provider) {
    let Fixture {
        calls,
        http,
        tickets,
    } = fixture(provider, Scenario::Ready).await;
    let mut opens = JoinSet::new();
    for i in 0..16 {
        let open = http.get(&tickets[i % 2]);
        opens.spawn(async move { open.send().await.unwrap() });
    }
    while let Some(reply) = opens.join_next().await {
        let reply = reply.unwrap();
        assert_eq!(reply.status(), 307);
        assert_eq!(reply.headers()[header::CACHE_CONTROL], "no-store");
        let media = http
            .get(reply.headers()[header::LOCATION].to_str().unwrap())
            .header(header::RANGE, "bytes=1-3")
            .send()
            .await
            .unwrap();
        assert_eq!(media.status(), 206);
        assert_eq!(media.text().await.unwrap(), "bcd");
    }
    assert_eq!(calls.submits.load(SeqCst), 1);
    assert_eq!(
        calls.selections.load(SeqCst),
        usize::from(provider == Provider::RealDebrid)
    );
    assert_eq!(calls.links.load(SeqCst), 16);
}
#[tokio::test]
async fn concurrent_torbox_opens() {
    exercise(Provider::TorBox).await
}
#[tokio::test]
async fn concurrent_real_debrid_opens() {
    exercise(Provider::RealDebrid).await
}

#[tokio::test]
async fn expired_ticket_stops_before_inventory_or_account_access() {
    let Fixture {
        calls,
        http,
        tickets,
    } = fixture(Provider::TorBox, Scenario::Expired).await;
    assert_eq!(http.get(&tickets[0]).send().await.unwrap().status(), 410);
    assert_eq!(calls.inventory.load(SeqCst), 1);
    assert_eq!(calls.account.load(SeqCst), 0);
}

#[tokio::test]
async fn stale_inventory_requires_a_successful_recheck() {
    for (scenario, status, probe) in [
        (Scenario::Withdrawn, 410, 410),
        (Scenario::FailedRefresh, 503, 200),
    ] {
        let Fixture {
            calls,
            http,
            tickets,
        } = fixture(Provider::TorBox, scenario).await;
        time::pause();
        time::advance(Duration::from_secs(121)).await;
        time::resume();
        let response = http.get(&tickets[0]).send().await.unwrap();
        assert_eq!(response.status(), status);
        if status == 503 {
            assert_eq!(response.headers()[header::RETRY_AFTER], "5");
        }
        assert_eq!(http.head(&tickets[0]).send().await.unwrap().status(), probe);
        assert_eq!(calls.inventory.load(SeqCst), 2);
        assert_eq!(calls.account.load(SeqCst), 0);
    }
}

#[tokio::test]
async fn uncertain_submission_blocks_a_second_ticket() {
    let Fixture {
        calls,
        http,
        tickets,
    } = fixture(Provider::RealDebrid, Scenario::UncertainSubmit).await;
    for ticket in tickets {
        assert_eq!(http.get(ticket).send().await.unwrap().status(), 502);
    }
    assert_eq!(calls.submits.load(SeqCst), 1);
    assert_eq!(calls.account.load(SeqCst), 1);
}
