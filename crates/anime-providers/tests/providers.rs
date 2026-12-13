use tokio::time;
mod common;
use anime_providers::{
    Error,
    animetosho::{self, Aid, Eid, Scope, Stop},
    subsplease,
};
use axum::{http::StatusCode, response::IntoResponse};
use common::{Origin, request};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::task::JoinSet;
impl Origin {
    fn tosho(&self) -> animetosho::Client {
        animetosho::Client::with_origins(
            self.base.clone(),
            self.base.clone(),
            self.base.clone(),
            Duration::ZERO,
        )
        .expect("local fixture")
    }
}
fn aid() -> Aid {
    Aid(17617.try_into().expect("local fixture"))
}

#[tokio::test]
async fn shared_show_and_inventory() {
    let origin = Origin::new(|path, url| match path {
        "/shows/" => include_str!("fixtures/listing.html")
            .replace("__ORIGIN__", url.as_str().trim_end_matches('/'))
            .into_response(),
        "/shows/test/" => include_str!("fixtures/show.html").into_response(),
        "/api/?f=show&tz=UTC&sid=620" => include_str!("fixtures/inventory.json").into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    })
    .await;
    let client = subsplease::Client::with_origin(origin.base.clone()).unwrap();
    let catalog = client.series(request()).await.unwrap();
    let slugs: Vec<_> = catalog.value.iter().map(|s| s.slug.as_str()).collect();
    assert_eq!(
        slugs,
        [
            "absolute-series",
            "youjo-senki",
            "sousou-no-frieren",
            "zeta-show"
        ]
    );
    assert_eq!(catalog.value[1].aliases, ["Saga of Tanya", "Youjo Senki"]);
    let mut tasks = JoinSet::new();
    for _ in 0..32 {
        let c = client.clone();
        tasks.spawn(async move {
            let slug = "test".parse().unwrap();
            let (show, list) =
                tokio::join!(c.show(&slug, request()), c.inventory(&slug, request()));
            assert_eq!(show.unwrap().value.sid.0.get(), 620);
            list.unwrap().value
        });
    }
    let warm = tasks.join_next().await.unwrap().unwrap();
    while let Some(list) = tasks.join_next().await {
        assert!(Arc::ptr_eq(&warm, &list.unwrap()))
    }
    let list = client
        .inventory(&"test".parse().unwrap(), request())
        .await
        .unwrap()
        .value;
    assert!(Arc::ptr_eq(&list, &warm));
    assert_eq!(list.rejected, 1);
    assert_eq!(list.releases[1].label, "02");
    assert!(list.releases[1].title.ends_with("v2"));
    assert_eq!(list.releases[1].downloads[1].resolution, "2160");
    assert_eq!(
        list.batches.as_ref().unwrap()[0].label.as_deref(),
        Some("01-28")
    );
    assert_eq!(
        origin.calls(),
        ["/shows/", "/shows/test/", "/api/?f=show&tz=UTC&sid=620"]
    );
    time::pause();
    time::advance(Duration::from_secs(121)).await;
    time::resume();
    let refreshed = client
        .inventory(&"test".parse().unwrap(), request().fresh())
        .await
        .unwrap();
    assert!(!Arc::ptr_eq(&refreshed.value, &warm));
    assert_eq!(&origin.calls()[3..], ["/api/?f=show&tz=UTC&sid=620"]);
}

#[tokio::test]
async fn one_page_per_episode_no_fanout() {
    let origin = Origin::new(|_, _| include_str!("fixtures/releases.json").into_response()).await;
    let client = origin.tosho();
    let mut tasks = JoinSet::new();
    for _ in 0..32 {
        let client = client.clone();
        tasks.spawn(async move {
            let page = client
                .releases(aid(), Some(Eid(17.try_into().unwrap())), request())
                .await
                .unwrap();
            assert_eq!(page.value.rows.len(), 1);
            assert_eq!(page.value.rejected, 1);
            assert!(page.value.rows[0].eid.is_none());
        });
    }
    while let Some(result) = tasks.join_next().await {
        result.unwrap()
    }
    client.releases(aid(), None, request()).await.unwrap();
    assert_eq!(
        origin.calls(),
        ["/json?aids=17617&page=1&eid=17", "/json?aids=17617&page=1"]
    );
}

const HASH: &str = "d24be3e64fcb5f771a8e27b33cd96efb263b00f8";
const TORRENT: &str = "d4:infod5:filesld6:lengthi1e4:pathl5:a.mkveed6:lengthi1e4:pathl5:b.mkveee4:name3:Box12:piece lengthi16e6:pieces20:01234567890123456789ee";
fn row(id: u64) -> Value {
    json!({"id":id,"info_hash":HASH,"title":"example"})
}

