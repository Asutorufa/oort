//! The accept loop: plain HTTP and HTTPS on one port, told apart by the first bytes of each
//! connection.

use std::io;
use std::net::SocketAddr;
use std::pin::pin;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::uri::Authority;
use axum::http::{HeaderMap, Request, StatusCode, Uri, header};
use axum::response::{IntoResponse, Redirect, Response};
use hyper::body::Incoming;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use hyper_util::service::TowerToHyperService;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::{self, AlertDescription};
use tokio_rustls::server::TlsStream;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tower::ServiceExt;

use crate::tls::Protocols;

/// Request extension: whether the connection it arrived on uses TLS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectionScheme {
    pub is_tls: bool,
}

/// The host (and port) the client addressed: the request target's authority (HTTP/2), else
/// the `Host` header.
pub(crate) fn request_authority(headers: &HeaderMap, uri: &Uri) -> Option<Authority> {
    let authority = match uri.authority() {
        Some(a) => a.clone(),
        None => headers.get(header::HOST)?.to_str().ok()?.parse().ok()?,
    };
    (!authority.as_str().contains('@') && !authority.host().is_empty()).then_some(authority)
}

/// Maximum time to wait for open HTTP/TLS connections to close cleanly on shutdown.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// Serves `app` until `shutdown` completes, then lets open connections finish. Requests carry
/// [`ConnectInfo<SocketAddr>`] and [`ConnectionScheme`] extensions.
pub async fn serve(
    listener: TcpListener,
    app: Router,
    protocols: Protocols,
    shutdown: impl Future<Output = ()>,
) {
    let redirect = Router::new().fallback(redirect_to_https);
    let closing = CancellationToken::new();
    let connections = TaskTracker::new();
    let mut shutdown = pin!(shutdown);
    loop {
        let accepted = tokio::select! {
            _ = &mut shutdown => break,
            accepted = listener.accept() => accepted,
        };
        match accepted {
            Ok((stream, peer)) => {
                connections.spawn(connection(
                    stream,
                    peer,
                    app.clone(),
                    redirect.clone(),
                    protocols.clone(),
                    closing.clone(),
                ));
            }
            // The client gave up before being accepted.
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::ConnectionReset
                ) => {}
            // Typically out of file descriptors: wait for some to be freed.
            Err(e) => {
                tracing::error!(error = %e, "accept failed");
                tokio::select! {
                    _ = &mut shutdown => break,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
            }
        }
    }
    drop(listener);
    closing.cancel();
    connections.close();
    if tokio::time::timeout(DRAIN_TIMEOUT, connections.wait())
        .await
        .is_err()
    {
        tracing::debug!(
            remaining = connections.len(),
            "shutdown drain timed out; dropping remaining connections"
        );
    }
}

enum Detected {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

/// Clients that do not trust a self-signed certificate abort the TLS handshake with a
/// certificate alert (browsers and background probes do this repeatedly), so keep it at `trace`.
fn is_untrusted_cert_alert(err: &io::Error) -> bool {
    err.get_ref()
        .and_then(|e| e.downcast_ref::<rustls::Error>())
        .is_some_and(|e| {
            matches!(
                e,
                rustls::Error::AlertReceived(
                    AlertDescription::CertificateUnknown
                        | AlertDescription::UnknownCA
                        | AlertDescription::BadCertificate
                )
            )
        })
}

/// Peeks without consuming: a TLS ClientHello starts with a handshake record (`0x16`) of major
/// version 3, which no HTTP request does.
async fn detect(stream: TcpStream, acceptor: &TlsAcceptor) -> io::Result<Detected> {
    let mut prefix = [0u8; 2];
    let n = stream.peek(&mut prefix).await?;
    let is_tls = n >= 1 && prefix[0] == 0x16 && (n == 1 || prefix[1] == 0x03);
    Ok(if is_tls {
        Detected::Tls(Box::new(acceptor.accept(stream).await?))
    } else {
        Detected::Plain(stream)
    })
}

async fn connection(
    stream: TcpStream,
    peer: SocketAddr,
    app: Router,
    redirect: Router,
    protocols: Protocols,
    closing: CancellationToken,
) {
    let detected = match &protocols.tls {
        None => Detected::Plain(stream),
        Some(acceptor) => {
            let detecting =
                tokio::time::timeout(protocols.handshake_timeout, detect(stream, acceptor));
            let result = tokio::select! {
                _ = closing.cancelled() => return,
                result = detecting => result,
            };
            match result {
                Ok(Ok(detected)) => detected,
                Ok(Err(e)) => {
                    if is_untrusted_cert_alert(&e) {
                        tracing::trace!(%peer, error = %e, "connection setup failed");
                    } else {
                        tracing::debug!(%peer, error = %e, "connection setup failed");
                    }
                    return;
                }
                Err(_) => {
                    tracing::debug!(%peer, "connection setup timed out");
                    return;
                }
            }
        }
    };
    match detected {
        Detected::Plain(stream) => {
            let app = if protocols.tls_required {
                redirect
            } else {
                app
            };
            http(stream, peer, false, app, closing).await;
        }
        Detected::Tls(stream) => http(*stream, peer, true, app, closing).await,
    }
}

/// HTTP/1.1 or HTTP/2 on an established stream.
async fn http<S>(stream: S, peer: SocketAddr, is_tls: bool, app: Router, closing: CancellationToken)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let service = app.map_request(move |req: Request<Incoming>| {
        let mut req = req.map(Body::new);
        req.extensions_mut().insert(ConnectInfo(peer));
        req.extensions_mut().insert(ConnectionScheme { is_tls });
        req
    });
    let builder = Builder::new(TokioExecutor::new());
    let mut conn =
        pin!(builder.serve_connection_with_upgrades(
            TokioIo::new(stream),
            TowerToHyperService::new(service)
        ));
    let result = tokio::select! {
        result = conn.as_mut() => result,
        _ = closing.cancelled() => {
            conn.as_mut().graceful_shutdown();
            conn.await
        }
    };
    if let Err(e) = result {
        tracing::debug!(%peer, error = %e, "connection ended with an error");
    }
}

/// `--tls-mode required`: the same address over HTTPS, keeping method and body (308).
async fn redirect_to_https(headers: HeaderMap, uri: Uri) -> Response {
    let Some(authority) = request_authority(&headers, &uri) else {
        return (StatusCode::BAD_REQUEST, "use HTTPS").into_response();
    };
    let path = uri.path_and_query().map_or("/", |p| p.as_str());
    // `OPTIONS *` has no path to carry over.
    let path = if path.starts_with('/') { path } else { "/" };
    Redirect::permanent(&format!("https://{authority}{path}")).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untrusted_cert_alerts_are_recognized() {
        for alert in [
            AlertDescription::CertificateUnknown,
            AlertDescription::UnknownCA,
            AlertDescription::BadCertificate,
        ] {
            let err = io::Error::new(
                io::ErrorKind::InvalidData,
                rustls::Error::AlertReceived(alert),
            );
            assert!(is_untrusted_cert_alert(&err), "{alert:?}");
        }
        let other = io::Error::new(
            io::ErrorKind::InvalidData,
            rustls::Error::AlertReceived(AlertDescription::HandshakeFailure),
        );
        assert!(!is_untrusted_cert_alert(&other));
        assert!(!is_untrusted_cert_alert(&io::Error::from(
            io::ErrorKind::ConnectionReset
        )));
    }
}
