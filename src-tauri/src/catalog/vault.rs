//! Only opaque references cross IPC. Secrets are entered in Windows' own dialog.
//! A changed backend, library or reference cannot resolve another binding's key.
use anyhow::{ensure, Result};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub(super) struct Login {
    pub user: String,
    pub password: Zeroizing<String>,
}

fn target(purpose: &str, library: &str, location: &str, reference: &str) -> Result<String> {
    ensure!(
        !reference.is_empty()
            && reference.len() <= 80
            && reference
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "无效的凭据引用"
    );
    let scoped = serde_json::to_vec(&(purpose, library, location))?;
    Ok(format!(
        "MuffinTidy/{purpose}/{reference}/{}",
        hex::encode(Sha256::digest(scoped))
    ))
}

#[cfg(windows)]
mod platform {
    use super::*;
    use anyhow::Context;
    use windows::{
        core::{HSTRING, PCWSTR, PWSTR},
        Win32::Security::Credentials::*,
    };
    pub(super) fn delete(target: &str) -> Result<()> {
        use windows::Win32::Foundation::ERROR_NOT_FOUND;
        // SAFETY: the target was constructed natively for this purpose and lives
        // through the synchronous call. A previous deletion may already have won.
        match unsafe { CredDeleteW(&HSTRING::from(target), CRED_TYPE_GENERIC, None) } {
            Ok(()) => Ok(()),
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
            Err(_) => anyhow::bail!("系统凭据删除未完成，请重试清理"),
        }
    }
    pub(super) fn ask(title: &str, message: &str) -> Result<Login> {
        let title = HSTRING::from(title);
        let message = HSTRING::from(message);
        let info = CREDUI_INFOW {
            cbSize: std::mem::size_of::<CREDUI_INFOW>() as u32,
            pszCaptionText: PCWSTR(title.as_ptr()),
            pszMessageText: PCWSTR(message.as_ptr()),
            ..Default::default()
        };
        let mut username = vec![0u16; 514];
        let mut password = Zeroizing::new(vec![0u16; 257]);
        // SAFETY: both NUL-terminated display strings and both output buffers live through the prompt.
        let outcome = unsafe {
            CredUIPromptForCredentialsW(
                Some(&info),
                &HSTRING::from("Muffin Tidy"),
                None,
                0,
                &mut username,
                &mut password,
                None,
                CREDUI_FLAGS_GENERIC_CREDENTIALS
                    | CREDUI_FLAGS_DO_NOT_PERSIST
                    | CREDUI_FLAGS_ALWAYS_SHOW_UI,
            )
        };
        ensure!(outcome.0 == 0, "已取消或无法打开系统凭据对话框");
        let read = |bytes: &[u16]| {
            String::from_utf16(&bytes[..bytes.iter().position(|n| *n == 0).unwrap_or(bytes.len())])
        };
        let login = Login {
            user: read(&username)?,
            password: Zeroizing::new(read(&password)?),
        };
        ensure!(!login.password.is_empty(), "凭据不可为空");
        Ok(login)
    }
    pub(super) fn put(target: &str, login: &Login) -> Result<()> {
        let mut name: Vec<_> = target.encode_utf16().chain([0]).collect();
        let mut user: Vec<_> = login.user.encode_utf16().chain([0]).collect();
        let mut bytes = Zeroizing::new(
            login
                .password
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        );
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(name.as_mut_ptr()),
            UserName: PWSTR(user.as_mut_ptr()),
            CredentialBlobSize: bytes.len().try_into()?,
            CredentialBlob: bytes.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: all pointers refer to owned buffers during this synchronous call.
        unsafe { CredWriteW(&credential, 0) }.context("无法保存到 Windows 凭据管理器")
    }
    pub(super) fn get(target: &str) -> Result<Login> {
        let mut ptr = std::ptr::null_mut();
        // SAFETY: the system allocates a single block, released by Guard after decoding.
        unsafe { CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, None, &mut ptr) }
            .context("系统凭据不存在，请重新绑定")?;
        struct Guard(*mut CREDENTIALW);
        impl Drop for Guard {
            fn drop(&mut self) {
                unsafe { CredFree(self.0.cast()) };
            }
        }
        let guard = Guard(ptr);
        // SAFETY: guard owns this system-provided CREDENTIALW for the duration of the reads.
        let item = unsafe { &*guard.0 };
        let len = item.CredentialBlobSize as usize;
        ensure!(
            len > 0
                && len <= 2560
                && len.is_multiple_of(2)
                && !item.CredentialBlob.is_null()
                && !item.UserName.is_null(),
            "凭据格式错误"
        );
        let bytes = unsafe { std::slice::from_raw_parts(item.CredentialBlob, len) };
        let units = Zeroizing::new(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect::<Vec<_>>(),
        );
        Ok(Login {
            user: unsafe { item.UserName.to_string() }?,
            password: Zeroizing::new(String::from_utf16(&units)?),
        })
    }
}
#[cfg(not(windows))]
mod platform {
    use super::*;
    pub(super) fn delete(_target: &str) -> Result<()> {
        anyhow::bail!("需要 Windows 凭据管理器")
    }
    pub(super) fn ask(_title: &str, _message: &str) -> Result<Login> {
        anyhow::bail!("需要 Windows 凭据管理器")
    }
    pub(super) fn put(_target: &str, _login: &Login) -> Result<()> {
        anyhow::bail!("需要 Windows 凭据管理器")
    }
    pub(super) fn get(_target: &str) -> Result<Login> {
        anyhow::bail!("需要 Windows 凭据管理器")
    }
}

