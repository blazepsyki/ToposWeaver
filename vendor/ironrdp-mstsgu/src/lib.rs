//! Client side of the Terminal Services Gateway Server Protocol ([MS-TSGU]) over HTTPS.
//!
//! This is a reduced and modified copy of `ironrdp-mstsgu`; see `TOPOS-CHANGES.md`.
//!
//! [MS-TSGU]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-tsgu/0007d661-a86d-4e8f-89f7-7f77f8824188

#[macro_use]
mod macros;

mod http_auth;
mod packet_io;
mod proto;

use core::fmt;
use core::fmt::Display;
use core::pin::Pin;
use core::task::{Context, Poll, ready};
use core::time::Duration;
use std::io;
use std::sync::Arc;

use futures_util::FutureExt as _;
use hyper::body::Bytes;
use ironrdp_core::{Decode as _, Encode, ReadCursor, WriteCursor};
use log::{info, warn};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_util::sync::PollSender;

use self::packet_io::{GatewayTransport, PacketIo, open_gateway_transport};
pub use self::proto::gateway_code_label;
use self::proto::{
    ChannelClosePkt, ChannelPkt, ChannelResp, DataPkt, ExtendedAuthPkt, HandshakeReqPkt, HandshakeRespPkt, HttpCapsTy,
    HttpExtendedAuth, KeepalivePkt, PktHdr, PktTy, ReauthMessagePkt, ServiceMessagePkt, TunnelAuthPkt,
    TunnelAuthRespPkt, TunnelReqPkt, TunnelRespPkt,
};

pub trait GatewayIo: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send + ?Sized> GatewayIo for T {}

/// An established TLS connection to the gateway. The caller has verified the peer.
pub type GatewayStream = Box<dyn GatewayIo>;

/// Opens one more TLS connection to the gateway.
///
/// It is called once when the gateway accepts a WebSocket, twice when it needs two HTTP connections, and again each
/// time the gateway asks for reauthentication.
pub type GwOpen = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = io::Result<GatewayStream>> + Send>> + Send + Sync>;

/// Decides whether to accept the gateway's consent message.
pub type GwConsent<'a> = Box<dyn FnOnce(String) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> + Send + 'a>;

/// How the user signs in to the gateway.
#[derive(Clone)]
pub enum GwLogin {
    /// HTTP Negotiate, NTLM or Basic, whichever the gateway offers.
    Password { user: String, password: String },
    /// A token from a pluggable authentication provider (PAA), such as a web login.
    Token(String),
}

#[derive(Clone)]
pub struct GwConnectTarget {
    /// Gateway host without a port. IPv6 literals have no brackets.
    pub gw_host: String,
    pub gw_port: u16,
    pub login: GwLogin,
    /// Name of this computer, shown in the gateway's log.
    pub client_name: String,
    pub server: String,
    pub server_port: u16,
}

pub type Error = ironrdp_error::Error<GwErrorKind>;

/// Gateway authentication selected for the current HTTP connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum GwSessionAuthentication {
    /// Authentication completed during the HTTP or WebSocket setup.
    #[default]
    Http,
    /// NTLM authentication completed with `HTTP_EXTENDED_AUTH_PACKET` messages.
    NtlmSspi,
    /// The token is sent when the tunnel is created.
    Token,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum GwErrorKind {
    Connect,
    /// A nonzero HRESULT returned by the gateway.
    GatewayCode(u32),
    /// Like `GatewayCode`, but the gateway accepted the user and could not open the channel to the server.
    ChannelCode(u32),
    HttpStatus(u16),
    /// The gateway refused the user name or password.
    LoginRefused,
    PacketEof,
    /// The gateway offers no authentication method that this client can use.
    UnsupportedAuthentication,
    ConsentDeclined,
    Custom,
    Encode,
    Decode,
}

trait GwErrorExt {
    fn custom<E>(context: &'static str, e: E) -> Self
    where
        E: core::error::Error + Sync + Send + 'static;
}

impl GwErrorExt for Error {
    #[track_caller]
    fn custom<E>(context: &'static str, e: E) -> Self
    where
        E: core::error::Error + Sync + Send + 'static,
    {
        Self::new(context, GwErrorKind::Custom).with_source(e)
    }
}

impl Display for GwErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let x = match self {
            GwErrorKind::Connect => "connection error",
            GwErrorKind::GatewayCode(code) | GwErrorKind::ChannelCode(code) => match gateway_code_label(*code) {
                Some(label) => return write!(f, "gateway error 0x{code:08x} ({label})"),
                None => return write!(f, "gateway error 0x{code:08x}"),
            },
            GwErrorKind::HttpStatus(status) => return write!(f, "unexpected http status {status}"),
            GwErrorKind::LoginRefused => "login refused",
            GwErrorKind::PacketEof => "PacketEOF",
            GwErrorKind::UnsupportedAuthentication => "unsupported authentication method",
            GwErrorKind::ConsentDeclined => "gateway consent declined",
            GwErrorKind::Custom => "custom",
            GwErrorKind::Encode => "encode",
            GwErrorKind::Decode => "decode",
        };
        f.write_str(x)
    }
}

