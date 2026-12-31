// SPDX-License-Identifier: MIT OR Apache-2.0

//! 비밀번호와 개인키 암호를 Windows 자격 증명 관리자에 보관합니다. 같은 Windows 사용자만 읽을 수 있습니다.

use std::sync::Arc;

use tokio::sync::mpsc::UnboundedSender;

/// 보관할 값의 이름입니다. 값은 들어 있지 않습니다.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Entry(String);

impl Entry {
    /// 접속할 때 쓰는 비밀번호입니다. `scheme`은 `ssh`, `rdp`처럼 연결 방식의 이름입니다.
    pub fn password(scheme: &str, user: &str, host: &str, port: u16) -> Self {
        let user = if user.is_empty() { String::new() } else { format!("{user}@") };
        Self(format!("{scheme}/{user}{}:{port}", host.to_lowercase()))
    }

    /// 다른 서버를 거쳐 접속하는 계정입니다. 거치는 곳이 다르면 주소가 같아도 다른 서버일 수 있습니다. `via`가
    /// 비어 있으면 그대로입니다.
    pub fn via(self, via: &str) -> Self {
        if via.is_empty() { self } else { Self(format!("{} ({via} 경유)", self.0)) }
    }

    /// 개인키 파일의 암호입니다.
    pub fn passphrase(key_file: &str) -> Self {
        Self(format!("key/{}", key_file.to_lowercase()))
    }

    /// 목록에 보여 줄 종류와 대상입니다.
    pub fn label(&self) -> (String, &str) {
        match self.0.split_once('/') {
            Some(("key", path)) => ("개인키 암호".into(), path),
            Some(("rdgw", account)) => ("RD Gateway 비밀번호".into(), account),
            Some((scheme, account)) => (format!("{} 비밀번호", scheme.to_uppercase()), account),
            None => ("비밀번호".into(), &self.0),
        }
    }
}

/// 자격 증명 관리자에서 이 앱이 쓰는 구역입니다. 다른 앱의 항목은 읽거나 바꾸지 않습니다.
#[derive(Clone)]
pub struct Vault {
    area: Arc<str>,
    /// 연결하면서 보관하지 못했을 때 사용자에게 알릴 글을 보냅니다.
    failed: Option<UnboundedSender<String>>,
}

impl Vault {
    pub fn new(area: &str, failed: Option<UnboundedSender<String>>) -> Self {
        Self { area: format!("{area}/").into(), failed }
    }

    fn name(&self, entry: &Entry) -> String {
        format!("{}{}", self.area, entry.0)
    }

    /// 보관한 값입니다. 읽지 못하면 없는 것으로 봅니다.
    pub fn get(&self, entry: &Entry) -> Option<String> {
        os::read(&self.name(entry)).unwrap_or_else(|e| {
            log::warn!("[VAULT] 보관한 값을 읽지 못했습니다: {e}");
            None
        })
    }

    pub fn set(&self, entry: &Entry, value: &str) -> Result<(), String> {
        os::write(&self.name(entry), entry.label().1, value)
    }

    /// 없는 항목이면 아무 일도 하지 않습니다.
    pub fn remove(&self, entry: &Entry) -> Result<(), String> {
        os::remove(&self.name(entry))
    }

    /// 보관한 항목의 이름을 정렬해 반환합니다.
    pub fn list(&self) -> Result<Vec<Entry>, String> {
        let names = os::list(&format!("{}*", self.area))?;
        let mut list: Vec<_> = names.iter().filter_map(|n| n.strip_prefix(&*self.area)).map(|n| Entry(n.into())).collect();
        list.sort();
        Ok(list)
    }

    /// 접속에 성공한 뒤 사용자가 고른 대로 보관하거나 지웁니다. 실패해도 접속은 유지하고 따로 알립니다.
    pub fn keep(&self, entry: &Entry, value: &str, keep: bool) {
        let result = if keep && !value.is_empty() { self.set(entry, value) } else { self.remove(entry) };
        if let Err(e) = result {
            log::warn!("[VAULT] 자격 증명 관리자를 바꾸지 못했습니다: {e}");
            if let Some(failed) = &self.failed {
                let _ = failed.send(e);
            }
        }
    }
}

