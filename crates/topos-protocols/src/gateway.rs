// SPDX-License-Identifier: MIT OR Apache-2.0

//! RD Gateway를 거쳐 RDP 서버에 접속합니다. 게이트웨이까지는 세션의 경로(SSH, 프록시)로 접속합니다.

use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ironrdp_mstsgu::{GatewayStream, GwClient, GwConnectTarget, GwConsent, GwErrorKind, GwLogin, GwOpen};
use log::{info, warn};
use rustls_platform_verifier::Verifier;
use sha2::{Digest as _, Sha256};
use tokio::sync::watch;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme};
use topos_core::connection::{Known, Secrets};
use topos_core::profile::{Gateway, GatewayLogin};

use crate::Hooks;
use crate::route::{Route, Stream};
use crate::ssh::Failure;
use crate::ssh_auth::{Field, Pause, Prompts, Request};
use crate::task::{CLOSED, within_unless};
use crate::trust::{Kind, Recorded, Trust};

/// 게이트웨이에 로그인해 서버까지 이을 시간입니다. 휴대전화로 승인하는 게이트웨이는 승인할 때까지 답하지 않습니다.
const LIMIT: Duration = Duration::from_secs(120);

/// 거칠 게이트웨이와 로그인 값입니다.
#[derive(Clone)]
pub struct Gate {
    pub gateway: Gateway,
    pub secrets: Known,
    /// 사용자가 동의한 안내문입니다. 다시 접속할 때 같은 글을 또 묻지 않습니다.
    agreed: Arc<Mutex<String>>,
}

impl From<(Gateway, Known)> for Gate {
    fn from((gateway, secrets): (Gateway, Known)) -> Self {
        Self { gateway, secrets, agreed: Arc::default() }
    }
}

/// 접속하지 못한 이유입니다.
enum Failed {
    /// 사용자 이름이나 비밀번호를 거절했습니다.
    Password,
    Other(Failure),
}

impl From<String> for Failed {
    fn from(e: String) -> Self {
        Self::Other(e.into())
    }
}

impl Gate {
    /// 게이트웨이에 로그인하고 `host:port`까지 잇습니다. `account`는 RDP 서버에 로그인할 사용자 이름과 비밀번호이며,
    /// 게이트웨이도 같은 계정을 쓸 때만 보냅니다.
    pub(crate) async fn open(
        &self,
        host: &str,
        port: u16,
        account: (&str, &str),
        hooks: &Hooks,
        asking: &watch::Sender<bool>,
    ) -> Result<Stream, Failure> {
        // 게이트웨이의 제한 시간을 따로 셉니다.
        let _pause = Pause::new(asking);
        let route = hooks.route.label();
        let (asking, paused) = watch::channel(false);
        let mut wrong = None;
        loop {
            let (login, keep) = self.login(&route, account, wrong.take(), &hooks.prompts, &asking).await?;
            let attempt = self.attempt(host, port, login.clone(), hooks, &asking);
            match (within_unless(LIMIT, paused.clone(), attempt).await, &self.gateway.login) {
                (Ok(stream), _) => {
                    if let (GwLogin::Password { password, .. }, Some(entry)) = (login, self.gateway.entry(&route)) {
                        hooks.prompts.store(&entry, &password, keep);
                        self.secrets.set(Secrets::password(password));
                    }
                    return Ok(stream);
                }
                (Err(Failed::Password), GatewayLogin::Account { .. }) => {
                    self.secrets.set(Secrets::default());
                    wrong = Some(WRONG.to_owned());
                }
                (Err(Failed::Password), _) => return Err(Failure::refused(self.named(WRONG))),
                (Err(Failed::Other(e)), _) => return Err(e),
            }
        }
    }

    fn named(&self, text: &str) -> String {
        format!("RD Gateway {}: {text}", self.gateway.address())
    }