impl core::error::Error for GwErrorKind {}

struct GwConn {
    target: GwConnectTarget,
    io: PacketIo,
}

type ReauthenticationFuture = Pin<Box<dyn Future<Output = Result<(), Error>> + Send>>;

/// Received packets that the reader has not taken yet.
const INBOUND_PACKETS: usize = 32;
/// `HTTP_DATA_PACKET` has a 16-bit length. Smaller packets keep the delay of later input low.
const MAX_DATA: usize = 16 * 1024;
const KEEPALIVE: Duration = Duration::from_secs(15 * 60);

/// The tunnel to the server behind the gateway. Dropping it closes the connection to the gateway.
pub struct GwClient {
    work: tokio::task::JoinHandle<Result<(), Error>>,
    /// Set once the work task has completed; its `JoinHandle` must not be polled again.
    work_done: bool,
    rx: tokio::sync::mpsc::Receiver<Bytes>,
    rx_buf: Bytes,
    tx: PollSender<Bytes>,
}

impl Drop for GwClient {
    fn drop(&mut self) {
        self.work.abort();
    }
}

impl GwClient {
    /// Opens a tunnel to `target.server`. Consent messages are declined when `consent` is `None`.
    pub async fn connect(
        target: GwConnectTarget,
        open: GwOpen,
        consent: Option<GwConsent<'_>>,
    ) -> Result<GwClient, Error> {
        let GatewayTransport { io, session_authentication } = open_gateway_transport(&target, &open).await?;
        let mut gw = GwConn { target, io };
        gw.handshake(session_authentication).await?;
        let accepted = gw.tunnel(None, consent, None).await?;
        gw.tunnel_auth().await?;
        gw.channel().await?;

        let (in_tx, in_rx) = tokio::sync::mpsc::channel(INBOUND_PACKETS);
        let (out_tx, out_rx) = tokio::sync::mpsc::channel(4);
        Ok(GwClient {
            work: tokio::spawn(gw.run(open, accepted, in_tx, out_rx)),
            work_done: false,
            rx: in_rx,
            rx_buf: Bytes::new(),
            tx: PollSender::new(out_tx),
        })
    }
}

