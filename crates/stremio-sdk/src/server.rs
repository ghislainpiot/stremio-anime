//! Mount an add-on in an application-owned HTTP server.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::State,
    http::{Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use tower_http::cors::{Any, CorsLayer};

use crate::{Addon, HandlerError, PathError, Query, query};

/// Mount at the root or nest under an installation path with [Router::nest].
pub fn router<A: Addon + 'static>(addon: A) -> Router {
    let routes = get(dispatch::<A>).fallback(|| async { error(StatusCode::METHOD_NOT_ALLOWED) });
    Router::new()
        .route("/", routes.clone())
        .route("/{*path}", routes)
        .with_state(Arc::new(addon))
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods([Method::GET, Method::HEAD])
                .allow_headers(Any),
        )
}

async fn dispatch<A: Addon>(State(addon): State<Arc<A>>, method: Method, uri: Uri) -> Response {
    // Axum removes the mount prefix. Keep escapes intact until the codec splits the path.
    let mut request = match uri.path().parse::<Query>() {
        Ok(request) => request,
        Err(PathError::BadRequest) => return error(StatusCode::BAD_REQUEST),
        Err(PathError::NotFound) => return error(StatusCode::NOT_FOUND),
    };
    if let Query::Resource(_, input) = &mut request {
        input.head = method == Method::HEAD;
    }
    let reply = match query(addon.as_ref(), request).await {
        Ok(reply) => reply,
        Err(HandlerError::BadRequest) => return error(StatusCode::BAD_REQUEST),
        Err(HandlerError::NotFound) => return error(StatusCode::NOT_FOUND),
        Err(HandlerError::Failed(_)) => return error(StatusCode::INTERNAL_SERVER_ERROR),
    };

    // Axum's Json response can expose serialization errors.
    let Ok(body) = serde_json::to_vec(&reply) else {
        return error(StatusCode::INTERNAL_SERVER_ERROR);
    };
    let mut response = ([(header::CONTENT_TYPE, "application/json")], body).into_response();
    if let Some(cache) = reply.cache() {
        let directives = [
            ("max-age", cache.cache_max_age),
            ("stale-if-error", cache.stale_error),
            ("stale-while-revalidate", cache.stale_revalidate),
        ]
        .into_iter()
        .filter_map(|(name, seconds)| seconds.map(|value| format!("{name}={value}")))
        .collect::<Vec<_>>();
        if !directives.is_empty() {
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                directives
                    .join(", ")
                    .parse()
                    .expect("ASCII directives and integers"),
            );
        }
    }
    response
}

fn error(status: StatusCode) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "error": status.canonical_reason() })),
    )
        .into_response()
}
