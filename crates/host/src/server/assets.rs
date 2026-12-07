use super::secret;
use axum::{
    body::Body,
    extract::Request,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};

pub(super) fn content_security_policy(style_nonce: Option<&str>, socket_origin: Option<&str>) -> header::HeaderValue {
    let nonce = style_nonce.map(|value| format!(" 'nonce-{value}'")).unwrap_or_default();
    let socket = socket_origin.map(|origin| format!(" {origin}")).unwrap_or_default();
    format!("default-src 'self'; script-src 'self'; style-src 'self'{nonce}; style-src-attr 'unsafe-inline'; connect-src 'self'{socket}; img-src 'self' data: blob:; font-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'")
        .parse()
        .unwrap()
}

fn document_socket_origin(headers: &axum::http::HeaderMap) -> Option<String> {
    // Some browsers require an explicit WebSocket scheme in connect-src.
    // Only extend the policy to the document's already-admitted authority.
    let value = crate::remote_access::single(headers, "host").ok()??;
    if !value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':')) {
        return None;
    }
    let authority = value.parse::<axum::http::uri::Authority>().ok()?;
    let host = authority.host();
    if matches!(host, "127.0.0.1" | "localhost") {
        Some(format!("ws://{authority}"))
    } else if host.ends_with(".ts.net") {
        Some(format!("wss://{authority}"))
    } else {
        None
    }
}

pub(super) static ASSETS: include_dir::Dir =
    include_dir::include_dir!("$CARGO_MANIFEST_DIR/../../dist/assets");
pub fn check_embedded_application() -> Result<(), &'static str> {
    let shell = ASSETS.get_file("index.html")
        .and_then(|file| std::str::from_utf8(file.contents()).ok())
        .ok_or("Embedded browser shell unavailable")?;
    for asset in ["app.js", "app.css"] {
        if !shell.contains(&format!("/{asset}"))
            || ASSETS.get_file(asset).is_none_or(|file| file.contents().is_empty())
        {
            return Err("Embedded browser app unavailable");
        }
    }
    if !crate::claude::embedded_bridge_ready() {
        return Err("Embedded Claude bridge unavailable");
    }
    Ok(())
}

pub(super) async fn asset(req: Request) -> Response {
    let path = if req.uri().path() == "/" {
        "index.html"
    } else {
        req.uri().path().trim_start_matches('/')
    };
    match ASSETS.get_file(path) {
        Some(file) => {
            let mut res = if path == "index.html" {
                let nonce = secret();
                let html = std::str::from_utf8(file.contents())
                    .expect("embedded shell is UTF-8")
                    .replace("__DECK_STYLE_NONCE__", &nonce);
                let mut response = Response::new(Body::from(html));
                let socket_origin = document_socket_origin(req.headers());
                response.headers_mut().insert("content-security-policy", content_security_policy(Some(&nonce), socket_origin.as_deref()));
                response
            } else {
                Response::new(Body::from(file.contents()))
            };
            if path.starts_with("chunks/") {
                res.headers_mut().insert(header::CACHE_CONTROL, "public, max-age=31536000, immutable".parse().unwrap());
            }
            res.headers_mut().insert(
                header::CONTENT_TYPE,
                mime_guess::from_path(path)
                    .first_or_octet_stream()
                    .as_ref()
                    .parse()
                    .unwrap(),
            );
            if path == "manifest.webmanifest" {res.headers_mut().insert(header::CONTENT_TYPE,"application/manifest+json".parse().unwrap());}
            if path == "service-worker.js" {res.headers_mut().insert("service-worker-allowed","/".parse().unwrap());}
            res
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
