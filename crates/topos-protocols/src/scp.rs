// SPDX-License-Identifier: MIT OR Apache-2.0

//! SFTP가 없는 서버에서 [`crate::sftp::Sftp`]가 대신 쓰는 방법입니다. 파일의 내용은 서버의 `scp`로 옮기고, 목록과
//! 이름 바꾸기처럼 SCP에 없는 일은 `sh` 명령으로 합니다.
//!
//! 명령은 `sh`의 표준 입력으로 보냅니다. 로그인 셸이 csh나 fish여도 따옴표 규칙이 달라지지 않고, UTF-8이 아닌 경로도
//! 그대로 전달됩니다.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh::client::Msg;
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

use crate::sftp::{Entry, MISSING, Meta, Progress, RemotePath, join};
use crate::ssh::Client;

/// 이 표시가 나온 뒤부터 읽습니다. 로그인할 때 실행되는 설정 파일이 글을 출력하는 서버가 있습니다.
const READY: &[u8] = b"\x01topos\x02";
/// 출력의 언어, 시간대, 모양을 정하고 준비됐다고 알립니다.
const PRELUDE: &str = "LC_ALL=C; TZ=UTC0; QUOTING_STYLE=literal; export LC_ALL TZ QUOTING_STYLE; \
    unset CDPATH BLOCK_SIZE LS_BLOCK_SIZE; printf '\\001topos\\002'; ";
/// 수정 시각을 초까지 보여 주는 선택 항목이 있으면 `$t`에 넣습니다.
const FULL_TIME: &str = "t=--full-time; ls -d $t / >/dev/null 2>&1 || t=; ";

/// 서버의 다음 말을 기다리는 시간입니다.
const ANSWER: Duration = Duration::from_secs(60);
/// 폴더를 지우는 일처럼 끝날 때까지 아무 말이 없는 명령을 기다리는 시간입니다.
const COMMAND: Duration = Duration::from_secs(600);
/// 명령 하나가 출력할 수 있는 크기입니다.
const LIMIT: usize = 64 << 20;

/// 되돌리지 못한 원래 내용을 남긴 곳을 이 말 뒤에 적습니다.
const KEPT: &str = "topos-kept ";

const CUT: &str = "서버와 연결이 끊겼습니다.";

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// `sh`가 글자 그대로 읽게 합니다.
fn quote(path: &[u8]) -> Vec<u8> {
    let mut quoted = vec![b'\''];
    for byte in path {
        match byte {
            b'\'' => quoted.extend_from_slice(b"'\\''"),
            byte => quoted.push(*byte),
        }
    }
    quoted.push(b'\'');
    quoted
}

/// `{}` 자리에 따옴표를 붙인 경로를 차례로 넣습니다.
fn script(template: &str, paths: &[&RemotePath]) -> Vec<u8> {
    let mut paths = paths.iter();
    let mut parts = template.split("{}");
    let mut script = parts.next().unwrap_or_default().as_bytes().to_vec();
    for part in parts {
        script.extend(paths.next().map(|path| quote(path.as_bytes())).unwrap_or_default());
        script.extend_from_slice(part.as_bytes());
    }
    script
}

/// 서버의 명령이 남긴 오류를 설명합니다. 아는 것이 없으면 마지막 줄을 그대로 씁니다.
fn explain(message: &[u8]) -> String {
    let message = String::from_utf8_lossy(message);
    if let Some((_, kept)) = message.split_once(KEPT) {
        let kept = kept.lines().next().unwrap_or_default();
        return format!("저장하다가 멈춰 서버의 파일이 온전하지 않습니다. 원래 내용은 서버의 {kept}에 있습니다.");
    }
    let known = [
        ("scp: not found", "서버에 scp 명령이 없습니다."),
        ("scp: command not found", "서버에 scp 명령이 없습니다."),
        ("Permission denied", "권한이 없습니다."),
        ("Operation not permitted", "권한이 없습니다."),
        ("No such file", MISSING),
        ("File exists", "같은 이름이 이미 있습니다."),
        ("Is a directory", "같은 이름의 폴더가 있습니다."),
        ("not a regular file", "보통 파일이 아니어서 옮길 수 없습니다."),
        ("No space left", "서버에 남은 공간이 없습니다."),
        ("Read-only file system", "서버에서 읽기만 할 수 있는 곳입니다."),
    ];
    if let Some((_, text)) = known.iter().find(|(part, _)| message.contains(part)) {
        return (*text).into();
    }
    let last = message.lines().map(str::trim).rfind(|line| !line.is_empty()).unwrap_or_default();
    if last.is_empty() { "서버가 이유를 알리지 않고 작업을 끝냈습니다.".into() } else { last.into() }
}

