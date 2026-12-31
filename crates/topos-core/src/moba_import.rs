// SPDX-License-Identifier: MIT OR Apache-2.0

//! MobaXterm에서 내보낸 세션(`*.mxtsessions`)과 `MobaXterm.ini`의 북마크를 읽습니다.
//! `[Bookmarks]`가 아닌 구역은 읽지 않으므로 저장된 비밀번호는 가져오지 않습니다.
//!
//! 북마크 필드의 의미는 MobaRust(Apache-2.0)의 가져오기 기능을 참고했습니다.

use crate::profile::{Profile, Target};
use crate::settings::SettingsData;

/// MobaXterm이 저장하는 RDP 해상도 번호입니다. 0과 1은 창에 맞춤입니다.
const RDP_SIZES: [(u16, u16); 27] = [
    (0, 0),
    (0, 0),
    (640, 480),
    (800, 600),
    (1024, 768),
    (1152, 864),
    (1280, 720),
    (1280, 968),
    (1280, 1024),
    (1400, 1050),
    (1600, 1200),
    (1920, 1080),
    (1276, 936),
    (1916, 988),
    (1920, 1200),
    (1280, 800),
    (1360, 768),
    (1366, 768),
    (1440, 900),
    (1536, 864),
    (1600, 900),
    (1680, 1050),
    (2048, 1152),
    (2560, 1080),
    (2560, 1440),
    (3440, 1440),
    (3840, 2160),
];

#[derive(Default)]
pub struct Import {
    pub profiles: Vec<Profile>,
    /// 가져오지 못한 세션과 이유입니다.
    pub skipped: Vec<String>,
    /// 가져왔지만 빠진 설정이 있는 세션입니다.
    pub notes: Vec<String>,
}

/// UTF-8, UTF-16(BOM), 한국어 Windows의 CP949를 구분해 읽습니다.
pub fn decode(bytes: &[u8]) -> String {
    let (encoding, skip) = encoding_rs::Encoding::for_bom(bytes).unwrap_or((encoding_rs::UTF_8, 0));
    let (text, broken) = encoding.decode_without_bom_handling(&bytes[skip..]);
    if broken && skip == 0 { encoding_rs::EUC_KR.decode(bytes).0 } else { text }.into_owned()
}

pub fn parse(text: &str) -> Result<Import, String> {
    let mut out = Import::default();
    let mut in_bookmarks = false;
    let mut found = false;
    let mut folder = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            let section = section.to_ascii_lowercase();
            in_bookmarks = section == "bookmarks" || section.starts_with("bookmarks_");
            found |= in_bookmarks;
            folder.clear();
            continue;
        }
        let Some((name, value)) = line.split_once('=').filter(|_| in_bookmarks) else { continue };
        let (name, value) = (name.trim(), value.trim());
        match name.to_ascii_lowercase().as_str() {
            "subrep" => folder = value.split('\\').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/"),
            "imgnum" => {}
            _ => match bookmark(value) {
                Ok((target, options, lost)) => {
                    if !lost.is_empty() {
                        out.notes.push(format!("{name}: {} 설정은 가져오지 않았습니다.", lost.join(", ")));
                    }
                    out.profiles.push(Profile {
                        id: 0,
                        name: unescape(name),
                        folder: unescape(&folder),
                        tags: Vec::new(),
                        favorite: false,
                        last_used: None,
                        target,
                        via: Default::default(),
                        options,
                    });
                }
                Err(reason) => out.skipped.push(format!("{name}: {reason}")),
            },
        }
    }
    if found { Ok(out) } else { Err("MobaXterm 세션 파일이 아닙니다. [Bookmarks] 구역이 없습니다.".into()) }
}

/// 값의 형식은 `#아이콘#종류%주소%포트%사용자%...#터미널 설정#...`입니다.
fn bookmark(value: &str) -> Result<(Target, SettingsData, Vec<&'static str>), String> {
    let fields: Vec<&str> = value.split('#').nth(2).ok_or("형식을 알 수 없습니다.")?.split('%').map(str::trim).collect();
    let field = |i: usize| fields.get(i).copied().unwrap_or_default();
    let set = |i: usize| !matches!(field(i), "" | "0" | "-1");
    let mut options = SettingsData::default();
    let mut lost = Vec::new();

    if field(0) == "8" {
        let port_name = field(1).split(" (").next().unwrap_or_default().to_owned();
        let baud = field(2).parse().map_err(|_| "통신 속도를 알 수 없습니다.")?;
        if port_name.is_empty() {
            return Err("포트 이름이 없습니다.".into());
        }
        if fields.iter().skip(3).any(|f| !f.is_empty()) {
            lost.push("데이터 비트·패리티·흐름 제어");
        }
        return Ok((Target::Serial { port_name, baud }, options, lost));
    }

    let default_port = match field(0) {
        "0" => 22,
        "1" => 23,
        "4" => 3389,
        "5" => 5900,
        "7" => return Err("SFTP 전용 세션은 아직 지원하지 않습니다.".into()),
        other => return Err(format!("지원하지 않는 종류입니다({other}).")),
    };
    let host = unescape(field(1));
    if host.is_empty() {
        return Err("주소가 없습니다.".into());
    }
    let port = match field(2) {
        "" => default_port,
        text => text.parse().ok().filter(|p| *p != 0).ok_or("포트 번호가 올바르지 않습니다.")?,
    };
    // `<default>`와 `[저장한 로그인]`은 이 파일에 실제 이름이 없습니다.
    let user = unescape(field(3));
    let user = if user.starts_with(['<', '[']) { String::new() } else { user };

    let target = match field(0) {
        "0" => {
            if !field(7).is_empty() {
                lost.push("시작 명령");
            }
            if !field(8).is_empty() {
                lost.push("SSH 게이트웨이");
            }
            // `_ProfileDir_`처럼 MobaXterm만 아는 이름으로 시작하는 경로는 쓸 수 없습니다.
            let key = unescape(field(14));
            if std::path::Path::new(&key).is_absolute() {
                options.ssh_key_file = key;
            } else if !key.is_empty() {
                lost.push("개인 키");
            }
            if set(19) {
                lost.push("프록시");
            }
            Target::Ssh { host, port, user }
        }
        "1" => Target::Telnet { host, port },
        "4" => {
            if !field(13).is_empty() || !field(20).is_empty() {
                lost.push("게이트웨이");
            }
            if field(28) == "2" {
                options.rdp_color_depth = "16".into();
            }
            let (width, height) =
                field(10).parse().ok().and_then(|i: usize| RDP_SIZES.get(i)).copied().unwrap_or_default();
            Target::Rdp { host, port, user, width, height, gateway: None }
        }
        _ => {
            if !field(5).is_empty() {
                lost.push("게이트웨이");
            }
            options.vnc_view_only = set(4);
            Target::Vnc { host, port }
        }
    };
    Ok((target, options, lost))
}