    /// 쓸 로그인 값과, 새로 입력했으면 보관할지를 반환합니다. `wrong`이 있으면 아는 값을 쓰지 않고 묻습니다.
    async fn login(
        &self,
        route: &str,
        (user, password): (&str, &str),
        wrong: Option<String>,
        prompts: &Prompts,
        asking: &watch::Sender<bool>,
    ) -> Result<(GwLogin, Option<bool>), Failure> {
        let known = Some(self.secrets.get().password).filter(|value| !value.is_empty());
        let user = match &self.gateway.login {
            GatewayLogin::Web => {
                let token = known.ok_or_else(|| Failure::refused(self.named("웹 로그인을 해야 합니다.")))?;
                return Ok((GwLogin::Token(token), None));
            }
            GatewayLogin::Same => {
                return Ok((GwLogin::Password { user: user.into(), password: password.into() }, None));
            }
            GatewayLogin::Account { user } => user.clone(),
        };
        let entry = self.gateway.entry(route);
        let saved = || prompts.saved(entry.as_ref()?);
        if let Some(password) = known.or_else(saved).filter(|_| wrong.is_none()) {
            return Ok((GwLogin::Password { user, password }, None));
        }
        let request = Request {
            account: format!("RD Gateway {user}@{}", self.gateway.address()),
            text: String::new(),
            error: wrong,
            fields: vec![Field { label: "비밀번호".into(), secret: true }],
            keep: entry.as_ref().and_then(|entry| prompts.keep(entry, None)),
        };
        let mut answer = prompts.ask(asking, request, || false).await.map_err(Failure::refused)?;
        let password = answer.values.pop().unwrap_or_default();
        Ok((GwLogin::Password { user, password }, Some(answer.keep)))
    }

    async fn attempt(
        &self,
        host: &str,
        port: u16,
        login: GwLogin,
        hooks: &Hooks,
        asking: &watch::Sender<bool>,
    ) -> Result<Stream, Failed> {
        let address = self.gateway.address();
        // 연결을 여는 함수의 오류는 게이트웨이 라이브러리를 지나면서 모양이 바뀌므로 따로 둡니다.
        let failure = Arc::new(Mutex::new(None));
        let open: GwOpen = {
            let door = Door {
                host: self.gateway.host.clone(),
                port: self.gateway.port,
                route: hooks.route.clone(),
                trust: hooks.trust.clone(),
                prompts: hooks.prompts.clone(),
                asking: asking.clone(),
            };
            let (door, failure) = (Arc::new(door), failure.clone());
            Arc::new(move || {
                let (door, failure) = (door.clone(), failure.clone());
                Box::pin(async move {
                    door.open().await.map_err(|e| {
                        let text = io::Error::other(e.text.clone());
                        *failure.lock().unwrap_or_else(PoisonError::into_inner) = Some(e);
                        text
                    })
                })
            })
        };
        let consent: GwConsent<'_> = {
            let account = format!("RD Gateway {address}");
            Box::new(move |text| Box::pin(self.agree(account, text, &hooks.prompts, asking)))
        };
        let target = GwConnectTarget {
            gw_host: self.gateway.host.clone(),
            gw_port: self.gateway.port,
            login,
            client_name: crate::rdp::CLIENT_NAME.into(),
            server: host.into(),
            server_port: port,
        };
        let error = match GwClient::connect(target, open, Some(consent)).await {
            Ok(client) => {
                info!("[RDP] RD Gateway {address}를 거쳐 접속합니다.");
                return Ok(Box::new(client));
            }
            Err(e) => e,
        };
        let failure = failure.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(Failure { text, refused }) = failure {
            return Err(Failed::Other(Failure { text: self.named(&text), refused }));
        }
        warn!("[RDP] RD Gateway {address}에 접속하지 못했습니다: {}", error.report());
        let token = self.gateway.login == GatewayLogin::Web;
        let (text, refused) = match error.kind() {
            GwErrorKind::LoginRefused | GwErrorKind::GatewayCode(0x8009_030C) if !token => return Err(Failed::Password),
            // 게이트웨이까지는 닿았으므로 서버의 주소나 권한이 문제입니다.
            GwErrorKind::ChannelCode(code) => channel_refused(*code, &format!("{host}:{port}"), token),
            GwErrorKind::GatewayCode(code) => refused(*code, token),
            GwErrorKind::HttpStatus(404 | 405) => ("이 주소에 RD Gateway가 없습니다. 주소와 포트를 확인하십시오.".into(), true),
            GwErrorKind::HttpStatus(status) => (format!("게이트웨이가 접속을 거부했습니다(HTTP {status})."), *status < 500),
            GwErrorKind::UnsupportedAuthentication => (mismatch(token).into(), true),
            GwErrorKind::ConsentDeclined => ("게이트웨이의 안내문에 동의하지 않아 연결하지 않았습니다.".into(), true),
            GwErrorKind::PacketEof => ("로그인하는 중에 게이트웨이가 연결을 끊었습니다.".into(), false),
            _ => (format!("접속하지 못했습니다: {}", error.report()), false),
        };
        // 쓸 수 없게 된 토큰을 버려 다음에는 다시 로그인하게 합니다.
        if token && matches!(error.kind(), GwErrorKind::GatewayCode(_)) {
            self.secrets.set(Secrets::default());
        }
        Err(Failed::Other(Failure { text: self.named(&text), refused }))
    }

    /// 안내문에 동의하는지 묻습니다.
    async fn agree(&self, account: String, text: String, prompts: &Prompts, asking: &watch::Sender<bool>) -> bool {
        let agreed = || self.agreed.lock().unwrap_or_else(PoisonError::into_inner);
        if *agreed() == text {
            return true;
        }
        let request = Request { account, text: text.clone(), error: None, fields: Vec::new(), keep: None };
        let yes = prompts.ask(asking, request, || false).await.is_ok();
        if yes {
            *agreed() = text;
        }
        yes
    }
}

