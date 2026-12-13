use super::*;
use axum::{
    body::Bytes,
    http::{HeaderMap, StatusCode, Uri},
    response::IntoResponse,
    routing::any,
    serve,
};
use debrid::{Provider, SubmitPolicy};
use reqwest::{Client, redirect::Policy};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering::SeqCst},
};
use std::{collections::HashSet, future::pending};
use tokio::{sync::Notify, task::JoinSet, time};

#[derive(Default)]
struct Calls {
    inventory: AtomicUsize,
    account: AtomicUsize,
    lookups: AtomicUsize,
    lookup_started: Notify,
    finish_lookup: Notify,
    inspections: AtomicUsize,
    unguarded: AtomicUsize,
    phase: Mutex<Phase>,
    submits: AtomicUsize,
    selections: AtomicUsize,
    links: AtomicUsize,
}
#[derive(Default, Clone, Copy)]
enum Phase {
    #[default]
    Normal,
    Metadata,
    Checking,
    Downloading,
    Queued,
}

const HASH: &str = "89b8031a146078c346986ff9d48723481c5b31b8";
const PATH: &str = "[SubsPlease] Show - 02 (720p).mkv";

#[derive(Clone, Copy)]
enum Scenario {
    Ready,
    StaleHit,
    LateHit,
    Miss,
    Slow,
    Limit,
    Malformed,
    Blocked,
    Expired,
    Withdrawn,
    FailedRefresh,
    UncertainSubmit,
}

struct Fixture {
    calls: Arc<Calls>,
    http: Client,
    tickets: Vec<String>,
    streams: String,
    origin: String,
    account: debrid::Client,
}

impl Fixture {
    async fn list(&self) -> Vec<Value> {
        list(self.http.get(&self.streams)).await
    }
    fn phase(&self, phase: Phase) {
        *self.calls.phase.lock().unwrap() = phase;
    }
}

async fn list(request: reqwest::RequestBuilder) -> Vec<Value> {
    let bytes = request
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let response: Value = serde_json::from_slice(&bytes).unwrap();
    let streams = response["streams"].as_array().unwrap();
    for stream in streams {
        assert!(stream["url"].is_string());
        assert!(stream.get("externalUrl").is_none());
        assert!(stream.get("title").is_none());
        assert!(stream["description"].as_str().unwrap().contains("02 v2"));
    }
    streams.clone()
}

fn row(rows: &[Value]) -> &Value {
    rows.iter()
        .find(|s| s["name"].as_str().unwrap().contains("720p"))
        .unwrap()
}

async fn setup(provider: Provider, scenario: Scenario) -> Fixture {
    with_policy(provider, scenario, SubmitPolicy::AllowDownload).await
}