/// 서버에서 실행 중인 명령입니다. 버리면 끝냅니다.
struct Pipe {
    client: Client,
    read: ChannelReadHalf,
    write: Option<ChannelWriteHalf<Msg>>,
    /// 받았지만 아직 쓰지 않은 내용은 `at`부터입니다.
    data: Vec<u8>,
    at: usize,
    errors: Vec<u8>,
    status: Option<u32>,
    patience: Duration,
}

impl Drop for Pipe {
    fn drop(&mut self) {
        // 닫지 않으면 취소한 전송의 `scp`가 서버에 남습니다.
        if let (Some(write), Ok(rt)) = (self.write.take(), tokio::runtime::Handle::try_current()) {
            rt.spawn(async move { write.close().await });
        }
    }
}

impl Pipe {
    fn writer(&self) -> Result<&ChannelWriteHalf<Msg>, String> {
        self.write.as_ref().ok_or_else(|| CUT.into())
    }

    async fn send(&self, data: Vec<u8>) -> Result<(), String> {
        self.writer()?.data_bytes(data).await.map_err(text)
    }

    /// 명령의 출력을 더 받습니다. 끝났으면 거짓입니다.
    async fn more(&mut self) -> Result<bool, String> {
        loop {
            let msg = tokio::time::timeout(self.patience, self.read.wait()).await;
            match msg.map_err(|_| "서버가 응답하지 않습니다.")? {
                None => return Ok(false),
                Some(ChannelMsg::Data { data }) => {
                    if self.at == self.data.len() {
                        self.data.clear();
                        self.at = 0;
                    }
                    self.data.extend_from_slice(&data);
                    return Ok(true);
                }
                Some(ChannelMsg::ExtendedData { data, .. }) if self.errors.len() < 64 << 10 => {
                    self.errors.extend_from_slice(&data);
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => self.status = Some(exit_status),
                Some(ChannelMsg::Failure) => return Err("서버가 명령 실행을 허용하지 않습니다.".into()),
                Some(_) => {}
            }
        }
    }

    /// 명령이 뜻밖에 끝난 이유입니다.
    fn failure(&self) -> String {
        if self.errors.is_empty() && (self.client.is_closed() || self.status.is_none()) {
            return CUT.into();
        }
        explain(&self.errors)
    }

    /// 최대 `max`바이트를 꺼냅니다.
    async fn chunk(&mut self, max: u64) -> Result<Vec<u8>, String> {
        while self.at == self.data.len() {
            if !self.more().await? {
                return Err(self.failure());
            }
        }
        let end = self.data.len().min(self.at.saturating_add(usize::try_from(max).unwrap_or(usize::MAX)));
        let chunk = self.data[self.at..end].to_vec();
        self.at = end;
        Ok(chunk)
    }

    async fn byte(&mut self) -> Result<u8, String> {
        Ok(self.chunk(1).await?[0])
    }

    /// 줄 끝까지 읽습니다.
    async fn line(&mut self) -> Result<Vec<u8>, String> {
        let mut line = Vec::new();
        loop {
            match self.byte().await? {
                b'\n' => return Ok(line),
                _ if line.len() > 64 << 10 => return Err("서버의 응답을 해석하지 못했습니다.".into()),
                byte => line.push(byte),
            }
        }
    }

    /// `scp`가 받아들였는지 확인합니다.
    async fn accepted(&mut self) -> Result<(), String> {
        match self.byte().await? {
            0 => Ok(()),
            1 | 2 => Err(explain(&self.line().await?)),
            _ => {
                let line = self.line().await.unwrap_or_default();
                Err(explain(&line))
            }
        }
    }

    /// 보내는 동안 서버가 먼저 그만둔 이유입니다. 그만두지 않으면 끝나지 않습니다.
    async fn interrupted(&mut self) -> String {
        loop {
            if self.at < self.data.len() {
                return self.accepted().await.err().unwrap_or_else(|| self.failure());
            }
            match self.more().await {
                Ok(true) => {}
                Ok(false) => return self.failure(),
                // 보내는 동안에는 서버가 말하지 않는 것이 보통입니다.
                Err(_) if !self.client.is_closed() => {}
                Err(e) => return e,
            }
        }
    }

    /// 파일 하나를 `scp -t`에 보냅니다.
    async fn give(&mut self, source: &mut (impl AsyncRead + Unpin), size: u64, progress: &Progress) -> Result<(), String> {
        self.accepted().await?;
        // 이름은 받는 쪽이 폴더일 때만 쓰입니다. 권한은 새로 만드는 파일에만 적용됩니다.
        self.send(format!("C0644 {size} file\n").into_bytes()).await?;
        self.accepted().await?;
        let mut writer = self.writer()?.make_writer();
        let mut source = source.take(size);
        let sent = tokio::select! {
            sent = progress.copy(&mut source, &mut writer) => sent,
            e = self.interrupted() => Err(e),
        };
        sent?;
        if source.limit() > 0 {
            return Err("보내는 동안 파일이 작아졌습니다.".into());
        }
        self.send(vec![0]).await?;
        self.accepted().await
    }

    /// 더 보낼 것이 없다고 알리고 끝까지 읽습니다.
    async fn finish(mut self) -> Result<Vec<u8>, String> {
        self.writer()?.eof().await.map_err(text)?;
        self.patience = COMMAND;
        while self.more().await? {
            if self.data.len() > LIMIT {
                return Err("명령의 출력이 너무 많습니다.".into());
            }
        }
        match self.status {
            Some(0) => Ok(self.data.split_off(self.at)),
            _ => Err(self.failure()),
        }
    }
}

#[derive(Clone)]
pub struct Scp {
    client: Client,
}

impl Scp {
    /// `sh`와 `scp`를 쓸 수 있는 서버인지 확인합니다.
    pub async fn open(client: &Client) -> Result<Self, String> {
        let this = Self { client: client.clone() };
        let usable = this.run(b"command -v scp >/dev/null && ls -lnd / >/dev/null".to_vec()).await;
        match usable {
            Ok(_) => Ok(this),
            Err(e) if client.is_closed() => Err(e),
            Err(e) => {
                log::info!("[SCP] 쓸 수 없습니다: {e}");
                Err("서버가 SFTP와 SCP를 모두 지원하지 않습니다.".into())
            }
        }
    }

