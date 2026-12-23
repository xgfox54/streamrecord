//! Talking faces from a live video shown in the app while recording (the in-app YouTube player).
//!
//! Every few seconds the screen area of the player is captured for two seconds at 25 frames a second with the bundled
//! FFmpeg (gdigrab). The sound of the same two seconds comes from the recording itself: the incremental saver feeds a
//! ring buffer here, and the sample count at the first captured frame places the clip on the recording's timeline.
//! The clip goes through the same YuNet, Light-ASD and SFace pipeline as video files. A talking face is shown at once
//! (with a remembered name when one matches) and kept, encrypted with Windows DPAPI, in the recording folder so the
//! participant analysis after the recording can link it to a voice group. Nothing leaves this computer.
use super::identify::{self, face, Suggestion};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Manager, Runtime, WebviewWindow};
use tokio::io::AsyncReadExt;

/// Seconds of recorded sound kept in memory for matching with a captured clip.
const RING_SECONDS: usize = 40;
const CLIP_SECONDS: f64 = 2.0;
/// The recording receives the sound of a frame a little after the frame is on screen (device buffers and mixing).
/// The clip's sound therefore starts this much after the sample count read at the first captured frame.
pub const AUDIO_LAG_SECONDS: f64 = 0.15;
const FILE_NAME: &str = ".live-faces.dpapi";
const ENTROPY: &[u8] = b"stream-record/live-faces/v1";
const MIN_TALKING_SIZE: f32 = 0.04;

struct Tap {
    folder: PathBuf,
    sample_rate: u32,
    /// Samples received since the recording started (the checkpoint timeline).
    total: u64,
    ring: VecDeque<f32>,
}

static TAP: Mutex<Option<Tap>> = Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);
type FaceModels = (face::FaceDetector, face::FaceEmbedder, face::TalkingScorer);
static MODELS: Mutex<Option<FaceModels>> = Mutex::new(None);

/// Called when a recording starts saving audio.
pub fn begin(folder: &Path, sample_rate: u32) {
    if let Ok(mut tap) = TAP.lock() {
        *tap = Some(Tap { folder: folder.to_path_buf(), sample_rate, total: 0, ring: VecDeque::with_capacity(sample_rate as usize * RING_SECONDS) });
    }
}

/// Mono samples in recording order, exactly as they are written to the checkpoints.
pub fn push(samples: &[f32]) {
    let Ok(mut guard) = TAP.lock() else { return };
    let Some(tap) = guard.as_mut() else { return };
    let limit = tap.sample_rate as usize * RING_SECONDS;
    tap.total += samples.len() as u64;
    if samples.len() >= limit {
        tap.ring.clear();
        tap.ring.extend(&samples[samples.len() - limit..]);
        return;
    }
    let overflow = (tap.ring.len() + samples.len()).saturating_sub(limit);
    tap.ring.drain(..overflow);
    tap.ring.extend(samples);
}

/// Called when the recording is finalised; the stored observations stay in the folder.
pub fn finish() {
    if let Ok(mut tap) = TAP.lock() {
        *tap = None;
    }
    // A check still running keeps its models; they are released by the next finished recording.
    if let Ok(mut models) = MODELS.try_lock() {
        *models = None;
    }
}

fn position() -> Option<(u64, u32, PathBuf)> {
    let guard = TAP.lock().ok()?;
    guard.as_ref().map(|tap| (tap.total, tap.sample_rate, tap.folder.clone()))
}

/// Samples [start, start + count) when they are still in memory.
fn read(start: u64, count: usize) -> Option<Vec<f32>> {
    let guard = TAP.lock().ok()?;
    let tap = guard.as_ref()?;
    let first = tap.total - tap.ring.len() as u64;
    if start < first || start + count as u64 > tap.total {
        return None;
    }
    let offset = (start - first) as usize;
    Some(tap.ring.range(offset..offset + count).copied().collect())
}

/// 16 kHz mono for Light-ASD (box average for 48 kHz, nearest sample otherwise).
fn to_16k(samples: &[f32], rate: u32) -> Vec<f32> {
    if rate == 48_000 {
        return samples.chunks_exact(3).map(|c| (c[0] + c[1] + c[2]) / 3.0).collect();
    }
    let count = (samples.len() as u64 * 16_000 / rate as u64) as usize;
    (0..count).map(|i| samples[((i as u64 * rate as u64) / 16_000) as usize]).collect()
}

