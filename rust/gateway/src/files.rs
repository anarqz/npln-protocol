// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 anarqz and contributors. Part of npln-protocol: https://github.com/anarqz/npln-protocol
// Free software under the GNU AGPL v3 or later (LICENSE), with the terms in ADDITIONAL-TERMS.md.
//! Files over plain HTTP, on the port of the gRPC calls.
//!
//! A game moves a stored document's attachment (a drawing, a ghost) outside gRPC: a call gives it an address, and its
//! HTTP client (libcurl) sends a `PUT` or a `GET` there. A server gives out addresses under [`FILES`], at a host its
//! certificate covers: the game then reaches them as it reaches the lobby, and no other port has to be open.
//!
//! HTTP/1.1, and HTTP/2 for a client that speaks it. A file is small: it is held whole. Whoever sends one has not said who
//! they are, so nothing of it is read before the backend knows its address and says how large it may be
//! ([`Backend::file_limit`]).

use std::sync::Arc;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use h2::server::SendResponse;
use h2::RecvStream;
use http::header::{HeaderValue, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::log::line;
use crate::{limits, Backend, ConnId};

/// Where the files are: `/files/<name>`. No gRPC path begins like this.
pub const FILES: &str = "/files/";
/// The largest file taken, whatever the backend says.
pub const MAX_FILE: usize = 4 << 20;
/// The longest a request's head, and then its body, may take.
const SLOW: Duration = Duration::from_secs(30);

/// How much of a request's body to read, or its refusal: `announced` is how long the body says it is, at least.
fn room<B: Backend>(backend: &B, method: &Method, path: &str, announced: u64) -> Result<usize, StatusCode> {
    let name = path.strip_prefix(FILES).ok_or(StatusCode::NOT_FOUND)?;
    let limit = match *method {
        Method::PUT | Method::POST => backend.file_limit(name).ok_or(StatusCode::NOT_FOUND)?.min(MAX_FILE),
        Method::GET | Method::HEAD => 0,
        _ => return Err(StatusCode::METHOD_NOT_ALLOWED),
    };
    if announced > limit as u64 { Err(StatusCode::PAYLOAD_TOO_LARGE) } else { Ok(limit) }
}

/// The backend's answer, off the network's threads: it may read a disk.
async fn answer<B: Backend>(backend: Arc<B>, method: Method, path: &str, body: Bytes) -> Response<Bytes> {
    let size = body.len();
    let sent = match method {
        Method::PUT | Method::POST => Some(body),
        Method::GET | Method::HEAD => None,
        _ => return reply(StatusCode::METHOD_NOT_ALLOWED, Bytes::new(), false),
    };
    let Some(name) = path.strip_prefix(FILES).map(str::to_owned) else {
        return reply(StatusCode::NOT_FOUND, Bytes::new(), false);
    };
    let answer = tokio::task::spawn_blocking(move || backend.file(&name, sent.as_deref())).await;
    let (status, bytes) = match answer {
        Ok(Ok(bytes)) => (StatusCode::OK, Bytes::from(bytes)),
        Ok(Err(status)) => (StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), Bytes::new()),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, Bytes::new()),
    };
    // Not the name: whoever has it has the file.
    line(format!("file {method}: in {size} B, out {} B, {}", bytes.len(), status.as_u16()));
    reply(status, bytes, method == Method::HEAD)
}

fn reply(status: StatusCode, body: Bytes, head_only: bool) -> Response<Bytes> {
    let length = body.len();
    let mut r = Response::new(if head_only { Bytes::new() } else { body });
    *r.status_mut() = status;
    let h = r.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(CONTENT_LENGTH, HeaderValue::from(length));
    r
}

async fn http1_request<B: Backend>(req: Request<Incoming>, backend: Arc<B>) -> Response<Bytes> {
    let (head, body) = req.into_parts();
    // Before the body is asked for (`Expect: 100-continue`).
    let limit = match room(&*backend, &head.method, head.uri.path(), hyper::body::Body::size_hint(&body).lower()) {
        Ok(limit) => limit,
        Err(status) => return reply(status, Bytes::new(), false),
    };
    match tokio::time::timeout(SLOW, Limited::new(body, limit).collect()).await {
        Ok(Ok(body)) => answer(backend, head.method, head.uri.path(), body.to_bytes()).await,
        Ok(Err(_)) => reply(StatusCode::PAYLOAD_TOO_LARGE, Bytes::new(), false),
        Err(_) => reply(StatusCode::REQUEST_TIMEOUT, Bytes::new(), false),
    }
}

/// A connection that speaks HTTP/1.1.
pub(crate) async fn serve_http1<T, B>(io: T, conn: ConnId, backend: Arc<B>)
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    B: Backend,
{
    let service = hyper::service::service_fn(move |req| {
        let backend = backend.clone();
        async move { Ok::<_, std::convert::Infallible>(http1_request(req, backend).await.map(Full::new)) }
    });
    let serving = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(SLOW)
        .max_buf_size(limits::MAX_HEADER_LIST as usize)
        .serve_connection(TokioIo::new(io), service);
    match tokio::time::timeout(limits::IDLE_CONNECTION, serving).await {
        Ok(Err(e)) if !e.is_timeout() && !e.is_incomplete_message() => line(format!("conn {conn}: {e}")),
        _ => line(format!("conn {conn} closed (HTTP/1.1)")),
    }
}

/// A request for a file on an HTTP/2 connection, beside the calls.
pub(crate) async fn http2_request<B: Backend>(req: Request<RecvStream>, mut respond: SendResponse<Bytes>, backend: Arc<B>) {
    let (head, mut body) = req.into_parts();
    let limit = room(&*backend, &head.method, head.uri.path(), 0);
    let collected = tokio::time::timeout(SLOW, async {
        let limit = match limit {
            Ok(limit) => limit,
            Err(status) => return Some(Err(status)),
        };
        let mut all = BytesMut::new();
        while let Some(chunk) = body.data().await {
            let chunk = chunk.ok()?;
            let _ = body.flow_control().release_capacity(chunk.len());
            if all.len() + chunk.len() > limit {
                return Some(Err(StatusCode::PAYLOAD_TOO_LARGE));
            }
            all.extend_from_slice(&chunk);
        }
        Some(Ok(all.freeze()))
    });
    let response = match collected.await {
        Ok(Some(Ok(body))) => answer(backend, head.method, head.uri.path(), body).await,
        Ok(Some(Err(status))) => reply(status, Bytes::new(), false),
        Ok(None) => return, // the client is gone
        Err(_) => reply(StatusCode::REQUEST_TIMEOUT, Bytes::new(), false),
    };
    let (head, body) = response.into_parts();
    if let Ok(mut send) = respond.send_response(Response::from_parts(head, ()), body.is_empty()) {
        if !body.is_empty() {
            let _ = send.send_data(body, true);
        }
    }
}
