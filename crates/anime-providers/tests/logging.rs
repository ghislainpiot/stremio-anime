mod common;
use anime_providers::{Error, subsplease};
use axum::{http::StatusCode, response::IntoResponse};
use common::{Origin, request};
use serde_json::Value;
use std::io;
use std::sync::{Arc, Mutex};
use tracing::subscriber;
struct Capture(Arc<Mutex<Vec<u8>>>);
impl io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("local fixture").write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[tokio::test]
async fn errors_are_distinct_from_absence_and_logs_exclude_payloads() {
    let origin = Origin::new(|path, _| match path {
        "/shows/private-slug/" => include_str!("fixtures/show.html").into_response(),
        "/api/?f=show&tz=UTC&sid=620" => include_str!("fixtures/inventory.json").into_response(),
        "/shows/missing/" => StatusCode::NOT_FOUND.into_response(),
        _ => "private-body".into_response(),
    })
    .await;
    let output = Arc::new(Mutex::new(Vec::<u8>::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer({
            let buf = output.clone();
            move || Capture(buf.clone())
        })
        .json()
        .finish();
    let _scope = subscriber::set_default(subscriber);
    let client = subsplease::Client::with_origin(origin.base.clone()).unwrap();
    for _ in 0..2 {
        let slug = "private-slug".parse().unwrap();
        client.inventory(&slug, request()).await.unwrap();
        assert_eq!(
            client
                .show(&"missing".parse().unwrap(), request())
                .await
                .err(),
            Some(Error::Missing)
        );
        assert_eq!(
            client
                .show(&"error".parse().unwrap(), request())
                .await
                .err(),
            Some(Error::InvalidResponse)
        );
    }
    assert_eq!(origin.calls().len(), 4);
    let log = String::from_utf8(output.lock().unwrap().clone()).unwrap();

    let events: Vec<Value> = log
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .filter(|v: &Value| v["target"].as_str().unwrap().starts_with("anime_providers"))
        .collect();
    assert_eq!(
        events
            .iter()
            .filter(|v| v["fields"]["event"] == "anime_provider.operation")
            .count(),
        6
    );
    assert!(events.iter().any(|v| v["fields"]["elapsed_ms"].is_number()));
    let calls: Vec<_> = events
        .iter()
        .map(|v| &v["fields"])
        .filter(|v| v["event"] == "anime_provider.operation" && v["operation"] == "inventory")
        .collect();
    assert_eq!(calls[0]["loads"], 2);
    assert_eq!(calls[1]["hits"], 2);
    assert_eq!(calls[1]["loads"], 0);
    for secret in [
        "private-slug",
        "private-body",
        "Frieren",
        "magnet:",
        "RG4AGGQUMB",
    ] {
        assert!(!serde_json::to_string(&events).unwrap().contains(secret));
    }
}
