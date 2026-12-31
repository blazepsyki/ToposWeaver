//! Packet I/O over the MS-TSGU HTTPS WebSocket or dual HTTP transport.

use core::convert::Infallible;
use core::pin::Pin;
use core::task::{Context, Poll, ready};
use core::time::Duration;
use std::collections::BTreeMap;

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{FutureExt as _, SinkExt as _, StreamExt as _};
use http_body_util::channel::{Channel as BodyChannel, Sender as BodySender};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt as _, Empty};
use hyper::body::{Body, Bytes, Frame, Incoming};
use ironrdp_core::{Decode as _, ReadCursor};
use log::error;
use tokio::sync::oneshot;
use tokio::time::{Sleep, sleep};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::client::generate_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::{Message, http};
use tokio_util::bytes::BytesMut;

use crate::http_auth::{
    AuthStep, GatewayHttpAuth, basic_authorization, run_http_auth, split_auth_challenge, www_authenticate_values,
};
use crate::proto::PktHdr;
use crate::{Error, GatewayStream, GwConnectTarget, GwErrorKind, GwLogin, GwOpen, GwSessionAuthentication};

type RdgBody = BoxBody<Bytes, Infallible>;

const MAX_AUTH_RESPONSE_SIZE: usize = 16 * 1024;
const MAX_PACKET_SIZE: usize = 16 * 1024 * 1024;
const OUT_SEED_SIZE: usize = 10;
const PACKET_HEADER_SIZE: usize = 2 /* type */ + 2 /* reserved */ + 4 /* length */;

struct RdgRequestContext<'a> {
    method: &'a str,
    connection_id: &'a str,
    target: &'a GwConnectTarget,
    websocket_upgrade: bool,
}

/// Session cookies returned by an RD Gateway or its load balancer.
///
/// MS-TSGU can establish its OUT and IN channels on different connections, so
/// cookies returned by either authenticated request are replayed on the next one.
#[derive(Default)]
struct GatewayCookies {
    values: BTreeMap<String, String>,
}

impl GatewayCookies {
    fn capture(&mut self, headers: &http::HeaderMap) {
        for value in &headers.get_all(hyper::header::SET_COOKIE) {
            let Ok(value) = value.to_str() else {
                continue;
            };
            let Some((name, value)) = value.split(';').next().and_then(|cookie| cookie.split_once('=')) else {
                continue;
            };
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            self.values.insert(name.to_owned(), format!("{name}={value}"));
        }
    }

    fn header_value(&self) -> Option<String> {
        (!self.values.is_empty()).then(|| self.values.values().cloned().collect::<Vec<_>>().join("; "))
    }
}

/// Backing transport for MS-TSGU protocol packets after HTTP setup.
pub(crate) enum PacketIo {
    WebSocket {
        sink: SplitSink<WebSocketStream<GatewayStream>, Message>,
        stream: SplitStream<WebSocketStream<GatewayStream>>,
        buf: BytesMut,
    },
    /// Legacy dual channel: read from the OUT response body and write to the IN request body.
    DualHttp {
        out_body: Incoming,
        out_buf: BytesMut,
        in_tx: Option<BodySender<Bytes>>,
        in_response: Option<tokio::task::JoinHandle<Result<(), Error>>>,
        _out_stop_tx: oneshot::Sender<()>,
        _out_conn: tokio::task::JoinHandle<()>,
        _in_conn: tokio::task::JoinHandle<()>,
    },
}

pub(crate) struct GatewayTransport {
    pub(crate) io: PacketIo,
    pub(crate) session_authentication: GwSessionAuthentication,
}

impl PacketIo {
    pub(crate) async fn send_bytes(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.check_in_response()?;
        match self {
            PacketIo::WebSocket { sink, .. } => {
                sink.send(Message::Binary(Bytes::copy_from_slice(bytes)))
                    .await
                    .map_err(|e| custom_err!("websocket send", e))?;
                Ok(())
            }
            PacketIo::DualHttp { in_tx, .. } => {
                let in_tx = in_tx
                    .as_mut()
                    .ok_or_else(|| Error::new("dual-http in stream closed", GwErrorKind::Connect))?;
                in_tx
                    .send_data(Bytes::copy_from_slice(bytes))
                    .await
                    .map_err(|e| custom_err!("dual-http send", e))?;
                Ok(())
            }
        }
    }