#[derive(Serialize, Deserialize, Clone)]
struct Stored {
    seconds: f64,
    size: f32,
    talking: f32,
    vector: Vec<f32>,
    /// 64x64 BGR, base64.
    thumbnail: String,
}

#[cfg(windows)]
fn protect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    windows_dpapi::encrypt_data(bytes, windows_dpapi::Scope::User, Some(ENTROPY)).map_err(|_| "얼굴 정보를 암호화하지 못했습니다.".to_string())
}
#[cfg(windows)]
fn unprotect(bytes: &[u8]) -> Option<Vec<u8>> {
    windows_dpapi::decrypt_data(bytes, windows_dpapi::Scope::User, Some(ENTROPY)).ok()
}
#[cfg(not(windows))]
fn protect(_: &[u8]) -> Result<Vec<u8>, String> {
    Err("이 빌드는 Windows 보안 저장소가 필요합니다.".into())
}
#[cfg(not(windows))]
fn unprotect(_: &[u8]) -> Option<Vec<u8>> {
    None
}

fn append(folder: &Path, stored: &Stored) -> Result<(), String> {
    let line = STANDARD.encode(protect(&serde_json::to_vec(stored).map_err(|e| e.to_string())?)?);
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(folder.join(FILE_NAME)).map_err(|e| e.to_string())?;
    writeln!(file, "{line}").map_err(|e| e.to_string())
}

fn load_stored(folder: &Path) -> Vec<Stored> {
    let Ok(text) = std::fs::read_to_string(folder.join(FILE_NAME)) else { return Vec::new() };
    text.lines()
        .filter_map(|line| STANDARD.decode(line.trim()).ok())
        .filter_map(|bytes| unprotect(&bytes))
        .filter_map(|json| serde_json::from_slice::<Stored>(&json).ok())
        .filter(|s| s.seconds.is_finite() && s.seconds >= 0.0 && s.vector.len() == 128 && s.vector.iter().all(|v| v.is_finite()))
        .collect()
}

/// Talking faces seen live for the recording whose audio file is in this folder: (recording seconds, track).
pub fn observations(folder: &Path) -> Vec<(f64, face::FaceTrack)> {
    load_stored(folder)
        .into_iter()
        .filter_map(|s| {
            let thumbnail = STANDARD.decode(&s.thumbnail).ok().filter(|t| t.len() == 64 * 64 * 3)?;
            Some((s.seconds, face::FaceTrack { frames: 0, first: 0, size: s.size, center_x: 0.5, talking: Some(s.talking), talking_share: None, vector: s.vector, thumbnail }))
        })
        .collect()
}

#[derive(Deserialize, Clone, Copy)]
pub struct PlayerRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveFaceResult {
    /// talking: a talking face was found; none: no face was talking; hidden: the player was not visible on screen.
    status: &'static str,
    seconds: Option<f64>,
    thumbnail: Option<String>,
    talking: Option<f32>,
    suggestion: Option<Suggestion>,
    observed: usize,
}

/// Screen rectangle in physical pixels of a CSS rectangle of the main webview.
fn screen_rect(window: &WebviewWindow<impl Runtime>, rect: PlayerRect) -> Result<(i32, i32, i32, i32), String> {
    let values = [rect.x, rect.y, rect.width, rect.height];
    if values.iter().any(|v| !v.is_finite()) || rect.width < 160.0 || rect.height < 90.0 || rect.width > 8000.0 || rect.height > 8000.0 {
        return Err("영상 영역 크기가 올바르지 않습니다.".into());
    }
    let origin = window.inner_position().map_err(|e| e.to_string())?;
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let x = origin.x + (rect.x * scale).round() as i32;
    let y = origin.y + (rect.y * scale).round() as i32;
    // gdigrab needs even sizes for the scaler; the face pipeline letterboxes to 854x480 anyway.
    let width = ((rect.width * scale).round() as i32) & !1;
    let height = ((rect.height * scale).round() as i32) & !1;
    Ok((x, y, width, height))
}

