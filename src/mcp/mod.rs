#[cfg(all(test, windows, target_arch = "x86_64"))]
mod beat_this_acceptance;
mod handler;

pub use handler::run_stdio;
use http_body_util::BodyExt;
use hyper::{Request, body::Incoming, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use serde::Serialize;
use std::{sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::watch, task::JoinSet};
use tokio_util::sync::CancellationToken;
use tower_service::Service;

#[derive(Debug, Clone, Default, Serialize)]
pub struct McpStatus {
    pub active: bool,
    pub endpoint: String,
    pub error: Option<String>,
}

pub struct McpRuntime {
    status: watch::Receiver<McpStatus>,
    stop: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl McpRuntime {
    pub(crate) fn start(
        mut local_control: watch::Receiver<Arc<crate::server::ServerSnapshot>>,
        diagnostic_key: uuid::Uuid,
        mut settings: watch::Receiver<Arc<crate::settings::SettingsSnapshot>>,
        stop: CancellationToken,
    ) -> Self {
        let (send, status) = watch::channel(McpStatus::default());
        let stop = stop.child_token();
        let token = stop.clone();
        let task = tokio::spawn(async move {
            let mut current = None;
            let mut listener_task: Option<(
                CancellationToken,
                tokio::task::JoinHandle<std::io::Result<()>>,
            )> = None;
            loop {
                let configured = settings.borrow_and_update().values.mcp.clone();
                let core = {
                    let state = local_control.borrow_and_update();
                    state.bound_address.filter(|_| state.running)
                };
                if !current
                    .as_ref()
                    .is_some_and(|(previous, address)| previous == &configured && *address == core)
                {
                    if let Some((cancel, task)) = listener_task.take() {
                        cancel.cancel();
                        let _ = task.await;
                    }
                    let mut state = McpStatus {
                        endpoint: configured.endpoint.clone(),
                        ..Default::default()
                    };
                    if let Some(core) = core.filter(|_| configured.enabled) {
                        match configured.address() {
                            Ok((address, path)) => match TcpListener::bind(address).await {
                                Ok(listener) => {
                                    let cancel = token.child_token();
                                    let worker_stop = cancel.clone();
                                    listener_task = Some((
                                        cancel,
                                        tokio::spawn(serve(
                                            listener,
                                            path,
                                            core,
                                            diagnostic_key,
                                            configured.clone(),
                                            worker_stop,
                                        )),
                                    ));
                                    state.active = true;
                                }
                                Err(error) => state.error = Some(error.to_string()),
                            },
                            Err(error) => state.error = Some(error.to_string()),
                        }
                    } else if configured.enabled {
                        state.error = Some("LocalControl listener unavailable".into());
                    }
                    send.send_replace(state);
                    current = Some((configured.clone(), core));
                }
                tokio::select! {
                    _ = token.cancelled() => break,
                    changed = settings.changed() => if changed.is_err() { break; },
                    changed = local_control.changed() => if changed.is_err() { break; },
                    outcome = async { match listener_task.as_mut() {
                        Some((_, task)) => task.await,
                        None => std::future::pending().await,
                    }} => {
                        if let Some((cancel, _)) = listener_task.take() { cancel.cancel(); }
                        let error = match outcome {
                            Ok(Err(error)) => error.to_string(),
                            Err(error) => error.to_string(),
                            Ok(Ok(())) => "MCP listener stopped".into(),
                        };
                        send.send_replace(McpStatus { active: false,
                            endpoint: configured.endpoint, error: Some(error) });
                    },
                }
            }
            if let Some((cancel, task)) = listener_task {
                cancel.cancel();
                let _ = task.await;
            }
            send.send_replace(McpStatus::default());
        });
        Self {
            status,
            stop,
            task: Some(task),
        }
    }

    pub async fn shutdown(&mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }

    pub fn observe(&self) -> watch::Receiver<McpStatus> {
        self.status.clone()
    }
}

impl Drop for McpRuntime {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

const HTTP_HEADER_TIMEOUT: Duration = Duration::from_secs(10);

fn http1_builder(header_timeout: Duration) -> hyper::server::conn::http1::Builder {
    let mut builder = hyper::server::conn::http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(header_timeout);
    builder
}

async fn serve(
    listener: TcpListener,
    path: String,
    core: std::net::SocketAddr,
    diagnostic_key: uuid::Uuid,
    settings: crate::settings::McpSettings,
    stop: CancellationToken,
) -> std::io::Result<()> {
    let mut config = StreamableHttpServerConfig::default().with_json_response(true);
    config.cancellation_token = stop.clone();
    config = config.enforce_origin_validation();
    let service = StreamableHttpService::new(
        move || {
            Ok(handler::NeuroMita {
                core,
                allow_write: settings.allow_write,
                allow_content: settings.allow_content,
                diagnostic_key: settings.allow_content.then_some(diagnostic_key),
                core_debug: true,
                timeout: Duration::from_secs(60),
            })
        },
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            _ = stop.cancelled() => break,
            Some(_) = clients.join_next(), if !clients.is_empty() => {},
            accepted = listener.accept(), if clients.len() < 32 => {
                let (socket, _) = accepted?;
                let endpoint = path.clone();
                let service = service.clone();
                let cancel = stop.clone();
                clients.spawn(async move {
                    let handler = service_fn(move |request: Request<Incoming>| {
                        let mut service = service.clone();
                        let endpoint = endpoint.clone();
                        async move {
                            if request.uri().path() != endpoint {
                                let body = http_body_util::Empty::<bytes::Bytes>::new().map_err(|never| match never {}).boxed();
                                let mut response = hyper::Response::new(body);
                                *response.status_mut() = hyper::StatusCode::NOT_FOUND;
                                return Ok::<_, std::convert::Infallible>(response);
                            }
                            service.call(request).await
                        }
                    });
                    tokio::select! {
                        _ = cancel.cancelled() => {},
                        result = http1_builder(HTTP_HEADER_TIMEOUT).serve_connection(TokioIo::new(socket), handler) => {
                            if let Err(error) = result {
                                tracing::debug!(error = %error, "MCP HTTP connection closed");
                            }
                        },
                    }
                });
            }
        }
    }
    clients.abort_all();
    while clients.join_next().await.is_some() {}
    Ok(())
}

#[cfg(test)]
mod http_deadline_tests {
    use super::*;
    use std::{
        convert::Infallible,
        sync::atomic::{AtomicUsize, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn idle_and_partial_http_headers_expire_before_dispatch() {
        for prefix in [
            b"".as_slice(),
            b"POST /mcp HTTP/1.1\r\nHost: local".as_slice(),
        ] {
            let (mut peer, socket) = tokio::io::duplex(1024);
            peer.write_all(prefix).await.unwrap();
            let calls = AtomicUsize::new(0);
            let handler = service_fn(|_: Request<Incoming>| {
                calls.fetch_add(1, Ordering::SeqCst);
                async {
                    Ok::<_, Infallible>(hyper::Response::new(
                        http_body_util::Empty::<bytes::Bytes>::new(),
                    ))
                }
            });
            let error = tokio::time::timeout(
                Duration::from_secs(2),
                http1_builder(Duration::from_millis(100))
                    .serve_connection(TokioIo::new(socket), handler),
            )
            .await
            .unwrap()
            .unwrap_err();
            assert!(error.is_timeout(), "{error}");
            assert_eq!(calls.load(Ordering::SeqCst), 0);
        }
    }

    #[tokio::test]
    async fn header_deadline_does_not_limit_dispatched_response_time() {
        let (mut peer, socket) = tokio::io::duplex(1024);
        let header_timeout = Duration::from_millis(100);
        let handler = service_fn(|_: Request<Incoming>| async move {
            tokio::time::sleep(header_timeout * 3).await;
            Ok::<_, Infallible>(hyper::Response::new(http_body_util::Full::new(
                bytes::Bytes::from_static(b"completed"),
            )))
        });
        let exchange = async {
            peer.write_all(b"GET /mcp HTTP/1.1\r\nHost: local\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            let mut response = Vec::new();
            peer.read_to_end(&mut response).await.unwrap();
            assert!(response.starts_with(b"HTTP/1.1 200"));
            assert!(response.ends_with(b"completed"));
        };
        let (served, ()) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(
                http1_builder(header_timeout).serve_connection(TokioIo::new(socket), handler),
                exchange
            )
        })
        .await
        .unwrap();
        served.unwrap();
    }
}