    /// Finishes the WebSocket or dual HTTP IN stream so local write-side EOF can complete.
    pub(crate) async fn close(&mut self) -> Result<(), Error> {
        self.check_in_response()?;
        match self {
            PacketIo::WebSocket { sink, .. } => {
                sink.send(Message::Close(None))
                    .await
                    .map_err(|e| custom_err!("websocket close", e))?;
                sink.flush()
                    .await
                    .map_err(|e| custom_err!("websocket close flush", e))?;
                Ok(())
            }
            PacketIo::DualHttp { in_tx, in_response, .. } => {
                let _ = in_tx.take();
                if let Some(response) = in_response.take() {
                    response
                        .await
                        .map_err(|e| custom_err!("dual-http in response task", e))??;
                }
                Ok(())
            }
        }
    }

    /// Reads one complete MS-TSGU packet. It may span several WebSocket messages, and a message may hold several.
    ///
    /// Returns `Ok(None)` on a clean close or an exhausted stream. No data is lost if the future is dropped.
    pub(crate) async fn read_packet_buf(&mut self) -> Result<Option<Bytes>, Error> {
        loop {
            self.check_in_response()?;
            let buf = match self {
                PacketIo::WebSocket { buf, .. } => buf,
                PacketIo::DualHttp { out_buf, .. } => out_buf,
            };
            if let Some(packet) = take_packet(buf)? {
                return Ok(Some(packet));
            }
            let empty = buf.is_empty();
            if !self.pull().await? {
                return if empty { Ok(None) } else { Err(Error::new("packet truncated", GwErrorKind::PacketEof)) };
            }
        }
    }

    /// Receives more data. Returns `false` at the end of the stream.
    async fn pull(&mut self) -> Result<bool, Error> {
        match self {
            PacketIo::WebSocket { stream, buf, .. } => loop {
                match stream.next().await {
                    None | Some(Ok(Message::Close(_))) => return Ok(false),
                    Some(Ok(Message::Binary(data))) => {
                        buf.extend_from_slice(&data);
                        return Ok(true);
                    }
                    // The WebSocket answers pings itself.
                    Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                    Some(Ok(Message::Text(_))) => return Err(Error::new("websocket text", GwErrorKind::Decode)),
                    Some(Err(e)) => return Err(custom_err!("websocket read", e)),
                }
            },
            PacketIo::DualHttp { out_body, out_buf, .. } => pull_body_chunk(out_body, out_buf).await,
        }
    }

    fn check_in_response(&mut self) -> Result<(), Error> {
        let PacketIo::DualHttp { in_response, .. } = self else {
            return Ok(());
        };
        let Some(task) = in_response.as_ref() else {
            return Ok(());
        };
        if !task.is_finished() {
            return Ok(());
        }
        let task = in_response
            .take()
            .ok_or_else(|| Error::new("dual-http in response task missing", GwErrorKind::Connect))?;
        let result = task
            .now_or_never()
            .ok_or_else(|| Error::new("dual-http in response task pending", GwErrorKind::Connect))?;
        result.map_err(|e| custom_err!("dual-http in response task", e))?
    }
}

/// Open a transport to the gateway, preferring a WebSocket upgrade and falling back to dual HTTP.
pub(crate) async fn open_gateway_transport(target: &GwConnectTarget, open: &GwOpen) -> Result<GatewayTransport, Error> {
    let out_stream = open().await.map_err(|e| custom_err!("open out connection", e))?;
    let connection_id = format!("{{{}}}", uuid::Uuid::new_v4());
    let out_io = hyper_util::rt::tokio::TokioIo::new(out_stream);
    let (mut out_sender, out_conn) = hyper::client::conn::http1::handshake(out_io)
        .await
        .map_err(|e| custom_err!("http/1 out handshake", e))?;
    let (out_stop_tx, out_stop_rx) = oneshot::channel();
    let mut out_conn = Box::pin(out_conn.without_shutdown());
    let out_conn_jh = tokio::task::spawn(async move {
        tokio::select! {
            result = &mut out_conn => {
                match result {
                    Ok(parts) => Some(parts),
                    Err(error) => {
                        error!("RD Gateway OUT HTTP connection error: {error:?}");
                        None
                    }
                }
            }
            _ = out_stop_rx => None,
        }
    });

    let mut cookies = GatewayCookies::default();
    let context = RdgRequestContext {
        method: "RDG_OUT_DATA",
        connection_id: &connection_id,
        target,
        websocket_upgrade: true,
    };
    let authenticated = authenticated_rdg_request(&mut out_sender, &context, &mut cookies, None).await?;
    let session_authentication = authenticated.session_authentication;
    let response = authenticated.response;

    let io = match response.status() {
        http::StatusCode::SWITCHING_PROTOCOLS => {
            let parts = out_conn_jh
                .await
                .map_err(|e| custom_err!("websocket upgrade join", e))?
                .ok_or_else(|| Error::new("websocket upgrade connection lost", GwErrorKind::Connect))?;
            // Data that the gateway sent right after its response belongs to the WebSocket.
            let stream =
                WebSocketStream::from_partially_read(parts.io.into_inner(), parts.read_buf.to_vec(), Role::Client, None)
                    .await;
            let (sink, stream) = stream.split();
            PacketIo::WebSocket { sink, stream, buf: BytesMut::new() }
        }
        http::StatusCode::OK => {
            let mut out_body = response.into_body();
            let out_buf = skip_out_seed(&mut out_body).await?;
            drop(out_sender);
            let out_conn = tokio::spawn(async move {
                let _ = out_conn_jh.await;
            });
            let in_stream = open().await.map_err(|e| custom_err!("open in connection", e))?;
            open_in_channel(
                in_stream,
                target,
                &connection_id,
                &mut cookies,
                out_body,
                out_buf,
                out_stop_tx,
                out_conn,
                session_authentication,
            )
            .await?
        }
        status => return Err(Error::new("rdg out data", GwErrorKind::HttpStatus(status.as_u16()))),
    };
    Ok(GatewayTransport { io, session_authentication })
}