    /// `script`를 실행하고, 출력을 읽을 수 있을 때 돌아옵니다.
    async fn start(&self, script: Vec<u8>) -> Result<Pipe, String> {
        let channel = self.client.channel().await?;
        channel.exec(true, "sh").await.map_err(text)?;
        let (read, write) = channel.split();
        let mut pipe = Pipe {
            client: self.client.clone(),
            read,
            write: Some(write),
            data: Vec::new(),
            at: 0,
            errors: Vec::new(),
            status: None,
            patience: ANSWER,
        };
        // 표시를 받기 전에 다른 내용을 보내면 `sh`가 명령으로 읽을 수 있습니다.
        pipe.send([PRELUDE.as_bytes(), &script, b"\n"].concat()).await?;
        loop {
            if let Some(at) = pipe.data.windows(READY.len()).position(|w| w == READY) {
                pipe.at = at + READY.len();
                pipe.errors.clear();
                return Ok(pipe);
            }
            // 표시를 받을 때까지는 아무것도 버리지 않습니다.
            if !pipe.more().await? {
                return Err(pipe.failure());
            }
            if pipe.data.len() > LIMIT {
                return Err("서버의 응답을 해석하지 못했습니다.".into());
            }
        }
    }

    /// 명령을 끝까지 실행하고 출력을 반환합니다. 실패했으면 서버가 알린 이유를 반환합니다.
    async fn run(&self, script: Vec<u8>) -> Result<Vec<u8>, String> {
        self.start(script).await?.finish().await
    }

