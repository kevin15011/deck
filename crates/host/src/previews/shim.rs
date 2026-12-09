use axum::{
    body::Body,
    http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, header},
};
use http_body_util::BodyExt;
use hyper::{body::Incoming, client::conn::http1, server, service::service_fn, upgrade};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{convert::Infallible, future::Future, net::Ipv4Addr, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::watch,
    task::JoinHandle,
};

pub(crate) struct Shim {
    active: watch::Sender<bool>,
    task: JoinHandle<()>,
}

struct Target {
    port: u16,
    rewrite: bool,
    authority: HeaderValue,
    origin: HeaderValue,
    public_origin: HeaderValue,
}

impl Shim {
    pub(crate) async fn bind() -> std::io::Result<TcpListener> {
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await
    }

    pub(crate) fn start(
        listener: TcpListener,
        port: u16,
        rewrite: bool,
        public_origin: &str,
        enabled: bool,
        until_invalid: impl Future<Output = ()> + Send + 'static,
    ) -> Self {
        let target = Arc::new(Target {
            port,
            rewrite,
            authority: format!("localhost:{port}").parse().unwrap(),
            origin: format!("http://localhost:{port}").parse().unwrap(),
            public_origin: public_origin.parse().unwrap(),
        });
        let (active, state) = watch::channel(enabled);
        let task = tokio::spawn(accept(
            listener,
            target,
            active.clone(),
            state,
            until_invalid,
        ));
        Self { active, task }
    }

    pub(crate) fn disable(&self) {
        self.active.send_replace(false);
    }
}

impl Drop for Shim {
    fn drop(&mut self) {
        self.disable();
        self.task.abort();
    }
}

async fn stopped(mut state: watch::Receiver<bool>) {
    let _ = state.wait_for(|active| !active).await;
}

async fn accept(
    listener: TcpListener,
    target: Arc<Target>,
    active: watch::Sender<bool>,
    state: watch::Receiver<bool>,
    until_invalid: impl Future<Output = ()>,
) {
    tokio::pin!(until_invalid);
    let mut check = *state.borrow();
    loop {
        tokio::select! {
            biased;
            _ = &mut until_invalid, if check => {
                active.send_replace(false);
                check = false;
            }
            stream = listener.accept() => {
                let Ok((stream, _)) = stream else {
                    active.send_replace(false);
                    return;
                };
                let (target, state) = (target.clone(), state.clone());
                tokio::spawn(async move {
                    let _ = server::conn::http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(10))
                        .serve_connection(TokioIo::new(stream), service_fn(move |req| {
                            serve(req, target.clone(), state.clone())
                        }))
                        .with_upgrades()
                        .await;
                });
            }
        }
    }
}

fn empty(status: StatusCode) -> Response<Body> {
    let mut response = Response::builder().status(status);
    if status == StatusCode::SERVICE_UNAVAILABLE {
        response = response.header(header::CONNECTION, "close");
    }
    response.body(Body::empty()).unwrap()
}

fn deck_cookie(name: &str) -> bool {
    name.starts_with("__Host-deck2-")
        || name.starts_with("deck2_")
        || name.starts_with("deck_device_")
}

fn filter_cookies(headers: &mut HeaderMap, response: bool) {
    let key = if response {
        header::SET_COOKIE
    } else {
        header::COOKIE
    };
    let values = headers
        .get_all(&key)
        .iter()
        .filter_map(|value| {
            let text = value.to_str().ok()?;
            let keep = |pair: &str| {
                pair.split_once('=')
                    .is_some_and(|(name, _)| !deck_cookie(name.trim()))
            };
            if response {
                return keep(text.split(';').next()?).then(|| value.clone());
            }
            let text = text
                .split(';')
                .map(str::trim)
                .filter(|pair| keep(pair))
                .collect::<Vec<_>>()
                .join("; ");
            (!text.is_empty())
                .then(|| HeaderValue::from_str(&text).ok())
                .flatten()
        })
        .collect::<Vec<_>>();
    headers.remove(&key);
    for value in values {
        headers.append(&key, value);
    }
}

fn has_token(headers: &HeaderMap, name: HeaderName, token: &str) -> bool {
    headers
        .get_all(name)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|value| value.trim().eq_ignore_ascii_case(token))
}

fn websocket(headers: &HeaderMap) -> bool {
    has_token(headers, header::CONNECTION, "upgrade")
        && has_token(headers, header::UPGRADE, "websocket")
}