pub(super) fn prompt(title: &str, message: &str) -> Result<Login> {
    platform::ask(title, message)
}
/// Roll back a new credential if another prompt, a probe or the catalog
/// transaction fails. References are generated here in native code only.
pub(super) struct Pending(Vec<String>);
impl Drop for Pending {
    fn drop(&mut self) {
        for name in &self.0 {
            let _ = platform::delete(name);
        }
    }
}
impl Pending {
    pub(super) fn new() -> Self {
        Self(Vec::new())
    }
    pub(super) fn commit(mut self) {
        self.0.clear();
    }
    pub(super) fn save(
        &mut self,
        purpose: &str,
        library: &str,
        location: &str,
        reference: &str,
        login: &Login,
    ) -> Result<()> {
        let name = target(purpose, library, location, reference)?;
        platform::put(&name, login)?;
        self.0.push(name);
        Ok(())
    }
}
pub(super) fn load(purpose: &str, library: &str, location: &str, reference: &str) -> Result<Login> {
    platform::get(&target(purpose, library, location, reference)?)
}

const REVIEW_PURPOSE: &str = "deepseek-vision";
const REVIEW_SITE: &str = crate::vision::deepseek::URL;

/// Never expose an entered account name to the webview, even as an alias.
pub(super) fn prompt_deepseek() -> Result<Login> {
    let mut login=prompt("Muffin Tidy · DeepSeek 静态复评",
        "用户名填 DeepSeek，密码填专用 API Key。本步骤不发送图片。确认复评后图片会发往 api.deepseek.com，可能留存并计费。")?;
    ensure!(
        login.user.eq_ignore_ascii_case("DeepSeek"),
        "用户名请填 DeepSeek"
    );
    login.user = "DeepSeek".into();
    crate::vision::deepseek::check_key(&login.password)?;
    Ok(login)
}

impl Pending {
    /// Always stage a fresh random reference. Only after committing its
    /// binding may the caller delete the superseded, already revoked entry.
    pub(super) fn store_deepseek(
        &mut self,
        library: &str,
        reference: &str,
        login: &Login,
    ) -> Result<()> {
        crate::vision::deepseek::check_key(&login.password)?;
        self.save(REVIEW_PURPOSE, library, REVIEW_SITE, reference, login)
    }
}

pub(super) fn load_deepseek(library: &str, reference: &str) -> Result<Login> {
    let login = load(REVIEW_PURPOSE, library, REVIEW_SITE, reference)?;
    crate::vision::deepseek::check_key(&login.password)?;
    Ok(login)
}

/// The reference is taken from the native pending-cleanup record, never IPC.
pub(super) fn delete_deepseek(library: &str, reference: &str) -> Result<()> {
    platform::delete(&target(REVIEW_PURPOSE, library, REVIEW_SITE, reference)?)
}

#[test]
fn review_rotation_isolated_from_publication() {
    let key = |purpose, lib, version| target(purpose, lib, REVIEW_SITE, version).unwrap();
    let first = key(REVIEW_PURPOSE, "lib", "v1");
    assert_ne!(first, key(REVIEW_PURPOSE, "lib", "v2"));
    assert_ne!(first, key(REVIEW_PURPOSE, "other", "v1"));
    assert_ne!(first, key("publish", "lib", "v1"));
    assert!(delete_deepseek("lib", "../not-a-reference").is_err());
}

#[test]
fn bound_to_purpose_location_library_and_rotation() {
    let first = target("publish", "one", "https://a/api", "one").unwrap();
    for (purpose, lib, url, rev) in [
        ("rest", "one", "https://a/api", "one"),
        ("publish", "two", "https://a/api", "one"),
        ("publish", "one", "https://a:123/api", "one"),
        ("publish", "one", "https://a/api", "two"),
    ] {
        assert_ne!(first, target(purpose, lib, url, rev).unwrap());
    }
    assert!(target("publish", "one", "url", "../other").is_err());
}