#[expect(
    clippy::too_many_arguments,
    reason = "carries both established dual HTTP channel states"
)]
async fn open_in_channel(
    in_stream: GatewayStream,
    target: &GwConnectTarget,
    connection_id: &str,
    cookies: &mut GatewayCookies,
    out_body: Incoming,
    out_buf: BytesMut,
    out_stop_tx: oneshot::Sender<()>,
    out_conn: tokio::task::JoinHandle<()>,
    session_authentication: GwSessionAuthentication,
) -> Result<PacketIo, Error> {
    let in_io = hyper_util::rt::tokio::TokioIo::new(in_stream);
    let (mut in_sender, in_conn) = hyper::client::conn::http1::handshake(in_io)
        .await
        .map_err(|e| custom_err!("http/1 in handshake", e))?;
    let in_conn = tokio::spawn(async move {
        if let Err(error) = in_conn.await {
            error!("RD Gateway IN HTTP connection error: {error:?}");
        }
    });

    let context = RdgRequestContext {
        method: "RDG_IN_DATA",
        connection_id,
        target,
        websocket_upgrade: false,
    };
    let authenticated =
        authenticated_rdg_request(&mut in_sender, &context, cookies, Some(session_authentication)).await?;
    let response = authenticated.response;
    if response.status() != http::StatusCode::OK {
        return Err(Error::new("rdg in data", GwErrorKind::HttpStatus(response.status().as_u16())));
    }
    drain_response_body(response.into_body(), "drain rdg in authentication body").await?;

    let (in_tx, in_body) = BodyChannel::<Bytes>::new(16);
    let write_req = build_rdg_request(&context, None, false, cookies, HeadFirst::new(in_body).boxed(), true)?;

    let in_response = tokio::spawn(async move {
        let response = in_sender
            .send_request(write_req)
            .await
            .map_err(|e| custom_err!("send rdg in data request", e))?;
        let status = response.status();
        drain_response_body(response.into_body(), "drain rdg in data response").await?;
        if status != http::StatusCode::OK {
            return Err(Error::new("rdg in data", GwErrorKind::HttpStatus(status.as_u16())));
        }
        Ok(())
    });

    Ok(PacketIo::DualHttp {
        out_body,
        out_buf,
        in_tx: Some(in_tx),
        in_response: Some(in_response),
        _out_stop_tx: out_stop_tx,
        _out_conn: out_conn,
        _in_conn: in_conn,
    })
}

/// Sends the body a moment after the request head.
///
/// rdpgw discards everything it receives first on this connection, because it expects only the head there. A packet
/// that arrives together with the head would be lost, and the gateway does not say when it has read the head.
struct HeadFirst<B> {
    body: B,
    delay: Option<Pin<Box<Sleep>>>,
}

impl<B> HeadFirst<B> {
    fn new(body: B) -> Self {
        Self { body, delay: Some(Box::pin(sleep(Duration::from_millis(100)))) }
    }
}

impl<B: Body + Unpin> Body for HeadFirst<B> {
    type Data = B::Data;
    type Error = B::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<B::Data>, B::Error>>> {
        // hyper flushes the head while the body is not ready.
        if let Some(delay) = &mut self.delay {
            ready!(delay.as_mut().poll(cx));
            self.delay = None;
        }
        Pin::new(&mut self.body).poll_frame(cx)
    }
}