    pub async fn canonicalize(&self, path: &RemotePath) -> Result<RemotePath, String> {
        let mut path = self.run(script("cd {} && pwd -P", &[path])).await?;
        if path.last() == Some(&b'\n') {
            path.pop();
        }
        Ok(path.into())
    }

    /// 링크는 가리키는 것의 값을 씁니다.
    pub async fn stat(&self, path: &RemotePath) -> Result<Meta, String> {
        let line = self.run(script(&format!("{FULL_TIME}ls -lnLd $t {{}}"), &[path])).await?;
        let line = parse_line(line.strip_suffix(b"\n").unwrap_or(&line), now());
        line.map(|line| line.meta).ok_or_else(|| "서버의 응답을 해석하지 못했습니다.".into())
    }

    /// 순서는 정하지 않습니다.
    pub async fn list(&self, dir: &RemotePath) -> Result<Vec<Entry>, String> {
        // 오래된 BusyBox의 `ls`는 한글 이름을 `?`로 바꿉니다. 이름은 셸에서 얻고 나머지 값만 `ls`에서 얻습니다.
        // 이름 앞의 글자는 폴더를 가리키는 링크(D), 다른 링크(L), 끊어진 링크(B), 링크가 아닌 것(F)입니다.
        let list = format!(
            "cd {{}} || exit 1; {FULL_TIME}\
             for f in .* *; do \
             if [ -h \"$f\" ]; then if [ -d \"$f\" ]; then k=D; elif [ -e \"$f\" ]; then k=L; else k=B; fi; \
             elif [ -e \"$f\" ]; then k=F; else continue; fi; \
             printf '%s%s\\000' $k \"$f\"; done; \
             printf '\\000'; ls -lan $t; printf '\\000'; \
             set --; for f in .* *; do if [ -h \"$f\" ] && [ -e \"$f\" ]; then set -- \"$@\" \"$f\"; fi; done; \
             [ $# -eq 0 ] || ls -lnLd $t -- \"$@\"; exit 0"
        );
        let output = self.run(script(&list, &[dir])).await?;
        Ok(parse_list(&output, dir, now()))
    }

    pub async fn create_dir(&self, path: &RemotePath) -> Result<(), String> {
        self.run(script("mkdir {}", &[path])).await.map(drop)
    }

    pub async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), String> {
        let rename = "if [ -e {} ] || [ -h {} ]; then echo 'File exists' >&2; exit 1; fi; mv {} {}";
        self.run(script(rename, &[to, to, from, to])).await.map(drop)
    }

    /// 폴더는 안에 든 것까지 지웁니다. 링크는 링크만 지웁니다.
    pub async fn remove(&self, path: &RemotePath) -> Result<(), String> {
        self.run(script("rm -rf {}", &[path])).await.map(drop)
    }

    /// [`crate::sftp::Sftp::set_mode`]와 같은 규칙으로 권한을 바꿉니다.
    pub async fn set_mode(&self, entry: &Entry, mode: u32, inside: bool) -> Result<(), String> {
        let inside = inside && entry.dir;
        let change = mode_change(mode, inside);
        let command = match (inside, mode & 0o500 == 0o500) {
            (false, _) => format!("chmod {change} {{}}"),
            (true, true) => format!("chmod -R {change} {{}}/."),
            // 폴더를 열 수 없게 되는 권한이면 안쪽을 먼저 바꿉니다.
            (true, false) => format!("find {{}}/. -depth ! -type l -exec chmod {change} '{{}}' \\;"),
        };
        // `find`가 쓰는 `{}`는 경로로 바꾸지 않습니다.
        let (head, tail) = command.split_once("{}").unwrap_or((&command, ""));
        let command = [head.as_bytes(), &quote(entry.path.as_bytes()), tail.as_bytes()].concat();
        self.run(command).await.map(drop)
    }