#[cfg(windows)]
mod os {
    use std::io::Error;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
    use windows_sys::Win32::Security::Credentials::{
        CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW,
        CredEnumerateW, CredFree, CredReadW, CredWriteW,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// 호출이 실패했으면 이유를 반환합니다. 찾는 항목이 없는 것은 `false`입니다.
    fn check(ok: i32) -> Result<bool, String> {
        if ok != 0 {
            return Ok(true);
        }
        let e = Error::last_os_error();
        if e.raw_os_error() == Some(ERROR_NOT_FOUND as i32) { Ok(false) } else { Err(e.to_string()) }
    }

    pub fn read(name: &str) -> Result<Option<String>, String> {
        let mut found: *mut CREDENTIALW = null_mut();
        // SAFETY: 이름은 0으로 끝나고, 성공하면 `found`는 CredFree를 부를 때까지 유효합니다.
        unsafe {
            if !check(CredReadW(wide(name).as_ptr(), CRED_TYPE_GENERIC, 0, &mut found))? {
                return Ok(None);
            }
            let (blob, size) = ((*found).CredentialBlob, (*found).CredentialBlobSize as usize);
            let bytes = if blob.is_null() { Vec::new() } else { std::slice::from_raw_parts(blob, size).to_vec() };
            CredFree(found.cast());
            String::from_utf8(bytes).map(Some).map_err(|_| "내용을 읽을 수 없습니다.".into())
        }
    }

    pub fn write(name: &str, user: &str, value: &str) -> Result<(), String> {
        if value.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
            return Err("비밀번호가 너무 길어 보관할 수 없습니다.".into());
        }
        // UserName은 512자까지 받으며 자격 증명 관리자에 보여 주는 데만 씁니다.
        let user: String = user.chars().take(256).collect();
        let (mut name, mut user) = (wide(name), wide(&user));
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            CredentialBlobSize: value.len() as u32,
            CredentialBlob: value.as_ptr().cast_mut(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: user.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: 구조체가 가리키는 값은 호출이 끝날 때까지 살아 있고, 함수는 값을 바꾸지 않습니다.
        check(unsafe { CredWriteW(&credential, 0) }).map(|_| ())
    }

    pub fn remove(name: &str) -> Result<(), String> {
        // SAFETY: 이름은 0으로 끝납니다.
        check(unsafe { CredDeleteW(wide(name).as_ptr(), CRED_TYPE_GENERIC, 0) }).map(|_| ())
    }

    pub fn list(filter: &str) -> Result<Vec<String>, String> {
        let (mut count, mut found): (u32, *mut *mut CREDENTIALW) = (0, null_mut());
        // SAFETY: 성공하면 `found`에는 `count`개의 유효한 포인터가 있고 CredFree로 한 번에 돌려줍니다.
        unsafe {
            if !check(CredEnumerateW(wide(filter).as_ptr(), 0, &mut count, &mut found))? {
                return Ok(Vec::new());
            }
            let name = |credential: &*mut CREDENTIALW| {
                let start = (**credential).TargetName;
                let len = (0..).take_while(|i| *start.add(*i) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(start, len))
            };
            let names = std::slice::from_raw_parts(found, count as usize).iter().map(name).collect();
            CredFree(found.cast());
            Ok(names)
        }
    }
}

#[cfg(not(windows))]
mod os {
    const UNSUPPORTED: &str = "이 운영체제에서는 비밀번호를 보관할 수 없습니다.";

    pub fn read(_: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    pub fn write(_: &str, _: &str, _: &str) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }

    pub fn remove(_: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn list(_: &str) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// 시험용 구역만 쓰고, 시험이 실패해도 항목을 남기지 않습니다.
    struct Area(Vault);

    impl Drop for Area {
        fn drop(&mut self) {
            for entry in self.0.list().unwrap_or_default() {
                let _ = self.0.remove(&entry);
            }
        }
    }

    #[test]
    fn values_are_kept_replaced_and_removed() {
        let (failed, mut failures) = tokio::sync::mpsc::unbounded_channel();
        let area = Area(Vault::new(&format!("ToposWeaverTest{}", std::process::id()), Some(failed)));
        let vault = &area.0;
        let web = Entry::password("ssh", "나", "Web", 22);
        let key = Entry::passphrase(r"C:\Keys\id");
        assert_eq!((vault.get(&web), vault.list()), (None, Ok(vec![])));
        vault.set(&web, "첫 비밀번호").unwrap();
        vault.keep(&web, "새 비밀번호 🔑", true);
        vault.keep(&key, "열쇠", true);
        assert_eq!(vault.get(&Entry::password("ssh", "나", "WEB", 22)).as_deref(), Some("새 비밀번호 🔑"));
        assert_eq!(vault.get(&Entry::password("rdp", "나", "web", 22)), None);
        let list = vault.list().unwrap();
        let labels: Vec<_> = list.iter().map(Entry::label).collect();
        assert_eq!(labels, [("개인키 암호".into(), r"c:\keys\id"), ("SSH 비밀번호".into(), "나@web:22")]);

        vault.keep(&web, &"가".repeat(2000), true);
        assert!(failures.try_recv().unwrap().contains("너무 길어"));
        assert_eq!(vault.get(&web).as_deref(), Some("새 비밀번호 🔑"));
        vault.keep(&web, "", false);
        vault.keep(&web, "", false);
        assert_eq!((vault.get(&web), vault.list().unwrap().len()), (None, 1));
        assert!(failures.try_recv().is_err());
    }
}