fn strip_hop_headers(headers: &mut HeaderMap, upgrade: bool) {
    let nominated = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|value| value.trim().parse::<HeaderName>().ok())
        .collect::<Vec<_>>();
    for key in nominated {
        headers.remove(key);
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-connection",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        headers.remove(name);
    }
    if upgrade {
        headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
        headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    }
}

// Discard trailers, which are hop-specific and must never carry credentials.
fn body(incoming: Incoming) -> Body {
    Body::from_stream(incoming.into_data_stream())
}

async fn serve(
    req: Request<Incoming>,
    target: Arc<Target>,
    state: watch::Receiver<bool>,
) -> Result<Response<Body>, Infallible> {
    let status = if crate::remote_access::funnel(req.headers()) {
        StatusCode::FORBIDDEN
    } else if !*state.borrow() {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        // Keep idle connections available for a 503, while canceling in-flight
        // forwarding and any established upgrade when the preview stops.
        return Ok(tokio::select! {
            biased;
            _ = stopped(state.clone()) => empty(StatusCode::SERVICE_UNAVAILABLE),
            result = forward(req, &target, state) => result.unwrap_or_else(empty),
        });
    };
    Ok(empty(status))
}

async fn forward(
    mut req: Request<Incoming>,
    target: &Target,
    state: watch::Receiver<bool>,
) -> Result<Response<Body>, StatusCode> {
    let ws = websocket(req.headers());
    // Never forward an authority-form CONNECT or let a client select the upstream.
    let path = req
        .uri()
        .path_and_query()
        .filter(|path| path.as_str().starts_with('/'))
        .ok_or(StatusCode::BAD_REQUEST)?
        .clone();
    if req.method() == Method::CONNECT || ws && req.method() != Method::GET {
        return Err(StatusCode::BAD_REQUEST);
    }
    if ws
        && target.rewrite
        && req
            .headers()
            .get_all(header::ORIGIN)
            .iter()
            .any(|origin| origin != target.public_origin)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let downstream = ws.then(|| upgrade::on(&mut req));
    *req.uri_mut() = path.into();
    let headers = req.headers_mut();
    strip_hop_headers(headers, ws);
    filter_cookies(headers, false);
    if target.rewrite {
        headers.insert(header::HOST, target.authority.clone());
        if ws && headers.contains_key(header::ORIGIN) {
            headers.insert(header::ORIGIN, target.origin.clone());
        }
    }

    let stream = tokio::time::timeout(
        Duration::from_secs(3),
        TcpStream::connect((Ipv4Addr::LOCALHOST, target.port)),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .ok_or(StatusCode::BAD_GATEWAY)?;
    let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let upstream_state = state.clone();
    tokio::spawn(async move {
        tokio::select! { _ = stopped(upstream_state) => {}, _ = connection.with_upgrades() => {} }
    });
    let mut response = sender
        .send_request(req.map(body))
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let switching = response.status() == StatusCode::SWITCHING_PROTOCOLS;
    if switching {
        let downstream = downstream
            .filter(|_| websocket(response.headers()))
            .ok_or(StatusCode::BAD_GATEWAY)?;
        let upstream = upgrade::on(&mut response);
        tokio::spawn(async move {
            tokio::select! {
                _ = stopped(state) => {}
                _ = async {
                    if let Ok((down, up)) = tokio::try_join!(downstream, upstream) {
                        let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(down), &mut TokioIo::new(up)).await;
                    }
                } => {}
            }
        });
    }
    strip_hop_headers(response.headers_mut(), switching);
    filter_cookies(response.headers_mut(), true);
    // Clear-Site-Data cookies are shared by the preview and Deck hostnames.
    response.headers_mut().remove("clear-site-data");
    Ok(response.map(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, extract::WebSocketUpgrade, response::IntoResponse, routing::get};
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{
        client_async,
        tungstenite::{Message, client::IntoClientRequest},
    };

    const ORIGIN: &str = "https://box.tailnet.ts.net:10443";

    async fn fixture(rewrite: bool) -> (Shim, u16, u16, JoinHandle<()>) {
        let target = Shim::bind().await.unwrap();
        let port = target.local_addr().unwrap().port();
        let router = Router::new()
            .route(
                "/echo",
                get(|headers: HeaderMap, ws: WebSocketUpgrade| async move {
                    let host = headers[header::HOST].to_str().unwrap().to_owned();
                    let origin = headers[header::ORIGIN].to_str().unwrap().to_owned();
                    ws.on_upgrade(move |mut socket| async move {
                        let _ = socket
                            .send(axum::extract::ws::Message::Text(
                                format!("{host} {origin}").into(),
                            ))
                            .await;
                        while let Some(Ok(message)) = socket.next().await {
                            if socket.send(message).await.is_err() {
                                break;
                            }
                        }
                    })
                }),
            )
            .fallback(|req: Request<Body>| async move {
                let host = req.headers()[header::HOST].to_str().unwrap();
                let cookies = req
                    .headers()
                    .get_all(header::COOKIE)
                    .iter()
                    .map(|value| value.to_str().unwrap())
                    .collect::<Vec<_>>()
                    .join("; ");
                let mut response = format!("{} {host} {cookies}", req.uri()).into_response();
                for cookie in [
                    "__Host-deck2-remote=x; Secure",
                    "deck2_management=x",
                    "app=ok; Path=/",
                    "other=value",
                ] {
                    response
                        .headers_mut()
                        .append(header::SET_COOKIE, cookie.parse().unwrap());
                }
                response
            });
        let app = tokio::spawn(async move { axum::serve(target, router).await.unwrap() });
        let listener = Shim::bind().await.unwrap();
        let local = listener.local_addr().unwrap().port();
        (
            Shim::start(
                listener,
                port,
                rewrite,
                ORIGIN,
                true,
                std::future::pending(),
            ),
            local,
            port,
            app,
        )
    }

    #[tokio::test]
    async fn previews_http_sanitizes_cookies_and_stops_at_the_shim() {
        let (shim, local, target, app) = fixture(true).await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let url = format!("http://127.0.0.1:{local}/docs?index=1");
        let response = client
            .get(&url)
            .header(header::COOKIE, "__Host-deck2-remote=phone; app=keep")
            .header(
                header::COOKIE,
                "deck2_paired_device=pair; deck_device_3333=remember; other=yes",
            )
            .send()
            .await
            .unwrap();
        let cookies = response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|value| value.to_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(cookies, ["app=ok; Path=/", "other=value"]);
        assert_eq!(
            response.text().await.unwrap(),
            format!("/docs?index=1 localhost:{target} app=keep; other=yes")
        );

        let denied = client
            .get(&url)
            .header("another-funnel-indicator", "true")
            .send()
            .await
            .unwrap();
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        shim.disable();
        let stopped = client.get(url).send().await.unwrap();
        assert_eq!(stopped.status(), StatusCode::SERVICE_UNAVAILABLE);
        app.abort();
    }

    #[tokio::test]
    async fn previews_http_can_preserve_the_public_host() {
        let (_shim, local, _, app) = fixture(false).await;
        let response = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://127.0.0.1:{local}/"))
            .header(header::HOST, "box.tailnet.ts.net:10443")
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.text().await.unwrap(),
            "/ box.tailnet.ts.net:10443 "
        );
        app.abort();
    }

    #[tokio::test]
    async fn previews_websocket_rewrites_origin_and_tunnels_both_directions_until_stop() {
        let (shim, local, target, app) = fixture(true).await;
        let url = format!("ws://127.0.0.1:{local}/echo");
        let mut req = url.as_str().into_client_request().unwrap();
        req.headers_mut()
            .insert(header::ORIGIN, ORIGIN.parse().unwrap());
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, local))
            .await
            .unwrap();
        let (mut ws, _) = client_async(req, stream).await.unwrap();
        assert_eq!(
            ws.next().await.unwrap().unwrap().into_text().unwrap(),
            format!("localhost:{target} http://localhost:{target}")
        );
        ws.send(Message::Binary(vec![1, 2, 3].into()))
            .await
            .unwrap();
        assert_eq!(
            ws.next().await.unwrap().unwrap().into_data().as_ref(),
            &[1, 2, 3]
        );

        let mut denied = url.as_str().into_client_request().unwrap();
        denied
            .headers_mut()
            .insert(header::ORIGIN, "https://other.example".parse().unwrap());
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, local))
            .await
            .unwrap();
        let error = client_async(denied, stream).await.unwrap_err();
        assert!(
            matches!(error, tokio_tungstenite::tungstenite::Error::Http(response) if response.status() == StatusCode::FORBIDDEN)
        );

        shim.disable();
        let closed = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap();
        assert!(closed.is_none_or(|message| message.is_err()));
        app.abort();
    }
}
