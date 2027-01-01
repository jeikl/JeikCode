//! 可热切换 HTTP / HTTPS 的统一监听器。
//!
//! 单个 TCP 监听端口可零停机在 HTTP 与 HTTPS 之间切换、热更新证书，同时兼容：
//! - 远程 TLS 客户端（检测 ClientHello 首字节 `0x16` 走 `tokio_rustls`）；
//! - 回环地址 `127.0.0.1` / `::1`（保留桌面壳与本地 CLI 访问不被自签弹窗阻塞）；
//! - Let's Encrypt ACME HTTP-01 验证路径 `/.well-known/acme-challenge/*`；
//! - 其余非回环明文 HTTP 请求（当 HTTPS 激活时自动返回 `308 Permanent Redirect` 到 HTTPS）。

use axum::{
    extract::{Path, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use hyper::{
    body::Incoming,
    service::{service_fn, Service as _},
    Request,
};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder as AutoConnBuilder,
    service::TowerToHyperService,
};
use rustls::ServerConfig;
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, RwLock,
    },
    time::Duration,
};
use tokio::{net::TcpStream, sync::watch};
use tokio_rustls::TlsAcceptor;

/// 请求扩展标记：标识当前请求是通过 TLS 加密连接进来的。
#[derive(Clone, Copy, Debug)]
pub struct IsTlsConnection(pub bool);

/// 进程内热更新 TLS 控制器（主监听与临时远程监听共享）。
#[derive(Default)]
pub struct LiveTlsState {
    https_enabled: AtomicBool,
    server_config: RwLock<Option<Arc<ServerConfig>>>,
    acme_challenges: RwLock<HashMap<String, String>>,
}

impl LiveTlsState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_active(&self, enabled: bool, config: Option<Arc<ServerConfig>>) {
        {
            let mut guard = self
                .server_config
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = config;
        }
        self.https_enabled.store(enabled, Ordering::Release);
    }

    pub fn is_https_enabled(&self) -> bool {
        self.https_enabled.load(Ordering::Acquire)
    }

    pub fn active_server_config(&self) -> Option<Arc<ServerConfig>> {
        if !self.is_https_enabled() {
            return None;
        }
        self.server_config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_acme_challenge(&self, token: String, key_auth: String) {
        let mut guard = self
            .acme_challenges
            .write()
            .unwrap_or_else(|e| e.into_inner());
        guard.insert(token, key_auth);
    }

    pub fn clear_acme_challenge(&self, token: &str) {
        let mut guard = self
            .acme_challenges
            .write()
            .unwrap_or_else(|e| e.into_inner());
        guard.remove(token);
    }

    pub fn get_acme_challenge(&self, token: &str) -> Option<String> {
        self.acme_challenges
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(token)
            .cloned()
    }
}