async fn with_policy(provider: Provider, scenario: Scenario, policy: SubmitPolicy) -> Fixture {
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
                "/checkcached" => {
                    assert_eq!(provider, Provider::TorBox);
                    log.lookups.fetch_add(1, SeqCst);
                    let query = uri.query().unwrap();
                    assert!(query.contains("format=object&list_files=false"));
                    let hashes: Vec<_> = query
                        .split('&')
                        .filter_map(|pair| pair.strip_prefix("hash="))
                        .collect();
                    assert!(!hashes.is_empty() && hashes.windows(2).all(|w| w[0] < w[1]));
                    if matches!(scenario, Scenario::LateHit) && hashes.contains(&HASH) {
                        log.lookup_started.notify_one();
                        log.finish_lookup.notified().await;
                    }
                    let data = match scenario {
                        Scenario::Limit => {
                            return (StatusCode::TOO_MANY_REQUESTS, [(header::RETRY_AFTER, "30")])
                                .into_response();
                        }
                        Scenario::Slow => return pending().await,
                        Scenario::Malformed => json!({HASH:{"hash":"foreign"}}),
                        Scenario::Miss => json!({}),
                        _ if hashes.contains(&HASH) => json!({HASH:{"hash":HASH}}),
                        _ => json!({}),
                    };
                    return json!({"success":true,"data":data})
                        .to_string()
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
            let phase = *log.phase.lock().unwrap();
            let data = match uri.path() {
                "/createtorrent" | "/torrents/addMagnet" => {
                    log.submits.fetch_add(1, SeqCst);
                    assert!(
                        String::from_utf8_lossy(&body).contains("RG4AGGQUMB4MGRUYN745JBZDJAOFWMNY")
                    );
                    if provider == Provider::TorBox {
                        let fields = String::from_utf8_lossy(&body);
                        assert!(!fields.contains("as_queued"));
                        if fields.contains("name=\"add_only_if_cached\"\r\n\r\nfalse") {
                            log.unguarded.fetch_add(1, SeqCst);
                        } else {
                            assert!(fields.contains("name=\"add_only_if_cached\"\r\n\r\ntrue"));
                            if matches!(scenario, Scenario::StaleHit) {
                                return (
                                    StatusCode::NOT_FOUND,
                                    r#"{"success":false,"error":"DOWNLOAD_NOT_CACHED"}"#,
                                )
                                    .into_response();
                            }
                        }
                    }
                    if matches!(scenario, Scenario::UncertainSubmit) {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    json!({"torrent_id":77,"id":"R1"})
                }
                "/mylist" => {
                    log.inspections.fetch_add(1, SeqCst);
                    let status = match phase {
                        Phase::Metadata => "metaDL",
                        Phase::Checking => "checking",
                        Phase::Downloading => "downloading",
                        _ => "cached",
                    };
                    json!({"download_present":status=="cached","download_state":status,"files":[{"id":8,"name":PATH,"size":900,"infected":matches!(scenario,Scenario::Blocked)}]})
                }
                "/torrents/info/R1" => {
                    log.inspections.fetch_add(1, SeqCst);
                    let status = match phase {
                        Phase::Metadata => "magnet_conversion",
                        Phase::Queued if selected => "queued",
                        _ if selected => "downloaded",
                        _ => "waiting_files_selection",
                    };
                    json!({"status":status,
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
    let router = routes(
        base.parse().unwrap(),
        "key",
        subs,
        account.clone(),
        cache,
        policy,
    );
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
    let streams = format!("{base}a/key/stream/series/{video}.json");
    assert_eq!(http.head(&streams).send().await.unwrap().status(), 200);
    assert_eq!(
        http.head(format!("{base}a/key/stream/series/sp:bad.json"))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(calls.lookups.load(SeqCst), 0);
    assert_eq!(calls.account.load(SeqCst), 0);
    Fixture {
        calls,
        http,
        streams,
        origin: format!("http://{addr}"),
        tickets: vec![],
        account,
    }
}

async fn fixture(provider: Provider, scenario: Scenario) -> Fixture {
    let mut f = setup(provider, scenario).await;
    for _ in 0..2 {
        let rows = f.list().await;
        assert_eq!(rows.len(), 2);
        if provider == Provider::TorBox {
            assert_eq!(rows[0]["name"], "SubsPlease · 720p · Cached");
            assert_eq!(rows[1]["name"], "SubsPlease · 2160p · Download");
        } else {
            assert_eq!(rows[0]["name"], "SubsPlease · 2160p · May download");
            assert_eq!(rows[1]["name"], "SubsPlease · 720p · May download");
        }
        let ticket = row(&rows)["url"].as_str().unwrap().to_owned();
        assert!(ticket.starts_with(&format!("{}/play/", f.origin)));
        let status = if matches!(scenario, Scenario::Expired) {
            410
        } else {
            200
        };
        assert_eq!(f.http.head(&ticket).send().await.unwrap().status(), status);
        f.tickets.push(ticket);
    }
    assert_ne!(f.tickets[0], f.tickets[1]);
    assert_eq!(
        f.calls.lookups.load(SeqCst),
        usize::from(provider == Provider::TorBox)
    );
    assert_eq!(f.calls.account.load(SeqCst), 0);
    f
}

async fn exercise(provider: Provider) {
    let Fixture {
        calls,
        http,
        tickets,
        ..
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
    assert_eq!(calls.unguarded.load(SeqCst), 0);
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
        ..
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
            ..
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
        ..
    } = fixture(Provider::RealDebrid, Scenario::UncertainSubmit).await;
    for ticket in tickets {
        assert_eq!(http.get(ticket).send().await.unwrap().status(), 502);
    }
    assert_eq!(calls.submits.load(SeqCst), 1);
    assert_eq!(calls.account.load(SeqCst), 1);
}

#[tokio::test]
async fn concurrent_lists_share_a_batch_and_issue_independent_tickets() {
    let f = setup(Provider::TorBox, Scenario::Ready).await;
    let mut listings = JoinSet::new();
    for _ in 0..16 {
        listings.spawn(list(f.http.get(&f.streams)));
    }
    let mut urls = HashSet::new();
    while let Some(rows) = listings.join_next().await {
        let rows = rows.unwrap();
        assert_eq!(rows[0]["name"], "SubsPlease · 720p · Cached");
        assert!(urls.insert(rows[0]["url"].as_str().unwrap().to_owned()));
    }
    assert_eq!(f.calls.lookups.load(SeqCst), 1);
    assert_eq!(f.calls.account.load(SeqCst), 0);
}

#[tokio::test]
async fn optional_reads_are_bounded_and_fail_closed() {
    for scenario in [Scenario::Slow, Scenario::Limit, Scenario::Malformed] {
        let f = setup(Provider::TorBox, scenario).await;
        let rows = time::timeout(Duration::from_millis(1300), f.list())
            .await
            .unwrap();
        assert!(
            rows.iter()
                .all(|r| r["url"].is_string() && r["name"].as_str().unwrap().ends_with("Unknown"))
        );
        assert_eq!(f.list().await[0]["name"], rows[0]["name"]);
        assert_eq!(f.calls.lookups.load(SeqCst), 1);
        assert_eq!(
            f.http
                .get(row(&rows)["url"].as_str().unwrap())
                .send()
                .await
                .unwrap()
                .status(),
            307
        );
        assert_eq!(f.calls.unguarded.load(SeqCst), 0);
    }
}

#[tokio::test]
async fn guarded_refusal_overrides_cached_reports_and_old_play_tickets() {
    let f = fixture(Provider::TorBox, Scenario::StaleHit).await;
    for url in &f.tickets {
        let response = f.http.get(url).send().await.unwrap();
        assert_eq!(response.status(), 503);
        assert!(response.headers().contains_key(header::RETRY_AFTER));
    }
    let rows = f.list().await;
    assert!(
        rows.iter()
            .all(|r| r["name"].as_str().unwrap().ends_with("· Download"))
    );
    assert_eq!(f.calls.submits.load(SeqCst), 1);
    assert_eq!(f.calls.unguarded.load(SeqCst), 0);
}

#[tokio::test]
async fn a_known_miss_starts_once_on_play_and_never_opens_a_web_page() {
    let f = setup(Provider::TorBox, Scenario::Miss).await;
    let rows = f.list().await;
    assert_eq!(row(&rows)["name"], "SubsPlease · 720p · Download");
    let url = row(&rows)["url"].as_str().unwrap();
    assert_eq!(f.http.head(url).send().await.unwrap().status(), 200);
    assert_eq!(
        f.http
            .get(url.replace("/play/", "/prepare/"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(f.calls.account.load(SeqCst), 0);
    let (a, b) = tokio::join!(f.http.get(url).send(), f.http.get(url).send());
    for reply in [a.unwrap(), b.unwrap()] {
        assert_eq!(reply.status(), 307);
        assert!(
            reply.headers()[header::LOCATION]
                .to_str()
                .unwrap()
                .contains("/media?")
        );
    }
    assert_eq!(f.calls.unguarded.load(SeqCst), 1);
    assert_eq!(f.calls.submits.load(SeqCst), 1);
    assert_eq!(f.list().await[0]["name"], "SubsPlease · 720p · Ready");
}

#[tokio::test]
async fn cached_only_hides_new_downloads_and_keeps_the_torbox_guard() {
    for (provider, scenario) in [
        (Provider::RealDebrid, Scenario::Ready),
        (Provider::TorBox, Scenario::Miss),
    ] {
        let f = with_policy(provider, scenario, SubmitPolicy::CachedOnly).await;
        assert!(f.list().await.is_empty());
        assert_eq!(f.calls.account.load(SeqCst), 0);
    }
    let f = with_policy(Provider::TorBox, Scenario::Ready, SubmitPolicy::CachedOnly).await;
    let rows = f.list().await;
    assert_eq!(rows.len(), 1);
    let url = row(&rows)["url"].as_str().unwrap();
    assert_eq!(f.http.get(url).send().await.unwrap().status(), 307);
    assert_eq!(f.calls.unguarded.load(SeqCst), 0);
    assert_eq!(f.calls.submits.load(SeqCst), 1);
}

#[tokio::test]
async fn a_refresh_omits_failed_or_uncertain_transfers() {
    for (provider, scenario, status) in [
        (Provider::TorBox, Scenario::Blocked, 403),
        (Provider::RealDebrid, Scenario::UncertainSubmit, 502),
    ] {
        let f = fixture(provider, scenario).await;
        assert_eq!(
            f.http.get(&f.tickets[0]).send().await.unwrap().status(),
            status
        );
        let rows = f.list().await;
        assert_eq!(rows.len(), 1);
        assert!(rows[0]["name"].as_str().unwrap().contains("2160p"));
        assert_eq!(f.calls.submits.load(SeqCst), 1);
        assert_eq!(f.calls.links.load(SeqCst), 0);
    }
}

async fn check_notice(f: &Fixture, url: &str) {
    let before = f.calls.inspections.load(SeqCst);
    let open = || f.http.get(url).header(header::RANGE, "bytes=0-").send();
    let (first, second) = tokio::join!(open(), open());
    let res = first.unwrap();
    let second = second.unwrap();
    assert_eq!(
        res.headers()[header::LOCATION],
        second.headers()[header::LOCATION]
    );
    // Real-Debrid also inspects before and after file selection.
    if f.calls.selections.load(SeqCst) == 0 {
        assert_eq!(f.calls.inspections.load(SeqCst) - before, 1);
    }
    assert_eq!(res.status(), 307);
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    let location = format!("{}/notice/preparing.mp4", f.origin);
    assert_eq!(res.headers()[header::LOCATION], location);
    let before = f.calls.account.load(SeqCst);
    let repeated = f.http.get(url).send().await.unwrap();
    assert_eq!(repeated.headers()[header::LOCATION], location);
    let res = f.http.get(location).send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "video/mp4");
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        res.bytes().await.unwrap().as_ref(),
        include_bytes!("../media/message.mp4")
    );
    assert_eq!(f.calls.account.load(SeqCst), before);
    assert_eq!(f.calls.links.load(SeqCst), 0);
}

#[tokio::test]
async fn player_can_probe_and_seek_in_the_notice_without_account_access() {
    let f = setup(Provider::TorBox, Scenario::Ready).await;
    let url = format!("{}/notice/preparing.mp4", f.origin);
    let clip = include_bytes!("../media/message.mp4");
    let size = clip.len();
    let head = f.http.head(&url).send().await.unwrap();
    assert_eq!(head.status(), 200);
    assert_eq!(head.headers()[header::ACCEPT_RANGES], "bytes");
    assert_eq!(head.headers()[header::CONTENT_LENGTH], size.to_string());
    for (spec, first, end) in [("0-31", 0, 32), ("32-", 32, size), ("-16", size - 16, size)] {
        let res = f
            .http
            .get(&url)
            .header(header::RANGE, format!("bytes={spec}"))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 206);
        assert_eq!(
            res.headers()[header::CONTENT_RANGE],
            format!("bytes {first}-{}/{size}", end - 1)
        );
        assert_eq!(res.bytes().await.unwrap().as_ref(), &clip[first..end]);
    }
    let invalid = f
        .http
        .get(&url)
        .header(header::RANGE, format!("bytes={size}-"))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), 416);
    assert_eq!(
        invalid.headers()[header::CONTENT_RANGE],
        format!("bytes */{size}")
    );
    assert_eq!(f.calls.account.load(SeqCst), 0);
}

#[tokio::test]
async fn slow_first_play_recovers_the_same_transfer_on_both_providers() {
    for provider in [Provider::TorBox, Provider::RealDebrid] {
        let f = fixture(provider, Scenario::Ready).await;
        let mut play = f.tickets[0].clone();
        let phases: &[_] = match provider {
            Provider::TorBox => &[
                (Phase::Metadata, "Preparing"),
                (Phase::Downloading, "Downloading"),
                (Phase::Checking, "Processing"),
            ],
            Provider::RealDebrid => &[(Phase::Metadata, "Preparing"), (Phase::Queued, "Queued")],
        };
        for &(phase, label) in phases {
            f.phase(phase);
            check_notice(&f, &play).await;
            let count = f.calls.inspections.load(SeqCst);
            let rows = f.list().await;
            assert!(row(&rows)["name"].as_str().unwrap().ends_with(label));
            play = row(&rows)["url"].as_str().unwrap().to_owned();
            assert_eq!(f.http.head(&play).send().await.unwrap().status(), 200);
            assert_eq!(f.http.head(&f.streams).send().await.unwrap().status(), 200);
            assert_eq!(f.calls.inspections.load(SeqCst), count);
        }
        f.phase(Phase::Normal);
        let res = f.http.get(&play).send().await.unwrap();
        assert!(
            res.headers()[header::LOCATION]
                .to_str()
                .unwrap()
                .contains("/media?")
        );
        let rows = f.list().await;
        assert_eq!(rows[0]["name"], "SubsPlease · 720p · Ready");
        assert_eq!(
            f.http
                .get(rows[0]["url"].as_str().unwrap())
                .send()
                .await
                .unwrap()
                .status(),
            307
        );
        assert_eq!(
            f.http.get(&f.tickets[1]).send().await.unwrap().status(),
            307
        );
        assert_eq!(
            f.calls.selections.load(SeqCst),
            usize::from(provider == Provider::RealDebrid)
        );
        assert_eq!(f.calls.submits.load(SeqCst), 1);
        assert_eq!(f.calls.links.load(SeqCst), 3);
    }
}

#[tokio::test]
async fn download_rechecks_the_exact_choice_before_creating_a_transfer() {
    let f = setup(Provider::TorBox, Scenario::Withdrawn).await;
    let rows = f.list().await;
    let url = rows[1]["url"].as_str().unwrap();
    time::pause();
    time::advance(Duration::from_secs(121)).await;
    time::resume();
    let reply = f.http.get(url).send().await.unwrap();
    assert_eq!(reply.status(), 410);
    assert_eq!(f.calls.account.load(SeqCst), 0);
}

#[tokio::test]
async fn a_late_hit_cannot_replace_a_pending_transfer() {
    let f = setup(Provider::TorBox, Scenario::LateHit).await;
    let pending_list = tokio::spawn(list(f.http.get(&f.streams)));
    time::timeout(Duration::from_secs(2), f.calls.lookup_started.notified())
        .await
        .unwrap();
    f.phase(Phase::Downloading);
    let magnet = "magnet:?xt=urn:btih:RG4AGGQUMB4MGRUYN745JBZDJAOFWMNY"
        .parse()
        .unwrap();
    let _handle = f
        .account
        .submit_with(magnet, SubmitPolicy::CachedOnly)
        .await
        .unwrap();
    f.calls.finish_lookup.notify_one();
    let rows = pending_list.await.unwrap();
    assert_eq!(row(&rows)["name"], "SubsPlease · 720p · Check status");
    check_notice(&f, row(&rows)["url"].as_str().unwrap()).await;
    assert_eq!(
        row(&f.list().await)["name"],
        "SubsPlease · 720p · Downloading"
    );
    assert_eq!(f.calls.submits.load(SeqCst), 1);
}