#[tokio::test]
async fn verified_paths_are_shared_but_language_evidence_is_local() {
    let origin = Origin::new(|path, base| {
        if path == "/files" {
            return TORRENT.into_response();
        }
        if let Some(id) = path.strip_prefix("/json?show=torrent&id=") {
            let mut detail: Value =
                serde_json::from_str(include_str!("fixtures/torrent-detail.json")).unwrap();
            detail["id"] = json!(id.parse::<u64>().unwrap());
            detail["magnet_uri"] = Value::Null;
            detail["info_hash"] = json!(HASH);
            detail["torrent_url"] = json!(base.join("files").unwrap().as_str());
            match id {
                "42" => detail["files"][0]["filename"] = json!("Box/a.mkv"),
                "43" => detail["files"] = json!([{"filename":"a.mkv"}]),
                "44" => detail["files"] = json!([{"filename":"b.mkv"},{"filename":"a.mkv"}]),
                _ => detail["files"] = json!([{"filename":"a.mkv"},{"filename":"a.mkv"}]),
            }
            return detail.to_string().into_response();
        }
        json!([row(42), row(43), row(44), row(45)])
            .to_string()
            .into_response()
    })
    .await;
    let c = origin.tosho();
    let feed = c.releases(aid(), None, request()).await.unwrap();
    for row in &feed.value.rows {
        let detail = c.detail(row, request()).await.unwrap();
        let verified = c.verified_files(&detail.value, request()).await.unwrap();
        assert_eq!(verified.value.paths(), ["Box/a.mkv", "Box/b.mkv"]);
        let evidence = verified.value.evidence(&detail.value).unwrap();
        if row.id.0.get() == 42 {
            let file = evidence[0].unwrap();
            assert_eq!(file.audio, ["jpn", "eng"]);
            assert_eq!(
                file.subtitles.iter().map(|s| s.scope).collect::<Vec<_>>(),
                [Scope::Full, Scope::SignsOnly, Scope::Uncertain]
            );
        } else if row.id.0.get() == 44 {
            assert_eq!(evidence[0].unwrap().path, "a.mkv");
            assert_eq!(evidence[1].unwrap().path, "b.mkv");
        } else {
            assert!(evidence.iter().all(Option::is_none));
        }
    }
    assert_eq!(origin.calls().iter().filter(|v| *v == "/files").count(), 1)
}

#[tokio::test]
async fn repeated_pages_stop_and_cursors_belong_to_one_client() {
    let origin = Origin::new(|_, _| {
        let mut rows = vec![row(1); 75];
        rows[0] = Value::Null;
        Value::Array(rows).to_string().into_response()
    })
    .await;
    let c = origin.tosho();
    let page = c.releases(aid(), None, request()).await.unwrap();
    let cursor = page.value.next.unwrap();
    assert!(matches!(
        origin.tosho().next(cursor, request()).await,
        Err(Error::ExpiredCursor)
    ));
    let scan = c.scan(aid(), None, request()).await;
    assert_eq!(scan.stop, Stop::RepeatedPage);
    assert_eq!(scan.rows.len(), 1);
    assert_eq!(origin.calls().len(), 2);
}

#[tokio::test]
async fn incomplete_crawl_preserves_the_last_complete_snapshot() {
    let broken = Arc::new(AtomicBool::new(false));
    let flag = broken.clone();
    let origin = Origin::new(move |path, _| match path {
        "/animes?page=1" => include_str!("fixtures/series-page.html").into_response(),
        "/animes?page=2" if !flag.load(Ordering::Relaxed) => {
            include_str!("fixtures/series-page.html")
                .replace("17617", "456")
                .replace("Older Entries", "End")
                .into_response()
        }
        "/series/17617" => include_str!("fixtures/series.html").into_response(),
        _ => StatusCode::BAD_GATEWAY.into_response(),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.json");
    let c = origin.tosho();
    assert_eq!(
        c.series(aid(), request())
            .await
            .unwrap()
            .value
            .aliases
            .len(),
        1
    );
    assert_eq!(c.refresh_archive(&path).await.unwrap(), 3);
    broken.store(true, Ordering::Relaxed);
    assert_eq!(c.refresh_archive(&path).await, Err(Error::Status(502)));
    let restarted = origin.tosho();
    assert_eq!(restarted.load_archive(&path).await.unwrap(), 3);
    assert_eq!(
        restarted
            .series(aid(), request())
            .await
            .unwrap()
            .value
            .title,
        "Sousou no Frieren"
    );
    assert_eq!(origin.calls().len(), 5);
}

#[tokio::test]
async fn reject_wrong_metadata_hash_and_cross_origin_redirects() {
    for (url, expected) in [("bad", Error::Conflict), ("redirect", Error::Origin)] {
        let origin = Origin::new(move |path, base| match path {
            "/bad" => TORRENT.replace("a.mkv", "x.mkv").into_response(),
            "/redirect" => (
                StatusCode::FOUND,
                [("location", "https://invalid.example/files")],
            )
                .into_response(),
            "/json?show=torrent&id=42" => {
                let mut v = row(42);
                v["deleted"] = json!(false);
                v["is_batch"] = json!(true);
                v["torrent_url"] = json!(base.join(url).unwrap().as_str());
                v.to_string().into_response()
            }
            _ => json!([row(42)]).to_string().into_response(),
        })
        .await;
        let client = origin.tosho();
        let page = client.releases(aid(), None, request()).await.unwrap();
        let detail = client.detail(&page.value.rows[0], request()).await.unwrap();
        assert_eq!(
            client.verified_files(&detail.value, request()).await.err(),
            Some(expected)
        );
        assert_eq!(origin.calls().len(), 3);
    }
}

#[tokio::test]
async fn retry_after_blocks_other_keys_without_another_request() {
    let origin = Origin::new(|_, _| {
        (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "60")]).into_response()
    })
    .await;
    let c = origin.tosho();
    assert_eq!(
        c.releases(aid(), None, request()).await.err(),
        Some(Error::RateLimited(Duration::from_secs(60)))
    );
    assert!(matches!(
        c.series(aid(), request()).await,
        Err(Error::RateLimited(_))
    ));
    assert_eq!(origin.calls().len(), 1);
}