    /// 파일을 받아 `target`에 씁니다.
    pub async fn receive(
        &self,
        path: &RemotePath,
        target: &mut (impl AsyncWrite + Unpin),
        progress: &Progress,
    ) -> Result<(), String> {
        let mut pipe = self.start(script("exec scp -f {}", &[path])).await?;
        pipe.send(vec![0]).await?;
        let size = match pipe.line().await? {
            line if matches!(line.first(), Some(1 | 2)) => return Err(explain(&line[1..])),
            line => file_size(&line).ok_or_else(|| explain(&line))?,
        };
        pipe.send(vec![0]).await?;
        let mut left = size;
        while left > 0 {
            let chunk = pipe.chunk(left).await?;
            target.write_all(&chunk).await.map_err(text)?;
            progress.advance(chunk.len() as u64);
            left -= chunk.len() as u64;
        }
        pipe.accepted().await?;
        target.flush().await.map_err(text)?;
        let _ = pipe.send(vec![0]).await;
        Ok(())
    }

    /// `path`에 바로 씁니다. 있던 파일이면 권한과 소유자가 그대로입니다.
    pub async fn send(
        &self,
        source: &mut (impl AsyncRead + Unpin),
        size: u64,
        path: &RemotePath,
        progress: &Progress,
    ) -> Result<(), String> {
        let receive = "if [ -d {} ]; then echo 'Is a directory' >&2; exit 1; fi; exec scp -t {}";
        let mut pipe = self.start(script(receive, &[path, path])).await?;
        pipe.give(source, size, progress).await?;
        pipe.finish().await.map(drop)
    }

    /// 새 내용을 모두 받은 뒤에 `path`를 바꿉니다. 바꾸다가 실패하면 원래 내용으로 되돌리고,
    /// 되돌리지도 못하면 원래 내용을 서버의 임시 파일에 남깁니다.
    pub async fn replace(&self, path: &RemotePath, data: &[u8]) -> Result<(), String> {
        let replace = "p={}; if [ -d \"$p\" ]; then echo 'Is a directory' >&2; exit 1; fi; \
             n=$(mktemp) && o=$(mktemp) || exit 1; \
             scp -t \"$n\" || { rm -f \"$n\" \"$o\"; exit 1; }; \
             if [ -e \"$p\" ]; then cat \"$p\" > \"$o\" || { rm -f \"$n\" \"$o\"; exit 1; }; fi; \
             cat \"$n\" > \"$p\"; r=$?; \
             if [ $r -ne 0 ] && [ -s \"$o\" ] && [ -w \"$p\" ] && ! cat \"$o\" > \"$p\"; then \
             rm -f \"$n\"; echo \"topos-kept $o\" >&2; exit 1; fi; \
             rm -f \"$n\" \"$o\"; exit $r";
        let mut pipe = self.start(script(replace, &[path])).await?;
        pipe.give(&mut &data[..], data.len() as u64, &Progress::default()).await?;
        pipe.finish().await.map(drop)
    }
}

/// `C0644 123 이름`에서 크기를 읽습니다.
fn file_size(line: &[u8]) -> Option<u64> {
    let line = std::str::from_utf8(line.strip_prefix(b"C")?.split(|b| *b == b' ').nth(1)?).ok()?;
    line.parse().ok()
}