impl GwConn {
    /// Moves data between the gateway and [`GwClient`] until one of them closes.
    async fn run(
        mut self,
        open: GwOpen,
        accepted: Option<String>,
        in_tx: tokio::sync::mpsc::Sender<Bytes>,
        mut out_rx: tokio::sync::mpsc::Receiver<Bytes>,
    ) -> Result<(), Error> {
        let mut keepalive = tokio::time::interval_at(tokio::time::Instant::now() + KEEPALIVE, KEEPALIVE);
        let mut reauthentication: Option<ReauthenticationFuture> = None;
        // Data that did not fit into `in_tx`. Outbound data keeps moving while the reader is busy.
        let mut waiting: Option<Bytes> = None;
        let mut inbound_open = true;

        loop {
            tokio::select! {
                result = async {
                    match &mut reauthentication {
                        Some(reauthentication) => reauthentication.await,
                        None => core::future::pending().await,
                    }
                } => {
                    reauthentication = None;
                    match result {
                        Ok(()) => info!("RD Gateway reauthentication completed"),
                        Err(error) => warn!("RD Gateway reauthentication failed: {}", error.report()),
                    }
                },
                _ = keepalive.tick() => self.send_packet(&KeepalivePkt).await?,
                permit = in_tx.reserve(), if waiting.is_some() => {
                    let data = waiting.take();
                    match (permit, data) {
                        (Ok(permit), Some(data)) => permit.send(data),
                        // Reader gone or shutdown closed the inbound channel.
                        // Keep draining outbound bytes before closing the transport.
                        _ => inbound_open = false,
                    }
                },
                next = self.io.read_packet_buf(), if waiting.is_none() => {
                    let Some(msg) = next? else { return Ok(()) };
                    let (hdr, body) = split_packet(msg)?;
                    let mut cur = ReadCursor::new(&body);
                    match hdr.ty {
                        PktTy::Keepalive => {}
                        PktTy::Data => {
                            let packet = DataPkt::decode(&mut cur).map_err(|e| custom_err!("PktDecode", e))?;
                            if inbound_open && !packet.data.is_empty() {
                                waiting = Some(body.slice_ref(packet.data));
                            }
                        }
                        PktTy::ServiceMessage => {
                            let msg = ServiceMessagePkt::decode(&mut cur).map_err(|e| custom_err!("PktDecode", e))?;
                            warn!("RD Gateway service message: {}", msg.message);
                        }
                        PktTy::ReauthMessage => {
                            let msg = ReauthMessagePkt::decode(&mut cur).map_err(|e| custom_err!("PktDecode", e))?;
                            if reauthentication.is_some() {
                                return Err(Error::new("gateway reauthentication already pending", GwErrorKind::Connect));
                            }
                            info!("RD Gateway requested reauthentication");
                            let (target, open, accepted) = (self.target.clone(), open.clone(), accepted.clone());
                            reauthentication = Some(Box::pin(async move {
                                let transport = open_gateway_transport(&target, &open).await?;
                                let mut secondary = GwConn { target, io: transport.io };
                                secondary.handshake(transport.session_authentication).await?;
                                secondary.tunnel(Some(msg.reauth_tunnel_context), None, accepted).await?;
                                secondary.tunnel_auth().await?;
                                // A reauthentication channel only updates authorization state for the
                                // original connection and never carries application data.
                                secondary.channel().await?;
                                Ok(())
                            }));
                        }
                        PktTy::ChannelClose | PktTy::ChannelCloseResponse => {
                            let close = ChannelClosePkt::decode(&mut cur).map_err(|e| custom_err!("PktDecode", e))?;
                            if hdr.ty == PktTy::ChannelClose {
                                let mut buf = [0; 32];
                                let len = {
                                    let mut cur = WriteCursor::new(&mut buf);
                                    ChannelClosePkt { status_code: 0 }
                                        .encode_as(PktTy::ChannelCloseResponse, &mut cur)
                                        .map_err(|e| custom_err!("PktEncode", e))?;
                                    cur.pos()
                                };
                                // The gateway may already have closed the connection.
                                let _ = self.io.send_bytes(&buf[..len]).await;
                            }
                            return match close.status_code {
                                0 => Ok(()),
                                code => Err(Error::new("channel closed", GwErrorKind::GatewayCode(code))),
                            };
                        }
                        ty => warn!("Unhandled gw packet type {ty:?}"),
                    }
                },
                next = out_rx.recv() => {
                    match next {
                        Some(data) => self.send_packet(&DataPkt { data: &data }).await?,
                        // Local write-side close: finish the transport so poll_shutdown can complete.
                        None => return self.io.close().await,
                    }
                }
            }
        }
    }

    async fn send_packet<E: Encode>(&mut self, payload: &E) -> Result<(), Error> {
        let mut buf = vec![0; payload.size()];
        let pos = {
            let mut cur = WriteCursor::new(&mut buf);
            payload
                .encode(&mut cur)
                .map_err(|e| Error::new("packet encode", GwErrorKind::Encode).with_source(e))?;
            cur.pos()
        };
        self.io.send_bytes(&buf[..pos]).await
    }

    async fn read_packet(&mut self, ty: PktTy, context: &'static str) -> Result<Bytes, Error> {
        loop {
            let msg = self.io.read_packet_buf().await?.ok_or_else(|| Error::new(context, GwErrorKind::PacketEof))?;
            let (hdr, body) = split_packet(msg)?;
            match hdr.ty {
                PktTy::Keepalive => {}
                found if found == ty => return Ok(body),
                _ => return Err(Error::new(context, GwErrorKind::Decode)),
            }
        }
    }