const WRONG: &str = "사용자 이름이나 비밀번호가 맞지 않습니다.";

/// 로그인 방식이 게이트웨이와 맞지 않을 때의 안내입니다.
fn mismatch(token: bool) -> &'static str {
    if token {
        "이 게이트웨이는 웹 로그인을 받지 않습니다. 세션 편집에서 게이트웨이의 로그인 방식을 바꾸십시오."
    } else {
        "이 게이트웨이는 비밀번호로 하는 로그인을 받지 않습니다. 세션 편집에서 게이트웨이의 로그인 방식을 \
         \"웹 브라우저에서 로그인\"으로 바꾸십시오."
    }
}

/// 게이트웨이가 로그인이나 사용을 거부한 이유와, 그대로 다시 시도해도 소용없는지입니다.
fn refused(code: u32, token: bool) -> (String, bool) {
    // 앞 16비트는 오류를 낸 곳을 나타내며, 넣지 않는 게이트웨이도 있습니다.
    let text = match code & 0xffff {
        0x59F7 | 0x59F8 | 0x59FA if token => "웹 로그인이 만료됐거나 받아들여지지 않았습니다. 다시 연결해 로그인하십시오.",
        0x0005 | 0x59DB | 0x59FB | 0x59FC | 0x5A00 => "이 계정이나 컴퓨터에는 게이트웨이를 쓸 권한이 없습니다. 관리자에게 문의하십시오.",
        0x59ED => "이 컴퓨터가 게이트웨이의 보안 요구 사항에 맞지 않습니다. 관리자에게 문의하십시오.",
        0x59E8 | 0x59E9 | 0x59F9 => mismatch(token),
        0x59F6 => "게이트웨이가 정한 사용 시간이 끝나 연결을 끊었습니다. 다시 연결하십시오.",
        0x59E6 => return ("게이트웨이의 최대 접속 수를 넘었습니다. 잠시 뒤에 다시 시도하십시오.".into(), false),
        _ => return (format!("게이트웨이에서 오류가 났습니다({}).", code_name(code)), false),
    };
    (text.into(), true)
}

/// 게이트웨이가 `server`까지 잇지 않은 이유입니다.
fn channel_refused(code: u32, server: &str, token: bool) -> (String, bool) {
    match code & 0xffff {
        0x59DA if token => (
            format!(
                "게이트웨이가 {server}에 접속하는 것을 허락하지 않았습니다. 로그인할 때와 주소가 다르거나, 로그인한 뒤에 \
                 이 컴퓨터의 네트워크가 바뀌었을 수 있습니다."
            ),
            true,
        ),
        0x0005 | 0x59DA => {
            (format!("이 계정에는 게이트웨이를 거쳐 {server}에 접속할 권한이 없습니다. 관리자에게 문의하십시오."), true)
        }
        // rdpgw는 서버에 닿지 못했을 때 INTERNALERROR를 보냅니다.
        0x59D8 | 0x59DD => (
            format!(
                "게이트웨이가 {server}에 접속하지 못했습니다. 주소와 포트가 맞는지, 컴퓨터가 켜져 있고 원격 데스크톱을 \
                 허용하는지 확인하십시오."
            ),
            false,
        ),
        _ => refused(code, token),
    }
}

