// SPDX-License-Identifier: MIT OR Apache-2.0

//! 원격 데스크톱 연결 파일(`.rdp`)에서 주소, 사용자 이름, RD Gateway와 웹 로그인 토큰을 읽습니다. 화면이나 장치 설정은
//! 쓰지 않습니다.

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use crate::moba_import::decode;
use crate::profile::{Gateway, GatewayLogin, Target, split_port, valid_host};

/// 토큰이 있으므로 `Debug`를 구현하지 않습니다.
#[derive(Clone)]
pub struct RdpFile {
    pub target: Target,
    /// 웹 로그인으로 받은 토큰입니다. 없으면 비어 있습니다.
    pub token: String,
}

/// 보통 몇 KiB입니다. 잘못 고른 큰 파일을 모두 읽지 않습니다.
const LIMIT: u64 = 1 << 20;

pub fn read(path: &Path) -> Result<RdpFile, String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > LIMIT {
        return Err("원격 데스크톱 연결 파일(.rdp)이 아닙니다.".into());
    }
    parse(&decode(&std::fs::read(path).map_err(|e| e.to_string())?))
}

pub fn parse(text: &str) -> Result<RdpFile, String> {
    // 한 줄은 `이름:형식:값`입니다. 이름의 대소문자는 구분하지 않습니다.
    let find = |wanted: &str| {
        let line = |line: &str| {
            let (name, rest) = line.split_once(':')?;
            let (_, value) = rest.split_once(':')?;
            name.trim().eq_ignore_ascii_case(wanted).then(|| value.trim().to_owned())
        };
        text.lines().rev().find_map(line).unwrap_or_default()
    };
    let address = |text: &str, default: u16| {
        let (host, port) = split_port(text)?;
        if !valid_host(host) {
            return Err("파일에 적힌 주소를 읽을 수 없습니다.".to_owned());
        }
        Ok((host.to_owned(), port.unwrap_or(default)))
    };

    let server = find("full address");
    if server.is_empty() {
        return Err("접속할 주소가 없는 파일입니다. 원격 데스크톱 연결 파일(.rdp)인지 확인하십시오.".into());
    }
    let (host, port) = address(&server, find("server port").parse().unwrap_or(3389))?;
    let (domain, mut user) = (find("domain"), find("username"));
    if !domain.is_empty() && !user.is_empty() && !user.contains(['\\', '@']) {
        user = format!("{domain}\\{user}");
    }

    let (name, mut token) = (find("gatewayhostname"), find("gatewayaccesstoken"));
    // 0과 4는 게이트웨이를 쓰지 않는다는 뜻입니다.
    let gateway = if name.is_empty() || matches!(find("gatewayusagemethod").as_str(), "0" | "4") {
        token.clear();
        None
    } else {
        let (host, port) = address(&name, Gateway::PORT)?;
        let login = if token.is_empty() { GatewayLogin::Same } else { GatewayLogin::Web };
        Some(Gateway { host, port, login })
    };
    Ok(RdpFile { target: Target::Rdp { host, port, user, width: 0, height: 0, gateway }, token })
}

/// 토큰을 쓸 수 있는 마지막 시각(Unix 초)입니다. JWT가 아니거나 적혀 있지 않으면 없습니다.
pub fn expiry(token: &str) -> Option<i64> {
    let claims = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&claims).ok()?;
    claims.get("exp")?.as_f64().map(|at| at as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// rdpgw 3.2.1이 만든 파일의 형식입니다.
    const RDPGW: &str = "gatewayhostname:s:gw.example.test:8443\r\nfull address:s:pc.example.test:3390\r\n\
        username:s:tester\r\ngatewaycredentialssource:i:5\r\ngatewayprofileusagemethod:i:1\r\n\
        gatewayusagemethod:i:1\r\ngatewayaccesstoken:s:e30.eyJleHAiOjE3NjcxODg4MDB9.x\r\n";

    fn gateway(file: &RdpFile) -> Option<(String, GatewayLogin)> {
        file.target.gateway().map(|g| (g.address(), g.login.clone()))
    }

    #[test]
    fn reads_the_server_the_gateway_and_the_token() {
        let file = parse(RDPGW).unwrap();
        assert_eq!(file.target.address(), "tester@pc.example.test:3390");
        assert_eq!(gateway(&file), Some(("gw.example.test:8443".into(), GatewayLogin::Web)));
        assert_eq!(expiry(&file.token), Some(1_767_188_800));
        assert_eq!((expiry(""), expiry("abc"), expiry("a.b.c"), expiry("e30.e30.x")), (None, None, None, None));
    }

    #[test]
    fn reads_files_of_the_windows_client() {
        let text = "Full Address:s:pc\r\nserver port:i:3391\r\nusername:s:kim\r\ndomain:s:CORP\r\n\
            gatewayhostname:s:gw\r\ngatewayusagemethod:i:2\r\nalternate shell:s:\r\n";
        let file = parse(text).unwrap();
        assert_eq!(file.target.address(), "CORP\\kim@pc:3391");
        assert_eq!(gateway(&file), Some(("gw".into(), GatewayLogin::Same)));
        // mstsc는 UTF-16으로 저장합니다.
        let utf16: Vec<u8> = [0xff, 0xfe].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(parse(&decode(&utf16)).unwrap().target, file.target);
        for unused in ["0", "4"] {
            let text = RDPGW.replace("usagemethod:i:1", &format!("usagemethod:i:{unused}"));
            let file = parse(&text).unwrap();
            assert!(file.target.gateway().is_none() && file.token.is_empty());
        }
    }

    #[test]
    fn rejects_other_files() {
        for text in ["", "abc", "full address:s:", "full address:s:a b", "full address:s:pc\ngatewayhostname:s:a/b"] {
            assert!(parse(text).is_err(), "{text:?}");
        }
    }
}
