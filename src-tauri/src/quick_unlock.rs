//! Quick unlock: Windows Hello opens the vault as the master password does.
//!
//! Windows Hello keeps an RSA key of ours in the TPM and signs with it only after the
//! person shows their face, finger or PIN. It signs a fixed challenge, and the
//! signature (PKCS#1 v1.5, so always the same) is the secret the core seals the
//! vault's identity with. The window asks for it because the system's prompt
//! belongs to a window; the core keeps the sealed identity (`quick-unlock.json`).

use std::sync::Arc;

use serde_json::{Value, json};
use tauri::State;

use crate::Core;

/// Can Windows Hello be used here (set up, with a PIN at least)?
#[tauri::command]
pub async fn quick_unlock_available() -> bool {
    tauri::async_runtime::spawn_blocking(hello::available).await.unwrap_or(false)
}

/// Unlocks the vault with Windows Hello.
#[tauri::command]
pub async fn quick_unlock<R: tauri::Runtime>(app: tauri::AppHandle<R>, window: tauri::WebviewWindow<R>, core: State<'_, Arc<Core>>) -> Result<Value, Value> {
    let client = core.link(&app).await?.client;
    let info = client.call("quick_unlock_info", json!({})).await?;
    let (Some(credential), Some(challenge)) = (info["credential"].as_str(), info["challenge"].as_str()) else {
        return Err(json!({ "kind": "quickUnlockFailed" }));
    };
    // Windows lets the prompt come to the front only while Detour itself is in front.
    let _ = window.set_focus();
    let secret = sign(credential.to_owned(), challenge.to_owned()).await?;
    client.call("vault_unlock_quick", json!({ "secret": secret })).await
}

/// Turns Windows Hello on for this vault, after the master password.
#[tauri::command]
pub async fn quick_unlock_enable<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    window: tauri::WebviewWindow<R>,
    core: State<'_, Arc<Core>>,
    master_password: String,
) -> Result<(), Value> {
    let client = core.link(&app).await?.client;
    // A wrong password is said before Windows Hello asks for anything.
    client.call("vault_check_master_password", json!({ "masterPassword": master_password })).await?;
    let before = client.call("quick_unlock_info", json!({})).await?;
    let _ = window.set_focus();
    let (credential, challenge, secret) = blocking(hello::create).await?;
    let enabled = client
        .call("quick_unlock_enable", json!({ "masterPassword": master_password, "credential": credential, "challenge": challenge, "secret": secret }))
        .await;
    // Of the old key and the new one, only the one the vault uses stays in Windows.
    let unused = if enabled.is_ok() { before["credential"].as_str().map(str::to_owned) } else { Some(credential) };
    if let Some(name) = unused {
        let _ = tauri::async_runtime::spawn_blocking(move || hello::delete(&name)).await;
    }
    enabled.map(|_| ())
}

/// Turns Windows Hello off: only the master password opens the vault again.
#[tauri::command]
pub async fn quick_unlock_disable<R: tauri::Runtime>(app: tauri::AppHandle<R>, core: State<'_, Arc<Core>>) -> Result<(), Value> {
    let client = core.link(&app).await?.client;
    let info = client.call("quick_unlock_info", json!({})).await?;
    client.call("quick_unlock_disable", json!({})).await?;
    if let Some(name) = info["credential"].as_str().map(str::to_owned) {
        let _ = tauri::async_runtime::spawn_blocking(move || hello::delete(&name)).await;
    }
    Ok(())
}

async fn sign(credential: String, challenge: String) -> Result<String, Value> {
    blocking(move || hello::sign(&credential, &challenge)).await
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, Failure> + Send + 'static) -> Result<T, Value> {
    match tauri::async_runtime::spawn_blocking(f).await {
        Ok(r) => r.map_err(Failure::into_value),
        Err(e) => Err(json!({ "kind": "internal", "message": e.to_string() })),
    }
}

/// Why Windows Hello gave nothing.
#[cfg_attr(not(windows), allow(dead_code))]
enum Failure {
    /// The person closed the prompt.
    Cancelled,
    /// Our key is gone (Windows Hello was reset) or no longer opens the vault.
    Gone,
    System(String),
}

impl Failure {
    fn into_value(self) -> Value {
        match self {
            Failure::Cancelled => json!({ "kind": "cancelled" }),
            Failure::Gone => json!({ "kind": "quickUnlockFailed" }),
            Failure::System(message) => json!({ "kind": "internal", "message": format!("Windows Hello: {message}") }),
        }
    }
}