    async fn handshake(&mut self, session_authentication: GwSessionAuthentication) -> Result<(), Error> {
        let wanted = match session_authentication {
            GwSessionAuthentication::Http => HttpExtendedAuth::HTTP_EXTENDED_AUTH_NONE,
            GwSessionAuthentication::NtlmSspi => HttpExtendedAuth::HTTP_EXTENDED_AUTH_SSPI_NTLM,
            GwSessionAuthentication::Token => HttpExtendedAuth::HTTP_EXTENDED_AUTH_PAA,
        };
        let hs = HandshakeReqPkt { ver_major: 1, ver_minor: 0, extended_auth: wanted, ..HandshakeReqPkt::default() };
        self.send_packet(&hs).await?;
        let bytes = self.read_packet(PktTy::HandshakeResp, "Handshake").await?;

        let mut cur = ReadCursor::new(&bytes);
        let resp = HandshakeRespPkt::decode(&mut cur).map_err(|_| Error::new("Handshake", GwErrorKind::Decode))?;
        if resp.error_code != 0 {
            return Err(Error::new("Handshake", GwErrorKind::GatewayCode(resp.error_code)));
        }
        if resp.ver_major != 1 || resp.ver_minor != 0 || resp.server_version != 0 {
            return Err(Error::new("Handshake", GwErrorKind::Connect));
        }
        if !cur.eof() {
            return Err(Error::new("Handshake", GwErrorKind::Decode));
        }
        if !resp.extended_auth.contains(wanted) {
            return Err(Error::new("Handshake", GwErrorKind::UnsupportedAuthentication));
        }
        if session_authentication == GwSessionAuthentication::NtlmSspi {
            self.extended_auth_sspi_ntlm().await?;
        }
        Ok(())
    }

    async fn extended_auth_sspi_ntlm(&mut self) -> Result<(), Error> {
        let GwLogin::Password { user, password } = &self.target.login else {
            return Err(Error::new("extended authentication", GwErrorKind::UnsupportedAuthentication));
        };
        let mut auth = http_auth::GatewayHttpAuth::new_extended_auth_ntlm(user, password)?;
        let (token, mut complete) = auth.step_extended_auth(None)?;
        self.send_packet(&ExtendedAuthPkt { error_code: 0, auth_blob: token }).await?;

        loop {
            let bytes = self.read_packet(PktTy::ExtendedAuth, "extended authentication").await?;
            let mut cur = ReadCursor::new(&bytes);
            let response = ExtendedAuthPkt::decode(&mut cur)
                .map_err(|_| Error::new("extended authentication", GwErrorKind::Decode))?;
            if !cur.eof() {
                return Err(Error::new("extended authentication", GwErrorKind::Decode));
            }
            if response.error_code != 0 {
                return Err(Error::new(
                    "extended authentication",
                    GwErrorKind::GatewayCode(response.error_code),
                ));
            }
            if complete {
                if response.auth_blob.is_empty() {
                    return Ok(());
                }
                return Err(Error::new("extended authentication", GwErrorKind::Connect));
            }
            if response.auth_blob.is_empty() {
                return Err(Error::new("extended authentication", GwErrorKind::Connect));
            }

            let (token, is_complete) = auth.step_extended_auth(Some(&response.auth_blob))?;
            if token.is_empty() {
                return Err(Error::new("extended authentication", GwErrorKind::Connect));
            }
            self.send_packet(&ExtendedAuthPkt { error_code: 0, auth_blob: token }).await?;
            complete = is_complete;
        }
    }

    /// Creates the tunnel and returns the consent message that was accepted, if there was one.
    ///
    /// `accepted` is the message that the user has accepted before; it is not asked again.
    async fn tunnel(
        &mut self,
        reauth_tunnel_context: Option<u64>,
        consent: Option<GwConsent<'_>>,
        accepted: Option<String>,
    ) -> Result<Option<String>, Error> {
        let req = TunnelReqPkt {
            // No observed server works without this capability.
            caps: HttpCapsTy::MessagingConsentSign.as_u32() | HttpCapsTy::Reauth.as_u32(),
            reauth_tunnel_context,
            paa_cookie: match &self.target.login {
                GwLogin::Token(token) => Some(token.clone()),
                GwLogin::Password { .. } => None,
            },
            ..TunnelReqPkt::default()
        };
        self.send_packet(&req).await?;

        let bytes = self.read_packet(PktTy::TunnelResp, "Tunnel").await?;
        let mut cur = ReadCursor::new(&bytes);
        let resp = TunnelRespPkt::decode(&mut cur).map_err(|_| Error::new("Tunnel", GwErrorKind::Decode))?;
        if resp.status_code != 0 {
            return Err(Error::new("Tunnel", GwErrorKind::GatewayCode(resp.status_code)));
        }
        if !cur.eof() {
            return Err(Error::new("Tunnel", GwErrorKind::Decode));
        }
        if resp.consent_msg.is_empty() {
            return Ok(None);
        }
        let message = decode_consent_message(&resp.consent_msg)?;
        let agreed = accepted.as_ref() == Some(&message)
            || match consent {
                Some(consent) => consent(message.clone()).await,
                None => false,
            };
        if agreed { Ok(Some(message)) } else { Err(Error::new("Tunnel", GwErrorKind::ConsentDeclined)) }
    }