/// `chmod`에 줄 값입니다. 더하고 빼는 방식이라 setuid 같은 특수 권한은 그대로 남습니다. `inside`이면 실행할 수 없던
/// 파일에는 실행 권한을 주지 않습니다.
fn mode_change(mode: u32, inside: bool) -> String {
    let (mut add, mut remove) = (Vec::new(), Vec::new());
    for (who, shift) in [('u', 6), ('g', 3), ('o', 0)] {
        for (bit, letter) in [(4, 'r'), (2, 'w'), (1, 'x')] {
            if mode >> shift & bit == 0 {
                remove.push(format!("{who}-{letter}"));
            } else {
                add.push(format!("{who}+{}", if letter == 'x' && inside { 'X' } else { letter }));
            }
        }
    }
    // `X`는 이미 실행할 수 있는지를 보므로 더하는 것을 먼저 합니다.
    add.append(&mut remove);
    add.join(",")
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// `ls -ln`의 한 줄입니다.
#[derive(Debug, PartialEq)]
struct Line {
    meta: Meta,
    link: bool,
    /// 링크이면 뒤에 ` -> 가리키는 곳`이 붙습니다.
    name: Vec<u8>,
}

/// 해석할 수 없는 줄이면 `None`입니다. `now`는 연도를 적지 않은 날짜에 씁니다.
fn parse_line(line: &[u8], now: i64) -> Option<Line> {
    let mut rest = line;
    let mut next = || {
        let start = rest.iter().position(|b| *b != b' ')?;
        let end = rest[start..].iter().position(|b| *b == b' ').map_or(rest.len(), |n| start + n);
        let field = std::str::from_utf8(&rest[start..end]).ok()?;
        rest = &rest[end..];
        Some(field)
    };
    let mode = parse_mode(next()?)?;
    let (_links, _user, _group) = (next()?, next()?, next()?);
    let size = match next()? {
        // 장치 파일은 크기 대신 번호 두 개를 적습니다.
        major if major.ends_with(',') => next().map(|_| 0)?,
        size => size.parse().ok()?,
    };
    let first = next()?;
    let modified = if first.contains('-') {
        let time = next()?;
        next()?;
        full_time(first, time)
    } else {
        short_time(first, next()?, next()?, now)
    };
    let name = rest.strip_prefix(b" ").filter(|name| !name.is_empty())?.to_vec();
    let kind = mode & 0o170_000;
    let modified = modified.and_then(|t| u64::try_from(t).ok());
    Some(Line { meta: Meta { dir: kind == 0o040_000, size, modified, mode: Some(mode) }, link: kind == 0o120_000, name })
}

/// `-rwxr-xr-x`처럼 적은 종류와 권한을 숫자로 바꿉니다. 뒤에 붙는 `+`나 `.`은 무시합니다.
fn parse_mode(text: &str) -> Option<u32> {
    let text = text.as_bytes();
    let kind = match text.first()? {
        b'-' => 0o100_000,
        b'd' => 0o040_000,
        b'l' => 0o120_000,
        b'c' => 0o020_000,
        b'b' => 0o060_000,
        b'p' => 0o010_000,
        b's' => 0o140_000,
        _ => return None,
    };
    let mut mode = kind;
    for (i, c) in text.get(1..10)?.iter().enumerate() {
        let special = [0, 0, 0o4000, 0, 0, 0o2000, 0, 0, 0o1000][i];
        mode |= match c {
            b'-' => 0,
            b'r' | b'w' | b'x' => 0o400 >> i,
            b's' | b't' => 0o400 >> i | special,
            b'S' | b'T' => special,
            _ => return None,
        };
    }
    Some(mode)
}

/// 1970년 1월 1일부터 센 날짜입니다.
fn days(year: i64, month: i64, day: i64) -> i64 {
    // 한 해를 3월부터 세면 윤일이 맨 끝에 옵니다.
    let year = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    365 * year + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + day_of_year - 719_468
}

fn numbers<const N: usize>(text: &str, separator: char) -> Option<[i64; N]> {
    let numbers: Option<Vec<i64>> = text.split(separator).map(|n| n.parse().ok()).collect();
    numbers?.try_into().ok()
}

/// `2026-12-28`과 `08:32:11.123`입니다.
fn full_time(date: &str, time: &str) -> Option<i64> {
    let [year, month, day] = numbers(date, '-')?;
    let [hour, minute, second] = numbers(time.split('.').next()?, ':')?;
    Some(days(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// `Dec 28 08:32`나 `Dec 28 2025`입니다. 시각을 적으면 연도를 적지 않으므로, 지금보다 뒤가 아닌 해로 봅니다.
fn short_time(month: &str, day: &str, last: &str, now: i64) -> Option<i64> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let month = MONTHS.iter().position(|m| *m == month)? as i64 + 1;
    let day = day.parse().ok()?;
    let Some([hour, minute]) = numbers(last, ':') else {
        return Some(days(last.parse().ok()?, month, day) * 86_400);
    };
    let at = |year| days(year, month, day) * 86_400 + hour * 3_600 + minute * 60;
    let this_year = 1970 + now.div_euclid(31_556_952);
    // 서버의 시계가 조금 빠를 수 있습니다.
    (this_year - 1..=this_year + 1).rev().map(at).find(|time| *time <= now + 86_400)
}

/// `ls`의 줄이 이름 순서로 놓인 `names`와 짝이 맞는지 봅니다. 줄 바꿈이 든 이름이 있거나 그사이 목록이 바뀌면 맞지
/// 않습니다.
fn matches(names: &[&[u8]], lines: &[Line]) -> bool {
    // `ls`가 `?`로 바꾸지 않는 이름만 비교합니다.
    let plain = |name: &[u8]| name.iter().all(|b| matches!(b, b' '..=b'~'));
    let same = |(name, line): (&&[u8], &Line)| !plain(name) || line.name.starts_with(name);
    names.len() == lines.len() && names.iter().zip(lines).all(same)
}

fn parse_list(output: &[u8], dir: &RemotePath, now: i64) -> Vec<Entry> {
    let mut parts = output.split(|b| *b == 0);
    let mut names: Vec<(u8, &[u8])> =
        parts.by_ref().map_while(|part| part.split_first().map(|(kind, name)| (*kind, name))).collect();
    let hidden = |name: &[u8]| name == b"." || name == b"..";
    names.retain(|(_, name)| !hidden(name));
    names.sort_by_key(|(_, name)| *name);
    let mut lines = || -> Vec<Line> {
        let part = parts.next().unwrap_or_default().split(|b| *b == b'\n');
        part.filter_map(|line| parse_line(line, now)).filter(|line| !hidden(&line.name)).collect()
    };
    let (lines, mut targets) = (lines(), lines());

    let new = |name: &[u8], meta: &Meta, link| Entry {
        name: String::from_utf8_lossy(name).into_owned(),
        path: join(dir, name),
        dir: meta.dir,
        link,
        size: meta.size,
        modified: meta.modified,
        mode: meta.mode,
    };
    let all: Vec<&[u8]> = names.iter().map(|(_, name)| *name).collect();
    if !matches(&all, &lines) {
        // `ls`가 적은 이름이라도 씁니다.
        let entry = |line: Line| {
            let arrow = line.name.windows(4).position(|w| w == b" -> ").filter(|_| line.link);
            new(&line.name[..arrow.unwrap_or(line.name.len())], &line.meta, line.link)
        };
        return lines.into_iter().map(entry).collect();
    }
    let linked: Vec<&[u8]> = names.iter().filter(|(kind, _)| matches!(kind, b'D' | b'L')).map(|(_, name)| *name).collect();
    if !matches(&linked, &targets) {
        targets.clear();
    }
    let mut targets = targets.into_iter();
    let entry = |((kind, name), line): (&(u8, &[u8]), &Line)| {
        let target = if matches!(kind, b'D' | b'L') { targets.next() } else { None };
        let mut entry = new(name, &target.as_ref().unwrap_or(line).meta, *kind != b'F');
        entry.dir = *kind == b'D' || entry.dir;
        entry
    };
    names.iter().zip(&lines).map(entry).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-28 08:32:11 UTC입니다.
    const NOW: i64 = 1_798_446_731;

    fn path(text: &str) -> RemotePath {
        text.to_owned().into()
    }

    #[test]
    fn paths_are_quoted_for_sh() {
        assert_eq!(script("mv {} {}", &[&path("/a b"), &path("/it's")]), b"mv '/a b' '/it'\\''s'");
        let bytes = RemotePath::from(b"/\xb0\xa1$(x)".to_vec());
        assert_eq!(script("rm {}", &[&bytes]), b"rm '/\xb0\xa1$(x)'");
    }

    #[test]
    fn reads_lines_of_different_servers() {
        let meta = |mode, size, modified| Meta { dir: mode & 0o170_000 == 0o040_000, size, modified, mode: Some(mode) };
        for (line, meta, link, name) in [
            // GNU, BusyBox, 시각을 짧게 적는 서버입니다.
            ("-rw-r--r-- 1 1000 1000 123 2026-12-28 08:32:11.123456789 +0000  앞에 빈칸", meta(0o100_644, 123, Some(NOW as u64)), false, " 앞에 빈칸"),
            ("drwsr-xr-t    2 0        0             4096 2026-12-28 08:32:11 +0000 dir", meta(0o045_755, 4096, Some(NOW as u64)), false, "dir"),
            ("lrwxrwxrwx    1 0        0                7 Dec 28 08:32 bin -> usr/bin", meta(0o120_777, 7, Some(NOW as u64 - 11)), true, "bin -> usr/bin"),
            ("-rwxr-xr-x+   1 0        0                7 Dec 28  2025 x", meta(0o100_755, 7, Some(1_766_880_000)), false, "x"),
            ("crw-rw-rw-    1 0        0           1,   3 Dec 30 08:32 null", meta(0o020_666, 0, Some(1_767_083_520)), false, "null"),
        ] {
            assert_eq!(parse_line(line.as_bytes(), NOW), Some(Line { meta, link, name: name.into() }), "{line}");
        }
        for line in ["", "total 12", "ls: x: Permission denied", "l????????? ? ? ? ?            ? broken"] {
            assert_eq!(parse_line(line.as_bytes(), NOW), None, "{line}");
        }
    }

    #[test]
    fn dates_include_leap_years() {
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(2000, 3, 1) - days(2000, 2, 28), 2);
        assert_eq!(days(2100, 3, 1) - days(2100, 2, 28), 1);
        assert_eq!(full_time("2026-12-28", "08:32:11"), Some(NOW));
    }

    const LISTING: &str = "total 4\n\
        drwxr-xr-x 2 0 0 4096 2026-12-28 08:32:11 +0000 .\n\
        drwxr-xr-x 2 0 0 4096 2026-12-28 08:32:11 +0000 ..\n\
        lrwxrwxrwx 1 0 0 1 2026-12-28 08:32:11 +0000 a -> b -> c\n\
        lrwxrwxrwx 1 0 0 1 2026-12-28 08:32:11 +0000 broken -> x\n\
        lrwxrwxrwx 1 0 0 1 2026-12-28 08:32:11 +0000 folder -> /etc\n\
        -rw-r--r-- 1 0 0 5 2026-12-28 08:32:11 +0000 ??.txt\n";
    const TARGETS: &str = "-rwxr-xr-x 1 0 0 99 2026-12-28 08:32:11 +0000 a -> b\n\
        drwxr-xr-x 1 0 0 4096 2026-12-28 08:32:11 +0000 folder\n";

    #[test]
    fn names_come_from_the_shell_and_values_from_ls() {
        let output = format!("F.\0F..\0La -> b\0Bbroken\0Dfolder\0F한글.txt\0\0{LISTING}\0{TARGETS}");
        let entries = parse_list(output.as_bytes(), &path("/d"), NOW);
        let got: Vec<_> = entries.iter().map(|e| (e.name.as_str(), e.dir, e.link, e.size)).collect();
        assert_eq!(got, [("a -> b", false, true, 99), ("broken", false, true, 1), ("folder", true, true, 4096), ("한글.txt", false, false, 5)]);
        assert_eq!(entries[3].path.to_string_lossy(), "/d/한글.txt");
    }

    #[test]
    fn names_from_ls_are_used_when_the_lists_differ() {
        let output = format!("Lnew\0\0{LISTING}\0");
        let entries = parse_list(output.as_bytes(), &path("/"), NOW);
        assert_eq!(entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["a", "broken", "folder", "??.txt"]);
        assert!(parse_list(b"\0total 0\n\0", &path("/"), NOW).is_empty());
    }

    #[test]
    fn mode_changes_keep_special_bits() {
        assert_eq!(mode_change(0o750, false), "u+r,u+w,u+x,g+r,g+x,g-w,o-r,o-w,o-x");
        assert_eq!(mode_change(0o711, true), "u+r,u+w,u+X,g+X,o+X,g-r,g-w,o-r,o-w");
    }

    #[test]
    fn failures_are_explained() {
        assert_eq!(explain(b"scp: /x: No such file or directory\n"), MISSING);
        assert_eq!(explain(b"sh: scp: not found\n"), "서버에 scp 명령이 없습니다.");
        assert_eq!(explain(b"first\nsomething else \n\n"), "something else");
        assert!(!explain(b"").is_empty());
        assert!(explain(b"cat: write error: No space left on device\ntopos-kept /tmp/tmp.a1\n").contains("/tmp/tmp.a1에"));
        assert_eq!(file_size(b"C0644 123 a b"), Some(123));
        assert_eq!(file_size(b"D0755 0 a"), None);
    }
}