#[cfg(windows)]
mod hello {
    use windows::Security::Credentials::{KeyCredential, KeyCredentialCreationOption, KeyCredentialManager, KeyCredentialStatus};
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Storage::Streams::IBuffer;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use windows::Win32::UI::WindowsAndMessaging::{
        ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, FindWindowW, GetForegroundWindow, IsWindowVisible, SetForegroundWindow,
    };
    use windows::core::{HSTRING, w};

    use super::Failure;

    impl From<windows::core::Error> for Failure {
        fn from(e: windows::core::Error) -> Self {
            Failure::System(e.message())
        }
    }

    pub fn available() -> bool {
        KeyCredentialManager::IsSupportedAsync().and_then(|op| op.join()).unwrap_or(false)
    }

    /// Makes a new key; returns its name, the challenge and the secret.
    pub fn create() -> Result<(String, String, String), Failure> {
        let name = format!("Detour {}", base64(&CryptographicBuffer::GenerateRandom(12)?)?.replace(['/', '+', '='], ""));
        let challenge = base64(&CryptographicBuffer::GenerateRandom(32)?)?;
        let prompt = PromptInFront::start();
        let found = KeyCredentialManager::RequestCreateAsync(&HSTRING::from(&name), KeyCredentialCreationOption::ReplaceExisting)?.join()?;
        drop(prompt);
        check(found.Status()?)?;
        let secret = sign_with(&found.Credential()?, &challenge)?;
        Ok((name, challenge, secret))
    }

    pub fn sign(name: &str, challenge: &str) -> Result<String, Failure> {
        let found = KeyCredentialManager::OpenAsync(&HSTRING::from(name))?.join()?;
        check(found.Status()?)?;
        sign_with(&found.Credential()?, challenge)
    }

    pub fn delete(name: &str) {
        let _ = KeyCredentialManager::DeleteAsync(&HSTRING::from(name)).and_then(|op| op.join());
    }

    fn sign_with(credential: &KeyCredential, challenge: &str) -> Result<String, Failure> {
        let data = CryptographicBuffer::DecodeFromBase64String(&HSTRING::from(challenge))?;
        let prompt = PromptInFront::start();
        let signed = credential.RequestSignAsync(&data)?.join()?;
        drop(prompt);
        check(signed.Status()?)?;
        base64(&signed.Result()?)
    }

    fn check(status: KeyCredentialStatus) -> Result<(), Failure> {
        match status {
            KeyCredentialStatus::Success => Ok(()),
            KeyCredentialStatus::UserCanceled | KeyCredentialStatus::UserPrefersPassword => Err(Failure::Cancelled),
            KeyCredentialStatus::NotFound => Err(Failure::Gone),
            KeyCredentialStatus::SecurityDeviceLocked => Err(Failure::System("the security device is locked".into())),
            s => Err(Failure::System(format!("status {}", s.0))),
        }
    }

    fn base64(buffer: &IBuffer) -> Result<String, Failure> {
        Ok(CryptographicBuffer::EncodeToBase64String(buffer)?.to_string())
    }

    /// The prompt may open behind other windows: while it is asked for, this keeps
    /// bringing it to the front until it is there. Dropping it stops the watch.
    struct PromptInFront(Arc<AtomicBool>);

    impl PromptInFront {
        fn start() -> Self {
            // The prompt belongs to another process (CredentialUIBroker): while Detour is in
            // front, this lets that process take the foreground itself.
            let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
            let done = Arc::new(AtomicBool::new(false));
            let watching = Arc::clone(&done);
            std::thread::spawn(move || {
                // Face recognition can take a while to start the camera: up to 10 s.
                for _ in 0..100 {
                    std::thread::sleep(Duration::from_millis(100));
                    if watching.load(Ordering::Relaxed) {
                        return;
                    }
                    let Ok(prompt) = (unsafe { FindWindowW(w!("Credential Dialog Xaml Host"), None) }) else { continue };
                    if !unsafe { IsWindowVisible(prompt) }.as_bool() {
                        continue;
                    }
                    if unsafe { GetForegroundWindow() } == prompt {
                        return;
                    }
                    unsafe {
                        let _ = BringWindowToTop(prompt);
                        let _ = SetForegroundWindow(prompt);
                    }
                }
            });
            Self(done)
        }
    }

    impl Drop for PromptInFront {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
}

/// Windows Hello only: elsewhere quick unlock is not offered.
#[cfg(not(windows))]
mod hello {
    use super::Failure;

    pub fn available() -> bool {
        false
    }

    pub fn create() -> Result<(String, String, String), Failure> {
        Err(Failure::System("not available on this system".into()))
    }

    pub fn sign(_name: &str, _challenge: &str) -> Result<String, Failure> {
        Err(Failure::System("not available on this system".into()))
    }

    pub fn delete(_name: &str) {}
}
