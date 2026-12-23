//! Stream-Record update channel (GitHub releases).
//!
//! Each GitHub release uploads `latest.json` and its minisign signature `latest.json.sig`. The app reads both from the
//! repository's latest release and only accepts a manifest signed by the Stream-Record update key. The manifest names
//! the release's full Windows installer with its size and SHA-256; the app downloads it, checks both, and starts it
//! silently once the app has exited. A changed server response therefore cannot make the app run another program.
//! Releases before v0.9.1 read the former GitLab channel, which is closed.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, sync::atomic::Ordering, time::Duration};
use tauri::{AppHandle, Emitter, Runtime};
use tokio::io::AsyncWriteExt;

const REPOSITORY: &str = "https://github.com/xgfox54/streamrecord/releases/";
const CHANNEL: &str = "https://github.com/xgfox54/streamrecord/releases/latest/download/";
/// GitHub answers release downloads with redirects to its asset hosts; nothing else is followed.
const REDIRECT_HOSTS: &[&str] = &["github.com", "release-assets.githubusercontent.com", "objects.githubusercontent.com"];
/// Public half of the Stream-Record update signing key (the private key never leaves the release PC).
const PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEFDNkVBQkE5QzBDMEYzNjcKUldSbjg4REFxYXR1ckQ0ZEFpbjJ6Rmw4NXZOS29JWitRZUN1YjdnWVpUYkw2aWtuQlRhNDJkcm8K";
const MAX_MANIFEST: u64 = 64 * 1024;
const MAX_INSTALLER: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Manifest {
    version: String,
    notes: String,
    release_url: String,
    installer: Artifact,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    name: String,
    url: String,
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AvailableUpdate {
    current_version: String,
    version: String,
    notes: String,
    release_url: String,
}

fn version(value: &str) -> Option<[u64; 3]> {
    let mut parts = value.split('.');
    let parsed = [parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?];
    parts.next().is_none().then_some(parsed)
}

fn newer(candidate: &str, current: &str) -> bool {
    matches!((version(candidate), version(current)), (Some(a), Some(b)) if a > b)
}

fn verify(json: &[u8], signature: &str, public_key: &str) -> Result<Manifest, String> {
    let text = |value: &str| -> Result<String, String> {
        let bytes = STANDARD.decode(value.trim()).map_err(|_| "업데이트 서명 형식이 올바르지 않습니다.".to_string())?;
        String::from_utf8(bytes).map_err(|_| "업데이트 서명 형식이 올바르지 않습니다.".to_string())
    };
    let key = minisign_verify::PublicKey::decode(&text(public_key)?).map_err(|_| "업데이트 확인 키를 읽지 못했습니다.")?;
    let signature = minisign_verify::Signature::decode(&text(signature)?).map_err(|_| "업데이트 서명 형식이 올바르지 않습니다.")?;
    key.verify(json, &signature, true).map_err(|_| "업데이트 서명이 맞지 않아 설치하지 않습니다.")?;
    let manifest: Manifest = serde_json::from_slice(json).map_err(|_| "업데이트 정보 형식이 올바르지 않습니다.")?;
    let installer = &manifest.installer;
    let name = format!("Stream-Record-{}-windows-x64-setup.exe", manifest.version);
    let allowed = version(&manifest.version).is_some()
        && installer.name == name
        && installer.url == format!("{REPOSITORY}download/v{}/{name}", manifest.version)
        && (1..=MAX_INSTALLER).contains(&installer.bytes)
        && installer.sha256.len() == 64
        && installer.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && manifest.release_url == format!("{REPOSITORY}tag/v{}", manifest.version);
    if !allowed {
        return Err("업데이트 정보가 허용 범위를 벗어났습니다.".into());
    }
    Ok(manifest)
}

fn allowed_redirect(url: &reqwest::Url) -> bool {
    url.scheme() == "https" && url.host_str().is_some_and(|host| REDIRECT_HOSTS.contains(&host))
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                attempt.error("too many redirects")
            } else if allowed_redirect(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .user_agent(concat!("Stream-Record/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|_| "업데이트 연결을 준비하지 못했습니다.".to_string())
}

async fn fetch_small(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    let response = client.get(url).timeout(Duration::from_secs(60)).send().await.map_err(|_| "업데이트 서버에 연결하지 못했습니다.".to_string())?;
    if !response.status().is_success() {
        return Err(format!("업데이트 서버 응답 오류 (HTTP {}).", response.status().as_u16()));
    }
    if response.content_length().is_some_and(|length| length > MAX_MANIFEST) {
        return Err("업데이트 정보 크기가 허용 범위를 벗어났습니다.".into());
    }
    let bytes = response.bytes().await.map_err(|_| "업데이트 정보를 받는 중 연결이 끊겼습니다.".to_string())?;
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err("업데이트 정보 크기가 허용 범위를 벗어났습니다.".into());
    }
    Ok(bytes.to_vec())
}

async fn latest(client: &reqwest::Client) -> Result<Manifest, String> {
    let json_url = format!("{CHANNEL}latest.json");
    let signature_url = format!("{CHANNEL}latest.json.sig");
    let (json, signature) = tokio::try_join!(fetch_small(client, &json_url), fetch_small(client, &signature_url))?;
    verify(&json, &String::from_utf8_lossy(&signature), PUBLIC_KEY)
}

/// Size and SHA-256 of a file, or None when it cannot be read.
fn file_digest(path: &std::path::Path) -> Option<(u64, String)> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        total += read as u64;
        hasher.update(&buffer[..read]);
    }
    Some((total, format!("{:x}", hasher.finalize())))
}

