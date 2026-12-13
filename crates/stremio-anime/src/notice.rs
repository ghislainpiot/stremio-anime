use axum::{
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use http_range::{HttpRange, HttpRangeParseError};

// Stremio's converter needs a finite duration. The native player records
// frame timestamps as episode progress, so the MP4 holds one frame.
const CLIP: &[u8] = include_bytes!("../media/message.mp4");

pub(crate) async fn preparing(method: Method, headers: HeaderMap) -> impl IntoResponse {
    let range = headers
        .get(header::RANGE)
        .filter(|_| method == Method::GET && !headers.contains_key(header::IF_RANGE));
    (
        [
            (header::CONTENT_TYPE, "video/mp4"),
            (header::ACCEPT_RANGES, "bytes"),
        ],
        video(range.map(|value| value.as_bytes())),
    )
}

fn video(range: Option<&[u8]>) -> Response {
    let size = CLIP.len();
    let Some(range) = range else {
        return CLIP.into_response();
    };
    match HttpRange::parse_bytes(range, size as u64).as_deref() {
        Ok([part]) => {
            let start = usize::try_from(part.start).expect("range starts inside the clip");
            let end = usize::try_from(part.start + part.length).expect("range fits the clip");
            (
                StatusCode::PARTIAL_CONTENT,
                [(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{}/{size}", end - 1),
                )],
                &CLIP[start..end],
            )
                .into_response()
        }
        Err(HttpRangeParseError::NoOverlap) => (
            StatusCode::RANGE_NOT_SATISFIABLE,
            [(header::CONTENT_RANGE, format!("bytes */{size}"))],
        )
            .into_response(),
        // Ignore malformed and multipart requests for this small static file.
        _ => CLIP.into_response(),
    }
}