async fn authenticated_rdg_request(
    sender: &mut hyper::client::conn::http1::SendRequest<RdgBody>,
    context: &RdgRequestContext<'_>,
    cookies: &mut GatewayCookies,
    requested_session_authentication: Option<GwSessionAuthentication>,
) -> Result<AuthenticatedRdgResponse, Error> {
    let mut http_auth: Option<GatewayHttpAuth> = None;
    let password = match &context.target.login {
        GwLogin::Password { user, password } => Some((user, password)),
        GwLogin::Token(_) => None,
    };
    let default = if password.is_some() { GwSessionAuthentication::Http } else { GwSessionAuthentication::Token };
    let mut session_authentication = requested_session_authentication.unwrap_or(default);
    let mut authorization =
        (session_authentication == GwSessionAuthentication::NtlmSspi).then(|| "SSPI_NTLM".to_owned());
    let mut use_basic = false;
    const MAX_AUTH_ROUNDS: usize = 8;

    for _ in 0..MAX_AUTH_ROUNDS {
        let request = build_rdg_request(
            context,
            authorization.as_deref(),
            use_basic,
            cookies,
            empty_rdg_body(),
            false,
        )?;
        let response = sender
            .send_request(request)
            .await
            .map_err(|e| custom_err!("send rdg authentication request", e))?;
        cookies.capture(response.headers());

        if response.status() != http::StatusCode::UNAUTHORIZED {
            if let Some(mut auth) = http_auth {
                let challenges: Vec<String> = www_authenticate_values(response.headers())
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
                run_http_auth(move || auth.finish_www_authenticate(challenges.iter().map(String::as_str))).await?;
            }
            return Ok(AuthenticatedRdgResponse {
                response,
                session_authentication,
            });
        }

        // A gateway that takes tokens does not ask for HTTP authentication.
        let Some((user, pass)) = password else {
            return Err(Error::new("rdg authentication", GwErrorKind::UnsupportedAuthentication));
        };
        if use_basic || requested_session_authentication == Some(GwSessionAuthentication::NtlmSspi) {
            return Err(Error::new("rdg authentication", GwErrorKind::LoginRefused));
        }

        let challenges: Vec<String> = www_authenticate_values(response.headers())
            .into_iter()
            .map(str::to_owned)
            .collect();
        drain_response_body(response.into_body(), "drain rdg authentication body").await?;

        let (user, pass) = (user.clone(), pass.clone());
        let target_name = format!("HTTP/{}", context.target.gw_host);
        let step = if requested_session_authentication.is_none()
            && http_auth.is_none()
            && challenges
                .iter()
                .any(|challenge| split_auth_challenge(challenge, "SSPI_NTLM").is_some())
        {
            session_authentication = GwSessionAuthentication::NtlmSspi;
            AuthStep::Continue("SSPI_NTLM".to_owned())
        } else if let Some(mut auth) = http_auth.take() {
            let (auth, step) = run_http_auth(move || {
                let refs: Vec<&str> = challenges.iter().map(String::as_str).collect();
                let step = auth.step_www_authenticate(refs)?;
                Ok((auth, step))
            })
            .await?;
            http_auth = Some(auth);
            step
        } else {
            let (auth, step) = run_http_auth(move || {
                let refs: Vec<&str> = challenges.iter().map(String::as_str).collect();
                GatewayHttpAuth::from_challenges(&user, &pass, Some(target_name), &refs)
            })
            .await?;
            http_auth = auth;
            step
        };

        match step {
            AuthStep::Continue(next) => authorization = Some(next),
            AuthStep::TryBasic => use_basic = true,
            // The gateway asks again although it has the whole answer.
            AuthStep::Complete => return Err(Error::new("rdg authentication", GwErrorKind::LoginRefused)),
        }
    }

    Err(Error::new("rdg authentication rounds exceeded", GwErrorKind::LoginRefused))
}

struct AuthenticatedRdgResponse {
    response: http::Response<Incoming>,
    session_authentication: GwSessionAuthentication,
}

fn empty_rdg_body() -> RdgBody {
    Empty::<Bytes>::new().boxed()
}

fn host_header(target: &GwConnectTarget) -> String {
    let host = if target.gw_host.contains(':') { format!("[{}]", target.gw_host) } else { target.gw_host.clone() };
    if target.gw_port == 443 { host } else { format!("{host}:{}", target.gw_port) }
}