/// Streams the installer to `file` while hashing it; progress goes to the window as `ko-update-progress`.
async fn download<R: Runtime>(app: &AppHandle<R>, client: &reqwest::Client, installer: &Artifact, file: &std::path::Path) -> Result<(), String> {
    let partial = file.with_extension("exe.partial");
    let mut response = client.get(&installer.url).send().await.map_err(|_| "업데이트 설치 파일 서버에 연결하지 못했습니다.".to_string())?;
    if !response.status().is_success() {
        return Err(format!("업데이트 설치 파일 응답 오류 (HTTP {}).", response.status().as_u16()));
    }
    if response.content_length().is_some_and(|length| length != installer.bytes) {
        return Err("업데이트 설치 파일 크기가 서명된 정보와 다릅니다.".into());
    }
    let mut output = tokio::fs::File::create(&partial).await.map_err(|e| format!("업데이트 설치 파일을 저장하지 못했습니다: {e}"))?;
    let mut hasher = Sha256::new();
    let mut received = 0u64;
    let mut reported = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|_| "업데이트를 받는 중 연결이 끊겼습니다. 다시 시도해 주세요.".to_string())? {
        received += chunk.len() as u64;
        if received > installer.bytes {
            return Err("업데이트 설치 파일이 서명된 크기보다 큽니다.".into());
        }
        hasher.update(&chunk);
        output.write_all(&chunk).await.map_err(|e| format!("업데이트 설치 파일을 저장하지 못했습니다: {e}"))?;
        if received - reported >= installer.bytes / 100 || received == installer.bytes {
            reported = received;
            let _ = app.emit("ko-update-progress", serde_json::json!({ "received": received, "total": installer.bytes }));
        }
    }
    output.flush().await.map_err(|e| e.to_string())?;
    output.sync_all().await.map_err(|e| e.to_string())?;
    drop(output);
    if received != installer.bytes || format!("{:x}", hasher.finalize()) != installer.sha256 {
        let _ = std::fs::remove_file(&partial);
        return Err("내려받은 업데이트 설치 파일이 서명된 정보와 다릅니다. 설치하지 않습니다.".into());
    }
    std::fs::rename(&partial, file).map_err(|e| format!("업데이트 설치 파일을 저장하지 못했습니다: {e}"))
}

