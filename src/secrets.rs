//! Secrets that must not live in config files or environment variables.
//!
//! The Gemini API key is stored as a generic credential in Windows Credential
//! Manager, which encrypts it with the user's login secrets. There is
//! deliberately no environment-variable fallback: the Settings window is the
//! only way to set it.

/// Target name used in Windows Credential Manager.
const GEMINI_TARGET: &str = "argusub/GeminiApiKey";
const GEMINI_USER: &str = "Gemini API key";

#[cfg(target_os = "windows")]
mod windows_impl {
    use std::{ffi::c_void, ptr};

    use anyhow::{Context as _, Result};
    use windows::{
        Win32::Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
            CredReadW, CredWriteW,
        },
        core::{PCWSTR, PWSTR},
    };

    use super::{GEMINI_TARGET, GEMINI_USER};

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn load_named(target: &str) -> Result<Option<String>> {
        let target = wide(target);
        let mut credential: *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: `target` is null-terminated UTF-16 and outlives the call,
        // and `credential` is a valid stack out-pointer.
        match unsafe {
            CredReadW(
                PCWSTR(target.as_ptr()),
                CRED_TYPE_GENERIC,
                None,
                &mut credential,
            )
        } {
            Ok(()) => {}
            // Not found (or unreadable) means "no key configured".
            Err(_) => return Ok(None),
        }
        if credential.is_null() {
            return Ok(None);
        }
        // SAFETY: `credential` is non-null and initialized by `CredReadW`;
        // `CredentialBlob` is checked non-null and valid for
        // `CredentialBlobSize` bytes before `CredFree` releases it once.
        let secret = unsafe {
            let credential_ref = &*credential;
            let bytes = if credential_ref.CredentialBlobSize == 0
                || credential_ref.CredentialBlob.is_null()
            {
                Vec::new()
            } else {
                std::slice::from_raw_parts(
                    credential_ref.CredentialBlob,
                    credential_ref.CredentialBlobSize as usize,
                )
                .to_vec()
            };
            CredFree(credential as *const c_void);
            bytes
        };
        Ok(Some(String::from_utf8_lossy(&secret).trim().to_string()))
    }

    fn save_named(target_name: &str, user_name: &str, comment_text: &str, key: &str) -> Result<()> {
        let key = key.trim();
        if key.is_empty() {
            return delete_named(target_name);
        }

        let mut target = wide(target_name);
        let mut user = wide(user_name);
        let mut comment = wide(comment_text);
        let mut secret = key.as_bytes().to_vec();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_mut_ptr()),
            UserName: PWSTR(user.as_mut_ptr()),
            Comment: PWSTR(comment.as_mut_ptr()),
            CredentialBlobSize: secret.len() as u32,
            CredentialBlob: secret.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: All `PWSTR` and `CredentialBlob` pointers refer to valid
        // backing `Vec`s kept alive on the stack until after `CredWriteW`
        // returns.
        let result = unsafe { CredWriteW(&credential, 0) };
        // Keep the backing buffers alive until the call has copied them.
        let _ = (&mut target, &mut user, &mut comment, &mut secret);
        result.with_context(|| format!("writing credential {target_name}"))
    }

    fn delete_named(target_name: &str) -> Result<()> {
        let target = wide(target_name);
        // SAFETY: `target` is null-terminated UTF-16 and outlives the call.
        match unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) } {
            Ok(()) => Ok(()),
            // Deleting a key that was never stored is not an error.
            Err(_) => Ok(()),
        }
    }

    pub fn load_gemini_key() -> Result<Option<String>> {
        load_named(GEMINI_TARGET)
    }

    /// Whether a key exists, without copying its secret bytes into the UI.
    pub fn gemini_key_configured() -> bool {
        let target = wide(GEMINI_TARGET);
        let mut credential: *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: `target` is null-terminated UTF-16 and outlives the call,
        // and `credential` is a valid stack out-pointer.
        let found = unsafe {
            CredReadW(
                PCWSTR(target.as_ptr()),
                CRED_TYPE_GENERIC,
                None,
                &mut credential,
            )
        }
        .is_ok();
        if found && !credential.is_null() {
            // SAFETY: `credential` is non-null, allocated by `CredReadW`, and
            // freed once here.
            unsafe { CredFree(credential as *const c_void) };
        }
        found
    }

    pub fn save_gemini_key(key: &str) -> Result<()> {
        save_named(
            GEMINI_TARGET,
            GEMINI_USER,
            "Google Gemini API key for argusub OCR",
            key,
        )
    }

    pub fn delete_gemini_key() -> Result<()> {
        delete_named(GEMINI_TARGET)
    }

    #[cfg(test)]
    pub fn test_round_trip() -> Result<()> {
        const TARGET: &str = "argusub/test-credential";
        delete_named(TARGET)?;
        save_named(TARGET, "test", "argusub secret test", "secret-value")?;
        let loaded = load_named(TARGET)?;
        delete_named(TARGET)?;
        anyhow::ensure!(
            loaded.as_deref() == Some("secret-value"),
            "Credential Manager returned {loaded:?}"
        );
        Ok(())
    }
}

#[cfg(not(target_os = "windows"))]
mod windows_impl {
    use anyhow::{Result, bail};

    pub fn load_gemini_key() -> Result<Option<String>> {
        Ok(None)
    }

    pub fn gemini_key_configured() -> bool {
        false
    }

    pub fn save_gemini_key(_key: &str) -> Result<()> {
        bail!("secure API key storage is only implemented on Windows")
    }

    pub fn delete_gemini_key() -> Result<()> {
        bail!("secure API key storage is only implemented on Windows")
    }
}

#[cfg(all(test, target_os = "windows"))]
pub use windows_impl::test_round_trip;
pub use windows_impl::{
    delete_gemini_key, gemini_key_configured, load_gemini_key, save_gemini_key,
};

#[cfg(test)]
mod tests {
    #[test]
    fn the_target_name_is_scoped_to_argusub() {
        assert!(super::GEMINI_TARGET.starts_with("argusub/"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn credential_manager_round_trip() {
        super::test_round_trip().expect("Credential Manager round trip");
    }
}