fn code_name(code: u32) -> String {
    match ironrdp_mstsgu::gateway_code_label(code) {
        Some(label) => format!("0x{code:08X} {label}"),
        None => format!("0x{code:08X}"),
    }
}

/// 접속한 뒤에 게이트웨이와의 연결이 끊긴 이유입니다.
pub(crate) fn closed(error: &ironrdp_mstsgu::Error) -> Failure {
    match error.kind() {
        // 서버나 게이트웨이가 연결을 끝냈습니다.
        GwErrorKind::GatewayCode(0x04CA | 0x04D4 | 0x59DF | 0x8007_04CA | 0x8007_04D4 | 0x8007_59DF) => {
            CLOSED.to_owned().into()
        }
        GwErrorKind::GatewayCode(code) => {
            let (text, refused) = refused(*code, false);
            Failure { text: format!("RD Gateway: {text}"), refused }
        }
        _ => CLOSED.to_owned().into(),
    }
}

// ── TLS ─────────────────────────────────────────────────────────────────

/// 게이트웨이까지 연결을 여는 데 필요한 것입니다. 연결은 접속할 때 한두 번, 게이트웨이가 다시 인증하라고 할 때마다
/// 더 엽니다.
struct Door {
    host: String,
    port: u16,
    route: Route,
    trust: Trust,
    prompts: Prompts,
    asking: watch::Sender<bool>,
}

impl Door {
    async fn open(&self) -> Result<GatewayStream, Failure> {
        let name = ServerName::try_from(self.host.clone())
            .map_err(|_| Failure::refused("게이트웨이의 주소를 읽을 수 없습니다.".into()))?;
        let trust = self.trust.via(&self.route.label());
        let mut trusted = trust.saved(Kind::Gateway, &self.host, self.port);
        loop {
            let tcp = self.route.open(&self.host, self.port, &self.trust, &self.prompts, &self.asking).await?;
            let check = Arc::new(Check::new(trusted.take())?);
            let error = match connector(check.clone())?.connect(name.clone(), tcp).await {
                Ok(tls) => return Ok(Box::new(tls)),
                Err(e) => e,
            };
            let unknown = check.unknown.lock().unwrap_or_else(PoisonError::into_inner).take();
            let Some(fingerprint) = unknown else {
                return Err(format!("보안 연결(TLS)을 맺지 못했습니다: {error}").into());
            };
            // 게이트웨이는 기다려 주지 않으므로 묻는 동안 연결을 끊고, 허락하면 다시 접속합니다.
            let _pause = Pause::new(&self.asking);
            let asked = trust.check(Kind::Gateway, &self.host, self.port, fingerprint.clone(), Recorded::None).await;
            asked.map_err(Failure::refused)?;
            trusted = Some(fingerprint);
        }
    }
}

fn connector(check: Arc<Check>) -> Result<TlsConnector, String> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(check)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

/// Windows가 믿는 인증서와 사용자가 전에 허락한 인증서만 받습니다.
#[derive(Debug)]
struct Check {
    windows: Verifier,
    trusted: Option<String>,
    /// 받지 않은 인증서의 지문입니다.
    unknown: Mutex<Option<String>>,
}

impl Check {
    fn new(trusted: Option<String>) -> Result<Self, String> {
        let windows = Verifier::new(Arc::new(aws_lc_rs::default_provider())).map_err(|e| e.to_string())?;
        Ok(Self { windows, trusted, unknown: Mutex::default() })
    }
}

/// 사용자에게 보여 주고 저장하는 지문입니다.
pub(crate) fn fingerprint(der: &[u8]) -> String {
    Sha256::digest(der).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

impl ServerCertVerifier for Check {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        self.windows.verify_server_cert(cert, intermediates, name, ocsp, now).or_else(|e| {
            let fingerprint = fingerprint(cert);
            if self.trusted.as_ref() == Some(&fingerprint) {
                return Ok(ServerCertVerified::assertion());
            }
            info!("[RDP] Windows가 게이트웨이의 인증서를 확인하지 못했습니다: {e}");
            *self.unknown.lock().unwrap_or_else(PoisonError::into_inner) = Some(fingerprint);
            Err(e)
        })
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        self.windows.verify_tls12_signature(message, cert, signed)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        self.windows.verify_tls13_signature(message, cert, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.windows.supported_verify_schemes()
    }
}