fn unescape(text: &str) -> String {
    [("__PTVIRG__", ";"), ("__DBLQUO__", "\""), ("__PIPE__", "|"), ("__PERCENT__", "%"), ("__DIEZE__", "#")]
        .iter()
        .fold(text.to_owned(), |text, (from, to)| text.replace(from, to))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
[Bookmarks]
SubRep=
ImgNum=42
bastion=#109#0%10.0.0.1%22%<default>%%-1%-1%%%%%0%0%0%%%-1%0%0%0%%1080%%0%0%1#MobaFont%10#0# #-1
[Bookmarks_1]
SubRep=운영\\웹
ImgNum=41
web 01=#109#0%web01.example.test%2222%deploy%%-1%-1%top__PTVIRG__ls%gw.example.test%22%me%0%0%0%C:\\k.ppk%%-1%0%0%0#x#0# #-1
윈도=#91#4%pc.example.test%3389%dom\\me%0%-1%-1%-1%-1%0%11%-1%%%%%0%0%%-1%%-1%-1%0%-1%0%-1%0%2#x#0# #-1
화면=#128#5%vnc.example.test%5901%-1%1%%%%%%%0%0%0#x#0# #-1
콘솔=#131#8%COM3 (USB Serial)%9600#x#0# #-1
tel=#98#1%sw.example.test%%#x#0# #-1
나쁨=#109#0%h%99999%a#x
웹페이지=#88#11%https://example.test#x
깨짐=abc
[Passwords]
ssh22:deploy@web01.example.test=SECRET
";

    #[test]
    fn reads_bookmarks_but_never_passwords() {
        let import = parse(SAMPLE).unwrap();
        let got: Vec<_> = import.profiles.iter().map(|p| (p.folder.as_str(), p.name.as_str(), p.target.clone())).collect();
        let h = |s: &str| format!("{s}.example.test");
        assert_eq!(
            got,
            [
                ("", "bastion", Target::Ssh { host: "10.0.0.1".into(), port: 22, user: "".into() }),
                ("운영/웹", "web 01", Target::Ssh { host: h("web01"), port: 2222, user: "deploy".into() }),
                (
                    "운영/웹",
                    "윈도",
                    Target::Rdp {
                        host: h("pc"),
                        port: 3389,
                        user: "dom\\me".into(),
                        width: 1920,
                        height: 1080,
                        gateway: None
                    }
                ),
                ("운영/웹", "화면", Target::Vnc { host: h("vnc"), port: 5901 }),
                ("운영/웹", "콘솔", Target::Serial { port_name: "COM3".into(), baud: 9600 }),
                ("운영/웹", "tel", Target::Telnet { host: h("sw"), port: 23 }),
            ]
        );
        assert_eq!(import.profiles[2].options.rdp_color_depth, "16");
        assert!(import.profiles[3].options.vnc_view_only);
        assert_eq!(import.skipped.len(), 3);
        assert_eq!(import.notes, ["web 01: 시작 명령, SSH 게이트웨이 설정은 가져오지 않았습니다."]);
        assert_eq!(import.profiles[1].options.ssh_key_file, r"C:\k.ppk");
        let all = format!("{:?}{:?}{:?}", import.profiles, import.skipped, import.notes);
        assert!(!all.contains("SECRET"));
    }

    #[test]
    fn rejects_other_files() {
        assert!(parse("[Passwords]\na=b").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn decodes_korean_windows_files() {
        let text = "[Bookmarks]\nSubRep=운영";
        let utf16: Vec<u8> = [0xff, 0xfe].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect();
        for bytes in [text.as_bytes().to_vec(), utf16, encoding_rs::EUC_KR.encode(text).0.into_owned()] {
            assert_eq!(decode(&bytes), text);
        }
    }
}