/// Starts a hidden waiter that runs the installer silently after this process exits, then restarts the app (/R).
/// When the app is still running after three minutes, nothing is installed.
fn install_after_exit(file: &std::path::Path) -> Result<(), String> {
    let root = std::env::var_os("SystemRoot").ok_or("Windows 폴더를 찾지 못했습니다.")?;
    let powershell = PathBuf::from(root).join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe");
    const SCRIPT: &str = "$id=[int]$env:STREAM_RECORD_UPDATE_PID; Wait-Process -Id $id -Timeout 180 -ErrorAction SilentlyContinue; \
        if (Get-Process -Id $id -ErrorAction SilentlyContinue) { exit 2 }; Start-Sleep -Seconds 1; \
        $p = Start-Process -FilePath $env:STREAM_RECORD_UPDATE_INSTALLER -ArgumentList '/S','/R' -PassThru -Wait; exit $p.ExitCode";
    let mut command = std::process::Command::new(powershell);
    command
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-Command", SCRIPT])
        .env("STREAM_RECORD_UPDATE_PID", std::process::id().to_string())
        .env("STREAM_RECORD_UPDATE_INSTALLER", file)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    command.spawn().map(|_| ()).map_err(|e| format!("업데이트 설치를 예약하지 못했습니다: {e}"))
}

/// Returns the newer signed release, or none when this build is current.
#[tauri::command]
pub async fn ko_update_check<R: Runtime>(app: AppHandle<R>) -> Result<Option<AvailableUpdate>, String> {
    let current = app.package_info().version.to_string();
    let manifest = latest(&client()?).await?;
    Ok(newer(&manifest.version, &current).then(|| AvailableUpdate {
        current_version: current,
        version: manifest.version,
        notes: manifest.notes,
        release_url: manifest.release_url,
    }))
}

