#![cfg(all(feature = "server", feature = "client"))]

use std::{io, time::Duration};

use axum::{
    Router,
    http::{HeaderMap, header},
    response::Redirect,
    routing::get,
};
use reqwest::{Method, StatusCode};
use serde_json::json;
use stremio_sdk::{
    Addon, CacheHints, HandlerError, HandlerResult, Manifest, ManifestResource, Query, Request,
    Resource, Response, Stream, StreamResponse, StreamSource,
    client::{Client, ClientError},
    server,
};
use tokio::net::TcpListener;

struct TestAddon(Manifest);

impl Addon for TestAddon {
    type Error = io::Error;

    fn manifest(&self) -> &Manifest {
        &self.0
    }

    async fn stream(&self, request: Request) -> HandlerResult<StreamResponse, Self::Error> {
        match request.id() {
            "bad" => return Err(HandlerError::BadRequest),
            "failure" => return Err(io::Error::other("private application details").into()),
            _ => {}
        }
        let mut stream = Stream::new(StreamSource::Url {
            url: "https://example.invalid/".into(),
        });
        stream.title = Some(request.id().into());
        stream.description = request.get("search").map(str::to_owned);
        Ok(Response {
            body: StreamResponse {
                streams: vec![stream],
            },
            cache: CacheHints {
                cache_max_age: Some(0),
                stale_error: Some(60),
                stale_revalidate: Some(0),
            },
        })
    }
}

async fn serve(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test server");
    let base = format!(
        "http://{}",
        listener.local_addr().expect("get test server address")
    );
    tokio::spawn(axum::serve(listener, app).into_future());
    base
}

fn http() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .no_proxy()
}

#[tokio::test]
async fn nested_router_preserves_encoded_inputs_and_http_semantics() {
    let mut manifest = Manifest::new("test", "1.0.0", "Test", "Test addon");
    manifest.types.push("movie".into());
    manifest
        .resources
        .push(ManifestResource::Short(Resource::Stream));
    let app = Router::new().nest("/installed", server::router(TestAddon(manifest)));
    let base = format!("{}/installed", serve(app).await);
    let client = Client::new(http(), &format!("{base}/manifest.json")).unwrap();
    let request = Request::new("movie", "echo/part%2F")
        .unwrap()
        .with_extra("search", "A&B / 青+");
    let result = client
        .query(&Query::Resource(Resource::Stream, request))
        .await
        .unwrap();
    assert_eq!(result["streams"][0]["title"], "echo/part%2F");
    assert_eq!(result["streams"][0]["description"], "A&B / 青+");

    let http = http().build().unwrap();
    let url = format!("{base}/stream/movie/cache.json");
    let head = http.head(&url).send().await.unwrap();
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(
        head.headers()[header::CACHE_CONTROL],
        "max-age=0, stale-if-error=60, stale-while-revalidate=0"
    );
    assert!(head.bytes().await.unwrap().is_empty());
    let preflight = http
        .request(Method::OPTIONS, &url)
        .header(header::ORIGIN, "https://example.org")
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
        .send()
        .await
        .unwrap();
    assert!(preflight.status().is_success());
    assert_eq!(
        preflight.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "*"
    );

    for (method, path, status) in [
        (Method::GET, "stream/movie/bad.json", 400),
        (Method::GET, "stream/movie/%FF.json", 400),
        (Method::GET, "meta/movie/demo.json", 404),
        (Method::POST, "manifest.json", 405),
        (Method::GET, "stream/movie/failure.json", 500),
    ] {
        let response = http
            .request(method, format!("{base}/{path}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), status, "{path}");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
        let text = response.text().await.unwrap();
        assert!(!text.contains("private"), "{text}");
    }
}

#[tokio::test]
async fn third_party_json_is_preserved_and_malformed_bodies_stay_private() {
    let app = Router::new()
        .route(
            "/manifest.json",
            get(|| async { Redirect::temporary("/public") }),
        )
        .route(
            "/public",
            get(|headers: HeaderMap| async move {
                axum::Json(json!({
                    "resources": ["custom"],
                    "extra": {"key": 42},
                    "hasReferer": headers.contains_key(header::REFERER),
                }))
            }),
        )
        .route("/meta/movie/demo.json", get(|| async { "secret payload" }));
    let base = serve(app).await;
    let client = Client::new(http(), &format!("{base}/manifest.json?config=secret")).unwrap();
    assert_eq!(
        client.query(&Query::Manifest).await.unwrap(),
        json!({"resources":["custom"],"extra":{"key":42},"hasReferer":false})
    );
    let request = "/meta/movie/demo.json".parse().unwrap();
    let error = client.query(&request).await.unwrap_err();
    assert!(matches!(error, ClientError::InvalidResponse));
    assert!(!format!("{error:?} {error}").contains("secret"));
}