/// 公开端点：`GET /.well-known/acme-challenge/:token`（供 Let's Encrypt CA 校验域名所有权）。
pub(crate) async fn acme_challenge_handler(
    State(state): State<crate::AppState>,
    Path(token): Path<String>,
) -> Response {
    match state.live_tls.get_acme_challenge(&token) {
        Some(key_auth) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            key_auth,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// 启动可热切换 HTTPS 的监听服务循环（无 CIDR 来源限制）。
pub(crate) async fn serve_listener_with_tls(
    listener: tokio::net::TcpListener,
    router: axum::Router,
    tls: Arc<LiveTlsState>,
    shutdown_rx: Option<watch::Receiver<bool>>,
) -> std::io::Result<()> {
    serve_listener_with_tls_and_cidrs(listener, router, tls, shutdown_rx, None).await
}

/// 启动可热切换 HTTPS 并可选强制来源 IP CIDR 白名单的监听服务循环。
pub(crate) async fn serve_listener_with_tls_and_cidrs(
    listener: tokio::net::TcpListener,
    router: axum::Router,
    tls: Arc<LiveTlsState>,
    shutdown_rx: Option<watch::Receiver<bool>>,
    allowed_cidrs: Option<Arc<Vec<crate::cidr_host::IpCidr>>>,
) -> std::io::Result<()> {
    let mut shutdown_fut = shutdown_rx.map(|rx| Box::pin(crate::shutdown_signal(rx)));
    loop {
        let accepted = match shutdown_fut.as_mut() {
            Some(fut) => {
                tokio::select! {
                    _ = fut => return Ok(()),
                    res = listener.accept() => res,
                }
            }
            None => listener.accept().await,
        };

        let (stream, peer_addr) = match accepted {
            Ok(pair) => pair,
            Err(err) => {
                tracing::debug!(?err, "tcp accept error");
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            }
        };

        let router_clone = router.clone();
        let tls_clone = tls.clone();
        let cidrs_clone = allowed_cidrs.clone();
        tokio::spawn(async move {
            handle_tcp_connection(stream, peer_addr, router_clone, tls_clone, cidrs_clone).await;
        });
    }
}

fn peer_allowed(
    peer_ip: std::net::IpAddr,
    path: &str,
    allowed_cidrs: Option<&[crate::cidr_host::IpCidr]>,
) -> bool {
    if path.starts_with("/.well-known/acme-challenge/") {
        return true;
    }
    let Some(cidrs) = allowed_cidrs else {
        return true;
    };
    cidrs.iter().any(|c| c.contains(peer_ip))
}

fn forbidden_cidr_response() -> axum::response::Response {
    crate::json_error(
        StatusCode::FORBIDDEN,
        "Forbidden: source IP is not allowed by listen address CIDR rules",
    )
    .into_response()
}

async fn handle_tcp_connection(
    stream: TcpStream,
    peer_addr: SocketAddr,
    router: axum::Router,
    tls: Arc<LiveTlsState>,
    allowed_cidrs: Option<Arc<Vec<crate::cidr_host::IpCidr>>>,
) {
    let _ = stream.set_nodelay(true);

    let Some(server_config) = tls.active_server_config() else {
        serve_plain_router(stream, peer_addr, router, false, allowed_cidrs).await;
        return;
    };

    // 探测首字节区分 TLS ClientHello (0x16) 与明文 HTTP
    let mut peek_buf = [0u8; 40];
    let peek_len =
        match tokio::time::timeout(Duration::from_secs(5), stream.peek(&mut peek_buf)).await {
            Ok(Ok(n)) if n > 0 => n,
            _ => return,
        };

    if peek_buf[0] == 0x16 {
        let acceptor = TlsAcceptor::from(server_config);
        match acceptor.accept(stream).await {
            Ok(tls_stream) => {
                serve_tls_router(tls_stream, peer_addr, router, allowed_cidrs).await;
            }
            Err(err) => {
                tracing::debug!(?err, %peer_addr, "tls handshake failed");
            }
        }
        return;
    }

    // 回环连接始终放行 HTTP，确保桌面壳与本地 CLI 健康检查不被阻断
    if peer_addr.ip().is_loopback() {
        serve_plain_router(stream, peer_addr, router, false, allowed_cidrs).await;
        return;
    }

    // 非回环明文 HTTP 仅允许 ACME HTTP-01 验证通过，其余重定向到 HTTPS
    let head = String::from_utf8_lossy(&peek_buf[..peek_len]);
    if head.starts_with("GET /.well-known/acme-challenge/")
        || head.starts_with("HEAD /.well-known/acme-challenge/")
    {
        serve_plain_router(stream, peer_addr, router, false, allowed_cidrs).await;
    } else {
        serve_redirect_https(stream).await;
    }
}

async fn serve_tls_router(
    stream: tokio_rustls::server::TlsStream<TcpStream>,
    peer_addr: SocketAddr,
    router: axum::Router,
    allowed_cidrs: Option<Arc<Vec<crate::cidr_host::IpCidr>>>,
) {
    let peer_ip = crate::cidr_host::to_canonical_ip(peer_addr.ip());
    let svc = service_fn(move |mut req: Request<Incoming>| {
        let cidrs = allowed_cidrs.clone();
        let router = router.clone();
        async move {
            if !peer_allowed(
                peer_ip,
                req.uri().path(),
                cidrs.as_deref().map(Vec::as_slice),
            ) {
                return Ok::<_, std::convert::Infallible>(forbidden_cidr_response());
            }
            req.extensions_mut().insert(IsTlsConnection(true));
            req.extensions_mut()
                .insert(crate::cidr_host::PeerIp(peer_ip));
            let inner = TowerToHyperService::new(router);
            inner.call(req).await
        }
    });
    if let Err(err) = AutoConnBuilder::new(TokioExecutor::new())
        .serve_connection_with_upgrades(TokioIo::new(stream), svc)
        .await
    {
        tracing::debug!(?err, "https connection ended");
    }
}

async fn serve_plain_router(
    stream: TcpStream,
    peer_addr: SocketAddr,
    router: axum::Router,
    is_tls: bool,
    allowed_cidrs: Option<Arc<Vec<crate::cidr_host::IpCidr>>>,
) {
    let peer_ip = crate::cidr_host::to_canonical_ip(peer_addr.ip());
    let svc = service_fn(move |mut req: Request<Incoming>| {
        let cidrs = allowed_cidrs.clone();
        let router = router.clone();
        async move {
            if !peer_allowed(
                peer_ip,
                req.uri().path(),
                cidrs.as_deref().map(Vec::as_slice),
            ) {
                return Ok::<_, std::convert::Infallible>(forbidden_cidr_response());
            }
            if is_tls {
                req.extensions_mut().insert(IsTlsConnection(true));
            }
            req.extensions_mut()
                .insert(crate::cidr_host::PeerIp(peer_ip));
            let inner = TowerToHyperService::new(router);
            inner.call(req).await
        }
    });
    if let Err(err) = AutoConnBuilder::new(TokioExecutor::new())
        .serve_connection_with_upgrades(TokioIo::new(stream), svc)
        .await
    {
        tracing::debug!(?err, "http connection ended");
    }
}

async fn serve_redirect_https(stream: TcpStream) {
    let svc = service_fn(|req: Request<Incoming>| async move {
        let host = req
            .headers()
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("localhost");
        let path_and_query = req
            .uri()
            .path_and_query()
            .map(|pq| pq.as_str())
            .unwrap_or("/");
        let target = format!("https://{host}{path_and_query}");
        let mut resp = StatusCode::PERMANENT_REDIRECT.into_response();
        if let Ok(location) = HeaderValue::from_str(&target) {
            resp.headers_mut().insert(header::LOCATION, location);
        }
        Ok::<_, std::convert::Infallible>(resp)
    });
    let _ = AutoConnBuilder::new(TokioExecutor::new())
        .serve_connection(TokioIo::new(stream), svc)
        .await;
}
