mod config;
mod dashboard;
mod native;
use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use serde_json::{Value, json};
use std::{env, net::SocketAddr, time::Duration};
use tower_http::services::ServeDir;

#[derive(Clone)]
struct Backend {
    address: SocketAddr,
    client: Client<HttpConnector, Body>,
}

fn clean(h: &mut HeaderMap) {
    let names: Vec<String> = h
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(','))
        .map(|s| s.trim().to_owned())
        .collect();
    for name in names {
        h.remove(name);
    }
    for key in [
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
        h.remove(key);
    }
}

async fn forward(
    State(backend): State<Option<Backend>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut req: Request,
) -> Response {
    let Some(backend) = backend else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"This route requires IRBOARD_BACKEND"})),
        )
            .into_response();
    };
    if req.method() == axum::http::Method::CONNECT || req.headers().contains_key(header::UPGRADE) {
        return StatusCode::NOT_IMPLEMENTED.into_response();
    }
    let path = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str())
        .unwrap_or("/");
    let Ok(uri) = format!("http://{}{}", backend.address, path).parse::<Uri>() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    *req.uri_mut() = uri;
    let h = req.headers_mut();
    clean(h);
    for key in [
        "forwarded",
        "x-forwarded-for",
        "x-forwarded-host",
        "x-forwarded-port",
        "x-forwarded-proto",
        "x-forwarded-prefix",
        "x-real-ip",
        "cf-connecting-ip",
        "true-client-ip",
    ] {
        h.remove(key);
    }
    h.insert("x-forwarded-for", peer.ip().to_string().parse().unwrap());
    match tokio::time::timeout(Duration::from_secs(120), backend.client.request(req)).await {
        Ok(Ok(mut res)) => {
            clean(res.headers_mut());
            res.map(Body::new)
        }
        Ok(Err(_)) => StatusCode::BAD_GATEWAY.into_response(),
        Err(_) => StatusCode::GATEWAY_TIMEOUT.into_response(),
    }
}
async fn app_config() -> Response {
    let path = env::var("IRBOARD_MOBILE")
        .unwrap_or_else(|_| "legacy/resources/rules/default.dm-app.json".into());
    let Ok(bytes) = tokio::fs::read(path).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match config::mobile(&bytes) {
        Some(v) => ([(header::CACHE_CONTROL, "public, max-age=300")], Json(v)).into_response(),
        None => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":"app config is not valid json"})),
        )
            .into_response(),
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let addr: SocketAddr = env::var("IRBOARD_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse()?;
    let backend = env::var("IRBOARD_BACKEND")
        .ok()
        .map(|s| s.parse::<SocketAddr>())
        .transpose()?;
    if let Some(b) = backend
        && (!b.ip().is_loopback() || b.port() == addr.port())
    {
        return Err("use a separate local backend port".into());
    }
    let database = env::var("IRBOARD_DB").ok();
    if database.is_some() && (backend.is_some() || !addr.ip().is_loopback()) {
        return Err("native storage requires loopback and no IRBOARD_BACKEND".into());
    }
    if database.is_none() && env::args().len() > 1 {
        return Err("commands require IRBOARD_DB".into());
    }
    let mut router = Router::new().route(
        "/healthz",
        get(|| async { Json(json!({"status":"ok","service":"irboard-rust"})) }),
    );
    if backend.is_none() || env::var_os("IRBOARD_GUEST").is_some() {
        let data: Value = match env::var("IRBOARD_GUEST") {
            Ok(file) => serde_json::from_slice(&tokio::fs::read(file).await?)?,
            Err(_) => json!({}),
        };
        if !data.is_object() {
            return Err("expected guest settings object".into());
        }
        if backend.is_none() {
            let html = dashboard::render(&data);
            router = router.route("/", get(move || async move { axum::response::Html(html) }));
        }
        let public = config::guest(&data);
        if let Some(db) = database {
            let register = env::var("IRBOARD_REGISTER").as_deref() == Ok("1");
            let guest = &public["data"];
            if register
                && [
                    "is_email_verify",
                    "is_invite_force",
                    "is_recaptcha",
                    "email_whitelist_suffix",
                ]
                .iter()
                .any(|k| guest[*k] != 0)
            {
                return Err(
                    "native registration does not implement the requested verification policy"
                        .into(),
                );
            }
            let base = data["app_url"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("http://{addr}"));
            let Some(api) = native::open(&db, &base, register)? else {
                return Ok(());
            };
            router = router.merge(api.with_state(()));
        }
        router = router.route(
            "/api/v1/guest/comm/config",
            get(move || async move { Json(public) }),
        );
    }
    if backend.is_none() || env::var_os("IRBOARD_MOBILE").is_some() {
        router = router.route("/api/v1/guest/comm/appConfig", get(app_config));
    }
    if backend.is_none() || env::var("IRBOARD_ASSETS").as_deref() == Ok("1") {
        for dir in ["assets", "fonts", "theme/default/assets"] {
            router = router.nest_service(
                &format!("/{dir}"),
                ServeDir::new(format!("legacy/public/{dir}"))
                    .append_index_html_on_directories(false),
            );
        }
    }
    let state = backend.map(|address| Backend {
        address,
        client: Client::builder(TokioExecutor::new()).build_http(),
    });
    let app = router.fallback(forward).with_state(state);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    eprintln!(
        "Listening on {} (backend: {:?})",
        listener.local_addr()?,
        backend
    );
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}
