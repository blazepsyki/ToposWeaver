// SPDX-License-Identifier: MIT OR Apache-2.0

use std::env;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct LocalShellOption {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
}

/// 이 컴퓨터에서 쓸 수 있는 셸입니다. WSL은 배포판마다 하나씩 있습니다.
pub fn detect_local_shells() -> Vec<LocalShellOption> {
    let powershell = ["-NoLogo", "-NoExit"].as_slice();
    let command_prompt = env::var_os("COMSPEC").map(PathBuf::from).filter(|p| p.exists());
    let installed = [
        ("PowerShell 7", on_path("pwsh.exe"), powershell),
        ("Windows PowerShell", on_path("powershell.exe"), powershell),
        ("Command Prompt", command_prompt.or_else(|| on_path("cmd.exe")), &[]),
        ("Git Bash", git_bash(), &["--login", "-i"]),
    ];
    let shell = |name: &str, program: PathBuf, args: &[&str]| LocalShellOption {
        name: name.into(),
        program: program.to_string_lossy().into_owned(),
        args: args.iter().map(|a| a.to_string()).collect(),
    };
    let mut shells: Vec<_> =
        installed.into_iter().filter_map(|(name, program, args)| Some(shell(name, program?, args))).collect();
    if let Some(wsl) = on_path("wsl.exe") {
        // `~`은 배포판의 홈 폴더에서 시작하게 합니다. 없으면 이 앱의 폴더에서 시작합니다.
        shells.extend(wsl_distributions().iter().map(|d| shell(&format!("WSL: {d}"), wsl.clone(), &["~", "-d", d])));
    }
    if shells.is_empty() {
        shells.push(shell("Windows PowerShell", "powershell.exe".into(), powershell));
    }
    shells
}

fn on_path(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?).map(|dir| dir.join(name)).find(|p| p.exists())
}

/// Git for Windows의 Bash입니다. PATH의 `bash.exe`는 WSL의 것일 수 있어 설치 정보를 먼저 봅니다.
fn git_bash() -> Option<PathBuf> {
    let bash = |root: &Path| Some(root.join(r"bin\bash.exe")).filter(|p| p.exists());
    #[cfg(windows)]
    for root in [windows_registry::LOCAL_MACHINE, windows_registry::CURRENT_USER] {
        let path = root.open(r"SOFTWARE\GitForWindows").and_then(|key| key.get_string("InstallPath"));
        if let Some(found) = path.ok().and_then(|path| bash(Path::new(&path))) {
            return Some(found);
        }
    }
    // 설치하지 않고 압축만 푼 Git은 `cmd`나 `bin` 폴더가 PATH에 있습니다.
    bash(on_path("git.exe")?.parent()?.parent()?)
}

/// 설치한 WSL 배포판의 이름입니다. `wsl --list`는 느리고 WSL을 깨울 수 있어 등록 정보를 읽습니다.
#[cfg(windows)]
fn wsl_distributions() -> Vec<String> {
    const INSTALLED: u32 = 1;
    let Ok(all) = windows_registry::CURRENT_USER.open(r"Software\Microsoft\Windows\CurrentVersion\Lxss") else {
        return Vec::new();
    };
    let names = all.keys().map(|keys| keys.collect::<Vec<_>>()).unwrap_or_default().into_iter().filter_map(|id| {
        let key = all.open(id).ok()?;
        let name = key.get_string("DistributionName").ok()?;
        // 설치 중이거나 지우는 중인 것과, 다른 프로그램이 안에서만 쓰는 것은 뺍니다.
        let usable = key.get_u32("State").ok()? == INSTALLED
            && !["docker-desktop", "rancher-desktop"].iter().any(|p| name.starts_with(p));
        usable.then_some(name)
    });
    let mut names: Vec<_> = names.collect();
    names.sort_by_key(|name| name.to_lowercase());
    names
}

#[cfg(not(windows))]
fn wsl_distributions() -> Vec<String> {
    Vec::new()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn shells_exist_and_differ() {
        let shells = detect_local_shells();
        assert!(shells.iter().any(|s| s.name == "Windows PowerShell"));
        for (i, shell) in shells.iter().enumerate() {
            assert!(Path::new(&shell.program).exists(), "{shell:?}");
            assert!(!shells[..i].contains(shell), "{shell:?}");
        }
    }
}