/// Downloads and verifies the installer of `version`, then schedules it for after this app exits. The caller saves
/// the session and calls `ko_exit_app` next.
#[tauri::command]
pub async fn ko_update_install<R: Runtime>(app: AppHandle<R>, version: String) -> Result<(), String> {
    super::ensure_exit_ready(
        crate::audio::recording_commands::is_recording().await,
        crate::audio::import::is_import_in_progress(),
        super::GENERATING.load(Ordering::SeqCst),
    )?;
    let current = app.package_info().version.to_string();
    let client = client()?;
    let manifest = latest(&client).await?;
    if manifest.version != version || !newer(&manifest.version, &current) {
        return Err("업데이트 정보가 바뀌었습니다. 다시 확인해 주세요.".into());
    }
    let installer = &manifest.installer;
    let local = std::env::var_os("LOCALAPPDATA").ok_or("LocalAppData 경로를 찾지 못했습니다.")?;
    let folder = PathBuf::from(local).join("StreamRecordInstaller").join("app-update").join(&manifest.version);
    std::fs::create_dir_all(&folder).map_err(|e| format!("업데이트 폴더를 만들지 못했습니다: {e}"))?;
    let file = folder.join(&installer.name);
    // A file kept from an earlier attempt is reused only when it still matches the signed size and hash.
    let reusable = {
        let path = file.clone();
        tokio::task::spawn_blocking(move || file_digest(&path)).await.ok().flatten()
    };
    if reusable.as_ref().map(|(bytes, sha)| (*bytes, sha.as_str())) != Some((installer.bytes, installer.sha256.as_str())) {
        let _ = std::fs::remove_file(&file);
        download(&app, &client, installer, &file).await?;
    }
    install_after_exit(&file).map_err(|e| {
        format!("{e}\nGitHub 배포 페이지({})에서 설치 파일을 받아 Stream-Record를 종료한 뒤 설치할 수 있습니다.", manifest.release_url)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A throwaway key made for these tests only.
    const TEST_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDRFN0E0RTg1RTY1MUU4RDAKUldUUTZGSG1oVTU2VGpTSGdrSUhaaG1aSTBrTHpVYlVJVFBzUEs5aGpEVmRVcWgxczFiS2R2NVkK";
    const TEST_SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUUTZGSG1oVTU2VGlyM1d3TXVDN3pXdXl6ZURyaUc2RjU3U2R3ZDBYVVlPRkVxL3FmeG05alRWZFQzeGkzTTZnaUZ4T1FwcFIyTHJOZUczakY4cm1IcVphZ09WK1R3akFzPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk3OTgxMDM2CWZpbGU6bGF0ZXN0Lmpzb24Kb2ZTMDhjWndXYlFYSi9PYlJsQWNCdzIxVXhSQU0ycGF2c0R2ZGNRY2lmYVJHVUdFU2VCRlJhSWE3NHBLQTIwblV6Skt5VzUwNnVFVEtiMEtMYWo0Q2c9PQo=";
    const TEST_MANIFEST: &str = r#"{"version":"0.9.99","notes":"테스트","releaseUrl":"https://github.com/xgfox54/streamrecord/releases/tag/v0.9.99","installer":{"name":"Stream-Record-0.9.99-windows-x64-setup.exe","url":"https://github.com/xgfox54/streamrecord/releases/download/v0.9.99/Stream-Record-0.9.99-windows-x64-setup.exe","bytes":393523721,"sha256":"945f63f02ebc8c9ee1bf448a83bed6cc886bafad08d1ff052ae52279682a488a"}}"#;

    #[test]
    fn signed_manifest_is_accepted() {
        let manifest = verify(TEST_MANIFEST.as_bytes(), TEST_SIGNATURE, TEST_KEY).unwrap();
        assert_eq!(manifest.version, "0.9.99");
        assert_eq!(manifest.installer.bytes, 393523721);
    }

    #[test]
    fn changed_manifest_or_other_key_is_refused() {
        let changed = TEST_MANIFEST.replace("393523721", "393523722");
        assert!(verify(changed.as_bytes(), TEST_SIGNATURE, TEST_KEY).is_err());
        assert!(verify(TEST_MANIFEST.as_bytes(), TEST_SIGNATURE, PUBLIC_KEY).is_err());
        assert!(verify(TEST_MANIFEST.as_bytes(), "not-a-signature", TEST_KEY).is_err());
    }

    #[test]
    fn only_github_release_hosts_are_followed() {
        for url in ["https://github.com/x", "https://release-assets.githubusercontent.com/x", "https://objects.githubusercontent.com/x"] {
            assert!(allowed_redirect(&reqwest::Url::parse(url).unwrap()));
        }
        for url in ["http://github.com/x", "https://github.com.evil.example/x", "https://gitlab.aigov.go.kr/x"] {
            assert!(!allowed_redirect(&reqwest::Url::parse(url).unwrap()));
        }
    }

    #[test]
    fn versions_compare_numerically_and_reject_other_forms() {
        assert!(newer("0.6.13", "0.6.12"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(!newer("0.6.12", "0.6.12"));
        assert!(!newer("0.6.11", "0.6.12"));
        assert!(!newer("0.6.13-rc.1", "0.6.12"));
        assert!(!newer("1.0", "0.6.12"));
    }

    #[test]
    fn production_key_decodes() {
        let text = String::from_utf8(STANDARD.decode(PUBLIC_KEY).unwrap()).unwrap();
        assert!(minisign_verify::PublicKey::decode(&text).is_ok());
    }

    /// Reads the published channel and checks its signature with the production key.
    #[tokio::test]
    #[ignore = "network: reads the GitHub release channel"]
    async fn published_channel_is_signed() {
        let manifest = latest(&client().unwrap()).await.unwrap();
        println!("CHANNEL version={} bytes={} sha256={}", manifest.version, manifest.installer.bytes, manifest.installer.sha256);
    }
}

