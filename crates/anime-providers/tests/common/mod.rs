use anime_providers::Request;
use axum::{Router, http::Uri, response::Response, routing::get};
use reqwest::Url;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::net::TcpListener;
pub(crate) struct Origin {
    pub(crate) base: Url,
    calls: Arc<Mutex<Vec<String>>>,
}
impl Origin {
    pub(crate) async fn new(
        reply: impl Fn(&str, &Url) -> Response + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("local fixture");
        let base: Url = format!("http://{}/", listener.local_addr().expect("local fixture"))
            .parse()
            .expect("local fixture");
        let calls = Arc::new(Mutex::new(vec![]));
        let log = calls.clone();
        let root = base.clone();
        let handler = Arc::new(reply);
        let app = Router::new().fallback(get(move |uri: Uri| {
            let path = uri.to_string();
            log.lock().expect("local fixture").push(path.clone());
            let response = handler(&path, &root);
            async move { response }
        }));
        tokio::spawn(async move { axum::serve(listener, app).await.expect("local fixture") });
        Self { base, calls }
    }
    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("local fixture").clone()
    }
}
pub(crate) fn request() -> Request {
    Request::new(Duration::from_secs(4))
}