/// The player must be this app's window at its centre and corners, so another window on top is never analysed.
#[cfg(windows)]
fn visible(window: &WebviewWindow<impl Runtime>, (x, y, w, h): (i32, i32, i32, i32)) -> bool {
    use windows::Win32::{
        Foundation::{HWND, POINT},
        UI::WindowsAndMessaging::{GetAncestor, IsIconic, WindowFromPoint, GA_ROOT},
    };
    let Ok(own) = window.hwnd() else { return false };
    let own = HWND(own.0 as _);
    if unsafe { IsIconic(own) }.as_bool() {
        return false;
    }
    let inset = 8;
    [(x + w / 2, y + h / 2), (x + inset, y + inset), (x + w - inset, y + inset), (x + inset, y + h - inset), (x + w - inset, y + h - inset)]
        .iter()
        .all(|&(px, py)| unsafe {
            let hit = WindowFromPoint(POINT { x: px, y: py });
            !hit.is_invalid() && GetAncestor(hit, GA_ROOT) == own
        })
}
#[cfg(not(windows))]
fn visible(_: &WebviewWindow<impl Runtime>, _: (i32, i32, i32, i32)) -> bool {
    false
}

/// Captures two seconds of the screen area. Returns the frames and the recording sample count at the first frame.
async fn capture(ffmpeg: &Path, (x, y, w, h): (i32, i32, i32, i32)) -> Result<(Vec<face::Frame>, u64), String> {
    let mut command = tokio::process::Command::new(ffmpeg);
    command
        .args(["-nostdin", "-v", "error", "-f", "gdigrab", "-framerate", "25", "-draw_mouse", "0"])
        .args(["-offset_x", &x.to_string(), "-offset_y", &y.to_string(), "-video_size", &format!("{w}x{h}"), "-i", "desktop"])
        .args(["-t", &format!("{CLIP_SECONDS:.1}"), "-vf", &identify::video_filter(), "-frames:v", "50", "-f", "rawvideo", "-pix_fmt", "bgr24", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let mut child = command.spawn().map_err(|e| format!("화면을 캡처하지 못했습니다: {e}"))?;
    let mut stdout = child.stdout.take().ok_or("화면 캡처 출력을 열지 못했습니다.")?;
    let size = identify::FRAME_W * identify::FRAME_H * 3;
    let mut first = vec![0u8; size];
    tokio::time::timeout(Duration::from_secs(10), stdout.read_exact(&mut first))
        .await
        .map_err(|_| "화면 캡처 시작 시간 초과".to_string())?
        .map_err(|e| format!("화면 캡처를 읽지 못했습니다: {e}"))?;
    let at = position().map(|p| p.0).ok_or("녹음이 끝나 얼굴 확인을 중단했습니다.")?;
    let mut rest = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stdout.take((size * 49) as u64).read_to_end(&mut rest))
        .await
        .map_err(|_| "화면 캡처 시간 초과".to_string())?
        .map_err(|e| e.to_string())?;
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    let mut frames = vec![face::Frame { width: identify::FRAME_W, height: identify::FRAME_H, bgr: first }];
    frames.extend(rest.chunks_exact(size).map(|c| face::Frame { width: identify::FRAME_W, height: identify::FRAME_H, bgr: c.to_vec() }));
    Ok((frames, at))
}

struct BusyGuard;
impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

/// Captures and checks one live clip of the player at `rect` (CSS pixels of the main window).
#[tauri::command]
pub async fn ko_live_face_check<R: Runtime>(app: AppHandle<R>, window: WebviewWindow<R>, rect: PlayerRect) -> Result<LiveFaceResult, String> {
    if !crate::audio::recording_commands::is_recording().await {
        return Err("녹음 중에만 라이브 얼굴을 확인합니다.".into());
    }
    let (_, sample_rate, folder) = position().ok_or("녹음 음성을 저장하는 중에만 라이브 얼굴을 확인합니다.")?;
    if BUSY.swap(true, Ordering::SeqCst) {
        return Err("이전 장면을 확인하고 있습니다.".into());
    }
    let _busy = BusyGuard;
    let observed = load_stored(&folder).len();
    let area = screen_rect(&window, rect)?;
    if !visible(&window, area) {
        return Ok(LiveFaceResult { status: "hidden", seconds: None, thumbnail: None, talking: None, suggestion: None, observed });
    }
    let ffmpeg = crate::audio::ffmpeg::find_ffmpeg_path().ok_or("동봉된 ffmpeg를 찾지 못했습니다.")?;
    let (frames, at) = capture(&ffmpeg, area).await?;
    if frames.len() < 25 {
        return Err("영상 장면을 충분히 캡처하지 못했습니다.".into());
    }
    let seconds = frames.len() as f64 / face::FPS as f64;
    let start = at + (AUDIO_LAG_SECONDS * sample_rate as f64) as u64;
    let count = (seconds * sample_rate as f64) as usize;
    let mut sound = None;
    for _ in 0..80 {
        if let Some(samples) = read(start, count) {
            sound = Some(samples);
            break;
        }
        if position().is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let sound = to_16k(&sound.ok_or("같은 시각의 녹음 음성을 찾지 못했습니다.")?, sample_rate);
    let directory = app.path().resource_dir().map_err(|e| e.to_string())?.join(identify::RESOURCE_DIR);
    let tracks = tokio::task::spawn_blocking(move || -> Result<Vec<face::FaceTrack>, String> {
        let mut models = MODELS.lock().map_err(|_| "모델 잠금 오류".to_string())?;
        if models.is_none() {
            crate::ensure_onnx_runtime_available().map_err(|e| format!("ONNX Runtime을 사용할 수 없습니다: {e}"))?;
            let load = |m: &identify::ModelFile| identify::verified_model(&directory, m);
            *models = Some((
                face::FaceDetector::new(&load(&identify::FACE_DETECTOR)?, 2).map_err(|e| e.to_string())?,
                face::FaceEmbedder::new(&load(&identify::FACE_RECOGNIZER)?, 2).map_err(|e| e.to_string())?,
                face::TalkingScorer::new(&load(&identify::TALKING)?, 2).map_err(|e| e.to_string())?,
            ));
        }
        let (detector, embedder, talking) = models.as_mut().expect("loaded");
        face::analyse_clip(&mut face::ClipModels { detector, embedder, talking }, &frames, &sound).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    let at_seconds = (start as f64 / sample_rate as f64 * 100.0).round() / 100.0;
    let Some(top) = tracks.into_iter().next().filter(|t| t.talking.unwrap_or(-1.0) > 0.0 && t.size >= MIN_TALKING_SIZE) else {
        return Ok(LiveFaceResult { status: "none", seconds: Some(at_seconds), thumbnail: None, talking: None, suggestion: None, observed });
    };
    let stored = Stored {
        seconds: at_seconds,
        size: top.size,
        talking: top.talking.unwrap_or(0.0),
        vector: top.vector.iter().map(|v| (v * 1e5).round() / 1e5).collect(),
        thumbnail: STANDARD.encode(&top.thumbnail),
    };
    append(&folder, &stored)?;
    let people = identify::remembered_people(&app);
    let suggestion = identify::best_match(&people, &top.vector, true, 0.45, 0.08).map(|(person, score)| Suggestion {
        name: person.name.clone(),
        role: person.role.clone(),
        by: "face",
        similarity: (score * 1000.0).round() / 1000.0,
    });
    Ok(LiveFaceResult {
        status: "talking",
        seconds: Some(at_seconds),
        thumbnail: Some(format!("data:image/bmp;base64,{}", STANDARD.encode(face::bmp(64, 64, &top.thumbnail)))),
        talking: top.talking.map(|t| (t * 100.0).round() / 100.0),
        suggestion,
        observed: observed + 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_the_recording_timeline() {
        begin(Path::new("."), 48_000);
        push(&vec![0.0; 48_000 * 30]);
        push(&(0..48_000 * 20).map(|i| i as f32).collect::<Vec<_>>());
        // 50 s received, the last 40 s kept: second 10 onwards.
        assert!(read(48_000 * 9, 10).is_none());
        let samples = read(48_000 * 30 + 5, 3).unwrap();
        assert_eq!(samples, vec![5.0, 6.0, 7.0]);
        assert!(read(48_000 * 50 - 2, 3).is_none());
        assert_eq!(to_16k(&[3.0, 6.0, 9.0, 1.0, 1.0, 1.0], 48_000), vec![6.0, 1.0]);
        finish();
        assert!(position().is_none());
    }
}