    async fn tunnel_auth(&mut self) -> Result<(), Error> {
        let req = TunnelAuthPkt { fields_present: 0, client_name: self.target.client_name.clone() };
        self.send_packet(&req).await?;

        let bytes = self.read_packet(PktTy::TunnelAuthResponse, "TunnelAuth").await?;
        let mut cur = ReadCursor::new(&bytes);
        let resp = TunnelAuthRespPkt::decode(&mut cur).map_err(|_| Error::new("TunnelAuth", GwErrorKind::Decode))?;
        if resp.error_code != 0 {
            return Err(Error::new("TunnelAuth", GwErrorKind::GatewayCode(resp.error_code)));
        }
        Ok(())
    }

    async fn channel(&mut self) -> Result<(), Error> {
        let req = ChannelPkt {
            resources: vec![self.target.server.clone()],
            port: self.target.server_port,
            protocol: 3,
        };
        self.send_packet(&req).await?;

        let bytes = self.read_packet(PktTy::ChannelResp, "ChannelCreate").await?;
        let mut cur = ReadCursor::new(&bytes);
        let resp = ChannelResp::decode(&mut cur).map_err(|_| Error::new("ChannelCreate", GwErrorKind::Decode))?;
        if resp.error_code() != 0 {
            return Err(Error::new("ChannelCreate", GwErrorKind::ChannelCode(resp.error_code())));
        }
        if !cur.eof() {
            return Err(Error::new("ChannelCreate", GwErrorKind::Decode));
        }
        Ok(())
    }
}

/// Splits one complete packet into its header and body.
fn split_packet(mut msg: Bytes) -> Result<(PktHdr, Bytes), Error> {
    let mut cur = ReadCursor::new(&msg);
    let hdr = PktHdr::decode(&mut cur).map_err(|_| Error::new("PktHdr", GwErrorKind::Decode))?;
    let pos = cur.pos();
    Ok((hdr, msg.split_off(pos)))
}

fn decode_consent_message(bytes: &[u8]) -> Result<String, Error> {
    if !bytes.len().is_multiple_of(2) {
        return Err(Error::new("TunnelConsent", GwErrorKind::Decode));
    }

    let code_units = bytes
        .chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
        .collect::<Vec<_>>();
    let message = String::from_utf16(&code_units).map_err(|_| Error::new("TunnelConsent", GwErrorKind::Decode))?;
    Ok(message.strip_suffix('\0').unwrap_or(&message).to_owned())
}

impl GwClient {
    /// The reason why the work task ended.
    fn poll_ended(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.work_done {
            return Poll::Ready(Ok(()));
        }
        let result = ready!(self.work.poll_unpin(cx));
        self.work_done = true;
        Poll::Ready(match result {
            Ok(result) => result.map_err(io::Error::other),
            Err(e) => Err(io::Error::other(e)),
        })
    }
}

impl AsyncRead for GwClient {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let start = buf.filled().len();
        while buf.remaining() > 0 {
            if self.rx_buf.is_empty() {
                match self.rx.poll_recv(cx) {
                    Poll::Ready(Some(data)) => self.rx_buf = data,
                    _ if buf.filled().len() > start => break,
                    // The work task drops the sender when it ends. An empty read means end of stream.
                    Poll::Ready(None) => return self.poll_ended(cx),
                    Poll::Pending => return Poll::Pending,
                }
            }
            let len = self.rx_buf.len().min(buf.remaining());
            buf.put_slice(&self.rx_buf.split_to(len));
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for GwClient {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let len = buf.len().min(MAX_DATA);
        let sent = match ready!(self.tx.poll_reserve(cx)) {
            Ok(()) => self.tx.send_item(Bytes::copy_from_slice(&buf[..len])).is_ok(),
            Err(_) => false,
        };
        if sent {
            return Poll::Ready(Ok(len));
        }
        ready!(self.poll_ended(cx))?;
        Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()))
    }

    /// Data is sent as soon as the work task receives it.
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // Closing the outbound sender ends the write queue. Closing the inbound receiver releases a work task that
        // waits for the reader, so that it can close the transport and finish.
        self.tx.close();
        self.rx.close();
        self.poll_ended(cx)
    }
}