fn build_rdg_request(
    context: &RdgRequestContext<'_>,
    authorization: Option<&str>,
    use_basic: bool,
    cookies: &GatewayCookies,
    body: RdgBody,
    content_type: bool,
) -> Result<http::Request<RdgBody>, Error> {
    let mut request = http::Request::builder()
        .method(context.method)
        .uri("/remoteDesktopGateway/")
        .header(hyper::header::HOST, host_header(context.target))
        .header("Rdg-Connection-Id", context.connection_id)
        .header(hyper::header::ACCEPT, "*/*")
        .header(hyper::header::CACHE_CONTROL, "no-cache")
        .header(hyper::header::PRAGMA, "no-cache");
    if let Some(cookie_header) = cookies.header_value() {
        request = request.header(hyper::header::COOKIE, cookie_header);
    }
    if context.websocket_upgrade {
        request = request
            .header(hyper::header::CONNECTION, "Upgrade")
            .header(hyper::header::UPGRADE, "websocket")
            .header(hyper::header::SEC_WEBSOCKET_VERSION, "13")
            .header(hyper::header::SEC_WEBSOCKET_KEY, generate_key());
    }
    if use_basic && let GwLogin::Password { user, password } = &context.target.login {
        request = request.header(hyper::header::AUTHORIZATION, basic_authorization(user, password));
    } else if let Some(authorization) = authorization {
        request = request.header(hyper::header::AUTHORIZATION, authorization);
    }
    if content_type {
        request = request.header(hyper::header::CONTENT_TYPE, "application/octet-stream");
    }
    request.body(body).map_err(|e| custom_err!("build rdg request", e))
}

/// Takes the first packet out of `buf` once all of it has arrived.
fn take_packet(buf: &mut BytesMut) -> Result<Option<Bytes>, Error> {
    if buf.len() < PACKET_HEADER_SIZE {
        return Ok(None);
    }
    let mut cursor = ReadCursor::new(buf);
    let header = PktHdr::decode(&mut cursor).map_err(|e| custom_err!("decode packet header", e))?;
    let total = usize::try_from(header.length).map_err(|_| Error::new("packet length", GwErrorKind::Decode))?;
    if !(PACKET_HEADER_SIZE..=MAX_PACKET_SIZE).contains(&total) {
        return Err(Error::new("invalid packet length", GwErrorKind::Decode));
    }
    Ok((buf.len() >= total).then(|| buf.split_to(total).freeze()))
}

async fn pull_body_chunk(body: &mut Incoming, buf: &mut BytesMut) -> Result<bool, Error> {
    loop {
        let Some(frame) = body.frame().await else {
            return Ok(false);
        };
        let frame = frame.map_err(|e| custom_err!("dual-http out read", e))?;
        let Ok(data) = frame.into_data() else {
            continue;
        };
        if data.is_empty() {
            continue;
        }
        if buf.len().saturating_add(data.len()) > MAX_PACKET_SIZE {
            return Err(Error::new("dual-http packet exceeds limit", GwErrorKind::Decode));
        }
        buf.extend_from_slice(&data);
        return Ok(true);
    }
}

async fn skip_out_seed(body: &mut Incoming) -> Result<BytesMut, Error> {
    let mut skipped = 0usize;
    while skipped < OUT_SEED_SIZE {
        let Some(frame) = body.frame().await else {
            return Ok(BytesMut::new());
        };
        let frame = frame.map_err(|e| custom_err!("read rdg out seed", e))?;
        let Ok(data) = frame.into_data() else {
            continue;
        };
        let needed = OUT_SEED_SIZE - skipped;
        if data.len() <= needed {
            skipped += data.len();
        } else {
            if data.len() - needed > MAX_PACKET_SIZE {
                return Err(Error::new("dual-http packet exceeds limit", GwErrorKind::Decode));
            }
            return Ok(BytesMut::from(&data[needed..]));
        }
    }
    Ok(BytesMut::new())
}

async fn drain_response_body(mut body: Incoming, context: &'static str) -> Result<(), Error> {
    let mut size = 0usize;
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| custom_err!(context, e))?;
        let Ok(data) = frame.into_data() else {
            continue;
        };
        size = size
            .checked_add(data.len())
            .ok_or_else(|| Error::new("http response body too large", GwErrorKind::Decode))?;
        if size > MAX_AUTH_RESPONSE_SIZE {
            return Err(Error::new("http response body too large", GwErrorKind::Decode));
        }
    }
    Ok(())
}
