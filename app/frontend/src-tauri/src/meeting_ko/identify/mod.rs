//! Speaker identification after a recording, ported from JC-LIVE's post-meeting speaker review
//! (worker/speaker_offline.py, worker/face_review.py, src/face-review.mjs, docs/speaker-review.md).
//!
//! - Voice groups: Nemotron's speaker turns are described with WeSpeaker voice vectors and grouped again across the
//!   whole recording, so a meeting can have more than eight participants and a voice that returns later keeps its group.
//! - Talking faces: for a video source, two-second clips of each group's turns are checked for the face that is talking
//!   (YuNet, Light-ASD, SFace). A group is linked to a face only when at least two clips agree at 70% or more.
//! - Remembered people: names the user confirmed may be kept with the voice or face vector on this computer only, so a
//!   later meeting can suggest the same name. Nothing is uploaded and vectors are not identity proof.
pub mod face;
pub mod features;
pub mod grouping;
pub mod voice;

use super::diarization::SpeakerSegment;
pub use grouping::{assign_groups, build_turns, Span, Turn};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

pub const RESOURCE_DIR: &str = "bundled-identify";
pub const METHOD: &str = "stream-record-voice-groups-v1";
pub const VOICE_MODEL_ID: &str = "wespeaker/voxceleb-resnet34";
/// Average-linkage cosine distance below which two voice clusters are merged. Council broadcasts put different people
/// close together (one microphone system and broadcast coding): on two plenary recordings of 2026-12-18 with JC-LIVE's
/// named sentences as reference, B-cubed F1 was 0.955 and 0.981 at 0.18 against 0.878 and 0.902 for Nemotron numbers;
/// 0.30 and above merged several people into one group.
pub const VOICE_DISTANCE: f32 = 0.18;
/// Talking faces closer than this cosine distance are one person (SFace; same-person pairs are usually above 0.45).
pub const FACE_DISTANCE: f32 = 0.6;
const MIN_CLEAN_SECONDS: f64 = 1.0;
const MAX_EMBED_SECONDS: f64 = 20.0;
const FACE_CLIPS_PER_GROUP: usize = 8;
const FACE_CLIPS_MAX: usize = 160;
pub const FRAME_W: usize = 854;
pub const FRAME_H: usize = 480;

pub struct ModelFile {
    pub name: &'static str,
    pub sha256: &'static str,
}
pub const VOICE: ModelFile = ModelFile { name: "wespeaker_en_voxceleb_resnet34.onnx", sha256: "5ef208a9da1453335308a6b6f4e6dfbd7e183a38b604de0a57664f45d257fe94" };
pub const FACE_DETECTOR: ModelFile = ModelFile { name: "face_detection_yunet_2023mar_dynamic.onnx", sha256: "65443783acc01baa71e8d172e0f8270de261f609495d0249c9cd4fe4290d2367" };
pub const FACE_RECOGNIZER: ModelFile = ModelFile { name: "face_recognition_sface_2021dec.onnx", sha256: "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79" };
pub const TALKING: ModelFile = ModelFile { name: "light-asd.onnx", sha256: "dca12c043eb3489795798733b40f96734683737a9ce39356256466661fd354f5" };

fn threads() -> usize {
    std::thread::available_parallelism().map(|n| (n.get() / 2).clamp(1, 4)).unwrap_or(2)
}

/// Verifies a bundled model file against its pinned SHA-256 before it is loaded.
pub fn verified_model(directory: &Path, model: &ModelFile) -> Result<PathBuf, String> {
    let path = directory.join(model.name);
    let mut file = crate::review_paths::fs::open_file(&path).map_err(|_| format!("참여자 확인 모델이 없습니다: {}", model.name))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    if format!("{:x}", hash.finalize()) != model.sha256 {
        return Err(format!("참여자 확인 모델의 무결성 검사에 실패했습니다: {}", model.name));
    }
    Ok(path)
}

/// 16-bit mono 16 kHz PCM WAV read in ranges, so hours of audio are never held in memory.
pub struct PcmWav {
    file: std::fs::File,
    data_start: u64,
    samples: u64,
}

impl PcmWav {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut file = crate::review_paths::fs::open_file(path).map_err(|e| e.to_string())?;
        let mut header = [0u8; 12];
        file.read_exact(&mut header).map_err(|e| e.to_string())?;
        if &header[..4] != b"RIFF" || &header[8..12] != b"WAVE" {
            return Err("WAV 형식이 아닙니다.".into());
        }
        let mut format_ok = false;
        loop {
            let mut chunk = [0u8; 8];
            file.read_exact(&mut chunk).map_err(|_| "WAV 데이터 구간을 찾지 못했습니다.".to_string())?;
            let size = u32::from_le_bytes(chunk[4..8].try_into().expect("four bytes")) as u64;
            if &chunk[..4] == b"fmt " {
                let mut fmt = vec![0u8; size.min(64) as usize];
                file.read_exact(&mut fmt).map_err(|e| e.to_string())?;
                if fmt.len() < 16 {
                    return Err("WAV 형식 정보가 올바르지 않습니다.".into());
                }
                let read = |at: usize| u16::from_le_bytes([fmt[at], fmt[at + 1]]);
                let rate = u32::from_le_bytes(fmt[4..8].try_into().expect("four bytes"));
                format_ok = read(0) == 1 && read(2) == 1 && rate == 16_000 && read(14) == 16;
                file.seek(SeekFrom::Current(size as i64 - fmt.len() as i64 + (size & 1) as i64)).map_err(|e| e.to_string())?;
            } else if &chunk[..4] == b"data" {
                if !format_ok {
                    return Err("16 kHz 모노 16비트 WAV가 필요합니다.".into());
                }
                let data_start = file.stream_position().map_err(|e| e.to_string())?;
                let length = file.metadata().map_err(|e| e.to_string())?.len().saturating_sub(data_start);
                let bytes = if size == 0 || size > length { length } else { size };
                return Ok(Self { file, data_start, samples: bytes / 2 });
            } else {
                file.seek(SeekFrom::Current((size + (size & 1)) as i64)).map_err(|e| e.to_string())?;
            }
        }
    }

    pub fn seconds(&self) -> f64 {
        self.samples as f64 / 16_000.0
    }

    pub fn read(&mut self, start: f64, end: f64) -> Result<Vec<f32>, String> {
        let first = ((start.max(0.0) * 16_000.0) as u64).min(self.samples);
        let last = ((end.max(0.0) * 16_000.0) as u64).min(self.samples);
        if last <= first {
            return Ok(Vec::new());
        }
        self.file.seek(SeekFrom::Start(self.data_start + first * 2)).map_err(|e| e.to_string())?;
        let mut bytes = vec![0u8; ((last - first) * 2) as usize];
        self.file.read_exact(&mut bytes).map_err(|e| e.to_string())?;
        Ok(bytes.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect())
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GroupTurn {
    pub start: f64,
    pub end: f64,
    pub group: u16,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GroupFace {
    pub thumbnail: String,
    pub observations: usize,
    pub share: f32,
    pub talking: f32,
    pub vector: Vec<f32>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub name: String,
    pub role: Option<String>,
    pub by: &'static str,
    pub similarity: f32,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GroupSummary {
    pub id: u16,
    pub seconds: f64,
    pub turns: usize,
    pub described: usize,
    pub voice: Option<Vec<f32>>,
    pub face: Option<GroupFace>,
    pub suggestions: Vec<Suggestion>,
    /// Other groups whose talking face is the same person (their voices were not merged).
    pub same_face_as: Vec<u16>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FaceSummary {
    pub video: bool,
    pub clips: usize,
    /// Talking faces captured from the live player while recording (included in clips).
    pub live: usize,
    pub observed: usize,
    pub people: usize,
    pub elapsed_seconds: f64,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct VoiceGroups {
    pub method: &'static str,
    pub model_id: &'static str,
    pub distance: f32,
    pub turns: Vec<GroupTurn>,
    pub groups: Vec<GroupSummary>,
    pub faces: Option<FaceSummary>,
}

fn round_vector(vector: &[f32]) -> Vec<f32> {
    vector.iter().map(|v| (v * 100_000.0).round() / 100_000.0).collect()
}

/// Describes the turns of a converted recording with voice vectors; progress(done, total) reports the count.
pub fn describe_voices(
    wav: &mut PcmWav,
    turns: &mut [Turn],
    embedder: &mut voice::VoiceEmbedder,
    cancel: &CancellationToken,
    mut progress: impl FnMut(usize, usize),
) -> Result<(), String> {
    let total = turns.len();
    let length = wav.seconds();
    for (index, turn) in turns.iter_mut().enumerate() {
        if cancel.is_cancelled() {
            return Err("참여자 구분을 취소했습니다.".into());
        }
        if turn.clean_seconds >= MIN_CLEAN_SECONDS && turn.start < length {
            let mut samples = Vec::new();
            for (a, b) in &turn.clean {
                let room = MAX_EMBED_SECONDS - samples.len() as f64 / 16_000.0;
                if room <= 0.0 {
                    break;
                }
                samples.extend(wav.read(*a, b.min(a + room))?);
            }
            let rms = (samples.iter().map(|v| v * v).sum::<f32>() / samples.len().max(1) as f32).sqrt();
            if rms >= 0.001 {
                turn.vector = embedder.embed(&samples).ok();
            }
        }
        if index % 10 == 0 {
            progress(index, total);
        }
    }
    progress(total, total);
    Ok(())
}

pub fn summarize(turns: &[Turn], groups: usize) -> (Vec<GroupTurn>, Vec<GroupSummary>) {
    let mut summaries: Vec<GroupSummary> = (0..groups)
        .map(|g| GroupSummary { id: g as u16 + 1, seconds: 0.0, turns: 0, described: 0, voice: None, face: None, suggestions: Vec::new(), same_face_as: Vec::new() })
        .collect();
    let mut out = Vec::new();
    for turn in turns {
        let Some(group) = turn.group else { continue };
        out.push(GroupTurn { start: (turn.start * 1000.0).round() / 1000.0, end: (turn.end * 1000.0).round() / 1000.0, group: group as u16 + 1 });
        let summary = &mut summaries[group];
        summary.seconds += turn.end - turn.start;
        summary.turns += 1;
        if turn.vector.is_some() {
            summary.described += 1;
        }
    }
    for (g, summary) in summaries.iter_mut().enumerate() {
        let vectors: Vec<&[f32]> = turns.iter().filter(|t| t.group == Some(g)).filter_map(|t| t.vector.as_deref()).collect();
        summary.voice = voice::mean_vector(&vectors).map(|v| round_vector(&v));
        summary.seconds = (summary.seconds * 10.0).round() / 10.0;
    }
    (out, summaries)
}

/// Turns to check for faces: per group the turns with two clean seconds, spread over the meeting.
pub fn face_clip_times(turns: &[Turn], groups: usize) -> Vec<(usize, f64)> {
    let mut picks = Vec::new();
    for group in 0..groups {
        let mut candidates: Vec<usize> = (0..turns.len())
            .filter(|&i| turns[i].group == Some(group) && turns[i].clean.iter().any(|(a, b)| b - a >= 2.0))
            .collect();
        if candidates.is_empty() {
            continue;
        }
        candidates.sort_by(|&a, &b| turns[a].start.partial_cmp(&turns[b].start).unwrap_or(std::cmp::Ordering::Equal));
        let step = (candidates.len() as f64 / FACE_CLIPS_PER_GROUP as f64).max(1.0);
        let mut chosen = Vec::new();
        let mut at = 0.0;
        while (at as usize) < candidates.len() && chosen.len() < FACE_CLIPS_PER_GROUP {
            chosen.push(candidates[at as usize]);
            at += step;
        }
        for index in chosen {
            let (a, b) = turns[index]
                .clean
                .iter()
                .copied()
                .max_by(|x, y| (x.1 - x.0).partial_cmp(&(y.1 - y.0)).unwrap_or(std::cmp::Ordering::Equal))
                .expect("a clean piece");
            picks.push((index, (a + b) / 2.0));
        }
    }
    picks.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    picks.truncate(FACE_CLIPS_MAX);
    picks
}

pub struct FaceObservation {
    pub turn: usize,
    pub track: face::FaceTrack,
}

/// Links voice groups to talking faces: a group takes the face that at least two of its clips show talking, when that
/// face is 70% or more of the group's observations (JC-LIVE FACE_RULES).
pub fn link_faces(observations: &[FaceObservation], turns: &[Turn], summaries: &mut [GroupSummary]) -> usize {
    let vectors: Vec<Vec<f32>> = observations.iter().map(|o| o.track.vector.clone()).collect();
    let labels = voice::cluster(&vectors, FACE_DISTANCE);
    let people = labels.iter().copied().max().map_or(0, |m| m + 1);
    let mut linked: Vec<Option<usize>> = vec![None; summaries.len()];
    for (g, summary) in summaries.iter_mut().enumerate() {
        let mine: Vec<usize> = (0..observations.len()).filter(|&i| turns[observations[i].turn].group == Some(g)).collect();
        if mine.len() < 2 {
            continue;
        }
        let mut counts = std::collections::HashMap::new();
        for &i in &mine {
            *counts.entry(labels[i]).or_insert(0usize) += 1;
        }
        let (label, count) = counts.into_iter().max_by_key(|(label, count)| (*count, usize::MAX - label)).expect("observations");
        let share = count as f32 / mine.len() as f32;
        if count < 2 || share < 0.7 {
            continue;
        }
        let members: Vec<usize> = mine.iter().copied().filter(|&i| labels[i] == label).collect();
        let best = *members
            .iter()
            .max_by(|&&a, &&b| observations[a].track.talking.partial_cmp(&observations[b].track.talking).unwrap_or(std::cmp::Ordering::Equal))
            .expect("members");
        let refs: Vec<&[f32]> = members.iter().map(|&i| observations[i].track.vector.as_slice()).collect();
        let Some(vector) = voice::mean_vector(&refs) else { continue };
        let thumbnail = format!("data:image/bmp;base64,{}", STANDARD.encode(face::bmp(64, 64, &observations[best].track.thumbnail)));
        summary.face = Some(GroupFace {
            thumbnail,
            observations: members.len(),
            share: (share * 100.0).round() / 100.0,
            talking: observations[best].track.talking.unwrap_or(0.0),
            vector: round_vector(&vector),
        });
        linked[g] = Some(label);
    }
    for g in 0..summaries.len() {
        let Some(label) = linked[g] else { continue };
        summaries[g].same_face_as = (0..summaries.len()).filter(|&o| o != g && linked[o] == Some(label)).map(|o| o as u16 + 1).collect();
    }
    people
}

// ---------------------------------------------------------------------------------------------------------------
// Remembered people (local only).

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub voices: Vec<Vec<f32>>,
    #[serde(default)]
    pub faces: Vec<Vec<f32>>,
    #[serde(default)]
    pub thumbnail: Option<String>,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Default)]
struct PeopleFile {
    version: u32,
    people: Vec<Person>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonSummary {
    pub id: String,
    pub name: String,
    pub role: Option<String>,
    pub voices: usize,
    pub faces: usize,
    pub thumbnail: Option<String>,
    pub updated_at: String,
}

static PEOPLE_LOCK: Mutex<()> = Mutex::new(());

/// Voice and face vectors are personal data: the file is encrypted with Windows DPAPI for the current user and never
/// leaves this computer.
const PEOPLE_ENTROPY: &[u8] = b"stream-record/remembered-speakers/v1";

fn people_path<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    Ok(app.path().app_local_data_dir().map_err(|e| e.to_string())?.join("meeting-ko").join("remembered-speakers.dpapi"))
}

#[cfg(windows)]
fn unprotect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    windows_dpapi::decrypt_data(bytes, windows_dpapi::Scope::User, Some(PEOPLE_ENTROPY)).map_err(|_| "현재 Windows 사용자로 기억한 참여자 정보를 열지 못했습니다.".to_string())
}
#[cfg(windows)]
fn protect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    windows_dpapi::encrypt_data(bytes, windows_dpapi::Scope::User, Some(PEOPLE_ENTROPY)).map_err(|_| "기억한 참여자 정보를 암호화하지 못했습니다.".to_string())
}
#[cfg(not(windows))]
fn unprotect(_: &[u8]) -> Result<Vec<u8>, String> {
    Err("이 빌드는 Windows 보안 저장소가 필요합니다.".into())
}
#[cfg(not(windows))]
fn protect(_: &[u8]) -> Result<Vec<u8>, String> {
    Err("이 빌드는 Windows 보안 저장소가 필요합니다.".into())
}

fn load_people(path: &Path) -> Result<PeopleFile, String> {
    match crate::review_paths::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&unprotect(&bytes)?).map_err(|_| "기억한 참여자 파일을 읽지 못했습니다.".to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(PeopleFile { version: 1, people: Vec::new() }),
        Err(error) => Err(error.to_string()),
    }
}

fn save_people(path: &Path, file: &PeopleFile) -> Result<(), String> {
    use std::io::Write;
    let parent = path.parent().ok_or("기억한 참여자 저장 경로 오류")?;
    crate::review_paths::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let ciphertext = protect(&serde_json::to_vec(file).map_err(|e| e.to_string())?)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temporary.write_all(&ciphertext).and_then(|_| temporary.as_file().sync_all()).map_err(|e| e.to_string())?;
    temporary.persist(path).map_err(|_| "기억한 참여자 정보를 안전하게 교체하지 못했습니다.".to_string())?;
    Ok(())
}

pub fn valid_name(name: &str) -> bool {
    let name = name.trim();
    let count = name.chars().count();
    (2..=40).contains(&count) && name.chars().all(|c| c.is_alphanumeric() || " ·.-()".contains(c))
}

fn valid_vector(vector: &[f32], dimension: usize) -> bool {
    vector.len() == dimension && vector.iter().all(|v| v.is_finite()) && (vector.iter().map(|v| v * v).sum::<f32>().sqrt() - 1.0).abs() < 0.01
}

/// Best remembered match: the highest similarity per person must clear the threshold and lead the next person by the margin.
pub fn best_match<'a>(people: &'a [Person], vector: &[f32], faces: bool, threshold: f32, margin: f32) -> Option<(&'a Person, f32)> {
    let mut scored: Vec<(&Person, f32)> = people
        .iter()
        .filter_map(|person| {
            let list = if faces { &person.faces } else { &person.voices };
            list.iter().map(|v| voice::cosine(v, vector)).fold(None, |best: Option<f32>, s| Some(best.map_or(s, |b| b.max(s)))).map(|s| (person, s))
        })
        .collect();
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let (person, score) = *scored.first()?;
    let second = scored.get(1).map_or(-1.0, |s| s.1);
    (score >= threshold && score - second >= margin).then_some((person, score))
}

pub fn suggest(people: &[Person], summaries: &mut [GroupSummary]) {
    for summary in summaries.iter_mut() {
        let mut suggestions = Vec::new();
        if let Some(voice) = &summary.voice {
            if let Some((person, score)) = best_match(people, voice, false, 0.7, 0.1) {
                suggestions.push(Suggestion { name: person.name.clone(), role: person.role.clone(), by: "voice", similarity: (score * 1000.0).round() / 1000.0 });
            }
        }
        if let Some(face) = &summary.face {
            if let Some((person, score)) = best_match(people, &face.vector, true, 0.45, 0.08) {
                suggestions.push(Suggestion { name: person.name.clone(), role: person.role.clone(), by: "face", similarity: (score * 1000.0).round() / 1000.0 });
            }
        }
        summary.suggestions = suggestions;
    }
}

#[tauri::command]
pub async fn ko_list_remembered_speakers<R: Runtime>(app: AppHandle<R>) -> Result<Vec<PersonSummary>, String> {
    let path = people_path(&app)?;
    let _lock = PEOPLE_LOCK.lock().map_err(|_| "참여자 기억 잠금 오류")?;
    Ok(load_people(&path)?
        .people
        .into_iter()
        .map(|p| PersonSummary { id: p.id, name: p.name, role: p.role, voices: p.voices.len(), faces: p.faces.len(), thumbnail: p.thumbnail, updated_at: p.updated_at })
        .collect())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RememberRequest {
    pub name: String,
    pub role: Option<String>,
    pub voice: Option<Vec<f32>>,
    pub face: Option<Vec<f32>>,
    pub thumbnail: Option<String>,
}

/// Keeps a confirmed person's voice and/or face vector for later meetings. At most eight of each per person.
#[tauri::command]
pub async fn ko_remember_speaker<R: Runtime>(app: AppHandle<R>, request: RememberRequest) -> Result<PersonSummary, String> {
    let name = request.name.trim().to_string();
    if !valid_name(&name) {
        return Err("이름은 2~40자의 글자로 입력하세요.".into());
    }
    let role = request.role.map(|r| r.trim().chars().take(30).collect::<String>()).filter(|r| !r.is_empty());
    if let Some(voice) = &request.voice {
        if !valid_vector(voice, voice::DIMENSION) {
            return Err("목소리 정보 형식이 올바르지 않습니다.".into());
        }
    }
    if let Some(face) = &request.face {
        if !valid_vector(face, 128) {
            return Err("얼굴 정보 형식이 올바르지 않습니다.".into());
        }
    }
    if request.voice.is_none() && request.face.is_none() {
        return Err("기억할 목소리나 얼굴 정보가 없습니다.".into());
    }
    let prefix = "data:image/bmp;base64,";
    let thumbnail = request.thumbnail.filter(|t| t.len() <= 32_768 && t.starts_with(prefix) && STANDARD.decode(&t[prefix.len()..]).is_ok());
    let path = people_path(&app)?;
    let _lock = PEOPLE_LOCK.lock().map_err(|_| "참여자 기억 잠금 오류")?;
    let mut file = load_people(&path)?;
    file.version = 1;
    let now = chrono::Utc::now().to_rfc3339();
    let index = match file.people.iter().position(|p| p.name == name) {
        Some(index) => index,
        None => {
            if file.people.len() >= 500 {
                return Err("기억한 참여자가 500명을 넘었습니다. 필요 없는 사람을 지운 뒤 다시 시도하세요.".into());
            }
            file.people.push(Person { id: uuid::Uuid::new_v4().to_string(), name: name.clone(), role: None, voices: Vec::new(), faces: Vec::new(), thumbnail: None, updated_at: now.clone() });
            file.people.len() - 1
        }
    };
    let person = &mut file.people[index];
    if role.is_some() {
        person.role = role;
    }
    if let Some(voice) = request.voice {
        person.voices.push(round_vector(&voice));
        let excess = person.voices.len().saturating_sub(8);
        person.voices.drain(..excess);
    }
    if let Some(face) = request.face {
        person.faces.push(round_vector(&face));
        let excess = person.faces.len().saturating_sub(8);
        person.faces.drain(..excess);
    }
    if thumbnail.is_some() {
        person.thumbnail = thumbnail;
    }
    person.updated_at = now;
    let summary = PersonSummary { id: person.id.clone(), name: person.name.clone(), role: person.role.clone(), voices: person.voices.len(), faces: person.faces.len(), thumbnail: person.thumbnail.clone(), updated_at: person.updated_at.clone() };
    save_people(&path, &file)?;
    Ok(summary)
}

#[tauri::command]
pub async fn ko_forget_speaker<R: Runtime>(app: AppHandle<R>, id: String) -> Result<(), String> {
    let path = people_path(&app)?;
    let _lock = PEOPLE_LOCK.lock().map_err(|_| "참여자 기억 잠금 오류")?;
    let mut file = load_people(&path)?;
    let before = file.people.len();
    file.people.retain(|p| p.id != id);
    if file.people.len() == before {
        return Err("지울 참여자를 찾지 못했습니다.".into());
    }
    save_people(&path, &file)
}

pub fn remembered_people<R: Runtime>(app: &AppHandle<R>) -> Vec<Person> {
    let Ok(path) = people_path(app) else { return Vec::new() };
    let Ok(_lock) = PEOPLE_LOCK.lock() else { return Vec::new() };
    load_people(&path).map(|f| f.people).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------------------------
// Orchestration used by ko_run_diarization.

pub struct Models {
    pub voice: voice::VoiceEmbedder,
    pub faces: Option<(face::FaceDetector, face::FaceEmbedder, face::TalkingScorer)>,
}

pub fn load_models(directory: &Path, faces: bool) -> Result<Models, String> {
    crate::ensure_onnx_runtime_available().map_err(|e| format!("ONNX Runtime을 사용할 수 없습니다: {e}"))?;
    let threads = threads();
    let voice = voice::VoiceEmbedder::new(&verified_model(directory, &VOICE)?, threads).map_err(|e| e.to_string())?;
    let faces = if faces {
        Some((
            face::FaceDetector::new(&verified_model(directory, &FACE_DETECTOR)?, threads).map_err(|e| e.to_string())?,
            face::FaceEmbedder::new(&verified_model(directory, &FACE_RECOGNIZER)?, threads).map_err(|e| e.to_string())?,
            face::TalkingScorer::new(&verified_model(directory, &TALKING)?, threads).map_err(|e| e.to_string())?,
        ))
    } else {
        None
    };
    Ok(Models { voice, faces })
}

fn emit_progress<R: Runtime>(app: &AppHandle<R>, stage: &str, done: usize, total: usize) {
    let _ = app.emit("ko-speaker-progress", serde_json::json!({ "stage": stage, "done": done, "total": total }));
}

pub fn video_filter() -> String {
    format!("fps=25,scale={FRAME_W}:{FRAME_H}:force_original_aspect_ratio=decrease,pad={FRAME_W}:{FRAME_H}:(ow-iw)/2:(oh-ih)/2")
}

/// Decodes video frames from the start time as 854x480 BGR (letterboxed), at most sixty frames.
async fn video_frames(ffmpeg: &Path, source: &Path, start: f64, seconds: f64) -> Result<Vec<face::Frame>, String> {
    let mut command = tokio::process::Command::new(ffmpeg);
    command
        .args(["-nostdin", "-v", "error", "-protocol_whitelist", "file,pipe", "-ss", &format!("{:.3}", start.max(0.0)), "-i"])
        .arg(source)
        .args(["-t", &format!("{seconds:.3}"), "-map", "0:v:0", "-an", "-sn", "-vf", &video_filter(), "-frames:v", "60", "-f", "rawvideo", "-pix_fmt", "bgr24", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let mut child = command.spawn().map_err(|e| format!("영상 장면을 읽지 못했습니다: {e}"))?;
    let stdout = child.stdout.take().ok_or("영상 출력 파이프를 열지 못했습니다.")?;
    let size = FRAME_W * FRAME_H * 3;
    let mut data = Vec::new();
    tokio::time::timeout(Duration::from_secs(60), stdout.take((size * 61) as u64).read_to_end(&mut data))
        .await
        .map_err(|_| "영상 장면 읽기 시간 초과".to_string())?
        .map_err(|e| e.to_string())?;
    let _ = tokio::time::timeout(Duration::from_secs(10), child.wait()).await;
    Ok(data.chunks_exact(size).map(|c| face::Frame { width: FRAME_W, height: FRAME_H, bgr: c.to_vec() }).collect())
}

/// Voice groups for a converted recording and, when faces are requested and the source has a video stream, the
/// talking face of each group.
pub async fn identify<R: Runtime>(
    app: &AppHandle<R>,
    wav_path: &Path,
    source: &Path,
    segments: &[SpeakerSegment],
    faces: bool,
    cancel: &CancellationToken,
) -> Result<VoiceGroups, String> {
    let directory = app.path().resource_dir().map_err(|e| e.to_string())?.join(RESOURCE_DIR);
    let ffmpeg = crate::audio::ffmpeg::find_ffmpeg_path().ok_or("동봉된 ffmpeg를 찾지 못했습니다.")?;
    let progress_app = app.clone();
    let progress = Arc::new(move |stage: &str, done: usize, total: usize| emit_progress(&progress_app, stage, done, total));
    // A recording made with the live face check keeps its talking faces next to its audio file.
    let live = source.parent().map(super::live_faces::observations).unwrap_or_default();
    let mut groups = identify_core(&directory, &ffmpeg, wav_path, source, segments, faces, live, cancel, progress).await?;
    suggest(&remembered_people(app), &mut groups.groups);
    Ok(groups)
}

/// The analysis without application state, so it can be checked with real recordings outside the app.
#[allow(clippy::too_many_arguments)]
pub async fn identify_core(
    directory: &Path,
    ffmpeg: &Path,
    wav_path: &Path,
    source: &Path,
    segments: &[SpeakerSegment],
    faces: bool,
    live: Vec<(f64, face::FaceTrack)>,
    cancel: &CancellationToken,
    progress: Arc<dyn Fn(&str, usize, usize) + Send + Sync>,
) -> Result<VoiceGroups, String> {
    let models = {
        let directory = directory.to_path_buf();
        tokio::task::spawn_blocking(move || load_models(&directory, faces)).await.map_err(|e| e.to_string())??
    };
    let models = Arc::new(Mutex::new(models));
    let spans: Vec<Span> = segments.iter().map(|s| Span { start: s.start, end: s.end, speaker: s.speaker }).collect();
    let mut turns = build_turns(&spans);
    let wav_path_owned = wav_path.to_path_buf();
    let worker_models = models.clone();
    let worker_cancel = cancel.clone();
    let voice_progress = progress.clone();
    let (described, groups) = tokio::task::spawn_blocking(move || -> Result<(Vec<Turn>, usize), String> {
        let mut wav = PcmWav::open(&wav_path_owned)?;
        let mut guard = worker_models.lock().map_err(|_| "모델 잠금 오류".to_string())?;
        describe_voices(&mut wav, &mut turns, &mut guard.voice, &worker_cancel, |done, total| voice_progress("voice", done, total))?;
        let groups = assign_groups(&mut turns, VOICE_DISTANCE);
        Ok((turns, groups))
    })
    .await
    .map_err(|e| e.to_string())??;
    let turns = described;
    let (group_turns, mut summaries) = summarize(&turns, groups);
    let mut face_summary = None;
    if faces || !live.is_empty() {
        let started = std::time::Instant::now();
        let probe = if faces { video_frames(ffmpeg, source, 1.0, 0.2).await.unwrap_or_default() } else { Vec::new() };
        let picks = if probe.is_empty() { Vec::new() } else { face_clip_times(&turns, groups) };
        let mut observations = Vec::new();
        let live_count = live.len();
        for (seconds, track) in live {
            if let Some(turn) = live_turn(&turns, seconds, seconds + 2.0) {
                observations.push(FaceObservation { turn, track });
            }
        }
        for (done, (turn, middle)) in picks.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err("참여자 구분을 취소했습니다.".into());
            }
            progress("face", done, picks.len());
            let frames = match video_frames(ffmpeg, source, middle - 1.0, 2.0).await {
                Ok(frames) if frames.len() >= 10 => frames,
                _ => continue,
            };
            let wav_path_owned = wav_path.to_path_buf();
            let worker_models = models.clone();
            let start = (middle - 1.0).max(0.0);
            let seconds = frames.len() as f64 / face::FPS as f64;
            let tracks = tokio::task::spawn_blocking(move || -> Result<Vec<face::FaceTrack>, String> {
                let sound = PcmWav::open(&wav_path_owned)?.read(start, start + seconds)?;
                let mut guard = worker_models.lock().map_err(|_| "모델 잠금 오류".to_string())?;
                let Some((detector, embedder, talking)) = guard.faces.as_mut() else { return Ok(Vec::new()) };
                face::analyse_clip(&mut face::ClipModels { detector, embedder, talking }, &frames, &sound).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())?;
            let Ok(tracks) = tracks else { continue };
            if let Some(top) = tracks.into_iter().next() {
                if top.talking.unwrap_or(-1.0) > 0.0 && top.size >= 0.04 {
                    observations.push(FaceObservation { turn: *turn, track: top });
                }
            }
        }
        progress("face", picks.len(), picks.len());
        let people = link_faces(&observations, &turns, &mut summaries);
        face_summary = Some(FaceSummary {
            video: !probe.is_empty(),
            clips: picks.len() + live_count,
            live: live_count,
            observed: observations.len(),
            people,
            elapsed_seconds: (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
        });
    }
    Ok(VoiceGroups { method: METHOD, model_id: VOICE_MODEL_ID, distance: VOICE_DISTANCE, turns: group_turns, groups: summaries, faces: face_summary })
}

/// The grouped turn that overlaps a live clip the most (at least half of the clip).
fn live_turn(turns: &[Turn], start: f64, end: f64) -> Option<usize> {
    turns
        .iter()
        .enumerate()
        .filter(|(_, turn)| turn.group.is_some())
        .map(|(i, turn)| (i, (turn.end.min(end) - turn.start.max(start)).max(0.0)))
        .filter(|&(_, overlap)| overlap >= (end - start) / 2.0)
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(start: f64, end: f64, speaker: u8) -> Span {
        Span { start, end, speaker }
    }

    #[test]
    fn names_and_vectors_are_validated() {
        assert!(valid_name("홍길동"));
        assert!(valid_name("Kim Min-su"));
        assert!(!valid_name("a"));
        assert!(!valid_name("<script>"));
        assert!(valid_vector(&voice::normalized(vec![1.0; 128]).unwrap(), 128));
        assert!(!valid_vector(&vec![1.0; 128], 128));
    }

    #[test]
    fn remembered_matches_need_a_lead_over_the_next_person() {
        let unit = |v: &[f32]| voice::normalized(v.to_vec()).unwrap();
        let person = |name: &str, v: Vec<f32>| Person { id: name.into(), name: name.into(), role: None, voices: vec![v], faces: Vec::new(), thumbnail: None, updated_at: String::new() };
        let people = vec![person("가나", unit(&[1.0, 0.0, 0.0])), person("다라", unit(&[0.0, 1.0, 0.0]))];
        assert_eq!(best_match(&people, &unit(&[0.95, 0.1, 0.0]), false, 0.7, 0.1).map(|(p, _)| p.name.as_str()), Some("가나"));
        assert!(best_match(&people, &unit(&[0.7, 0.7, 0.0]), false, 0.7, 0.1).is_none());
        assert!(best_match(&[], &unit(&[1.0, 0.0, 0.0]), false, 0.7, 0.1).is_none());
    }

    #[tokio::test]
    #[ignore = "run explicitly with the bundled models, ffmpeg, the Nemotron runtime and a meeting video"]
    async fn real_video_groups_voices_and_links_talking_faces() {
        let env = |name: &str| PathBuf::from(std::env::var(name).unwrap_or_else(|_| panic!("{name} is required")));
        let (models, runtime, ffmpeg, video, root) = (env("STREAM_RECORD_IDENTIFY_MODELS"), env("STREAM_RECORD_DIARIZATION_RUNTIME"), env("STREAM_RECORD_FFMPEG"), env("STREAM_RECORD_VIDEO_FIXTURE"), env("STREAM_RECORD_TEST_ROOT"));
        ort::init_from(env("STREAM_RECORD_ORT").to_string_lossy().into_owned()).with_telemetry(false).commit().unwrap();
        let wav = root.join("identify-audio.wav");
        let status = std::process::Command::new(&ffmpeg)
            .args(["-nostdin", "-v", "error", "-y", "-i"])
            .arg(&video)
            .args(["-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", "-f", "wav"])
            .arg(&wav)
            .status()
            .unwrap();
        assert!(status.success());
        let seconds = PcmWav::open(&wav).unwrap().seconds();
        let started = std::time::Instant::now();
        let request = super::super::diarization::DiarizationRequest { audio_path: wav.clone(), duration_seconds: seconds, runtime_dir: runtime };
        let diarized = super::super::diarization::run(&request, &CancellationToken::new()).await.unwrap();
        let diarized_at = started.elapsed().as_secs_f64();
        let progress: Arc<dyn Fn(&str, usize, usize) + Send + Sync> = Arc::new(|_, _, _| {});
    let groups = identify_core(&models, &ffmpeg, &wav, &video, &diarized.segments, true, Vec::new(), &CancellationToken::new(), progress).await.unwrap();
        crate::review_paths::fs::write(root.join("identify-result.json"), serde_json::to_vec_pretty(&groups).unwrap()).unwrap();
        let faces = groups.faces.clone().unwrap();
        println!(
            "REAL_IDENTIFY seconds={seconds:.1} nemotron_speakers={} turns={} groups={} faces_linked={} clips={} observed={} diarize_s={diarized_at:.1} total_s={:.1}",
            diarized.segments.iter().map(|s| s.speaker).collect::<std::collections::BTreeSet<_>>().len(),
            groups.turns.len(),
            groups.groups.len(),
            groups.groups.iter().filter(|g| g.face.is_some()).count(),
            faces.clips,
            faces.observed,
            started.elapsed().as_secs_f64()
        );
        assert!(faces.video && !groups.groups.is_empty());
        assert!(groups.turns.iter().all(|t| t.end <= seconds + 0.1));
    }

    #[test]
    fn faces_link_only_with_two_agreeing_clips() {
        let unit = |v: &[f32]| voice::normalized(v.to_vec()).unwrap();
        let track = |v: Vec<f32>| face::FaceTrack { frames: 50, first: 0, size: 0.1, center_x: 0.5, talking: Some(0.5), talking_share: Some(0.6), vector: v, thumbnail: vec![0; 64 * 64 * 3] };
        let mut turns = build_turns(&[segment(0.0, 5.0, 1), segment(5.0, 9.0, 2), segment(10.0, 15.0, 1)]);
        turns[0].group = Some(0);
        turns[1].group = Some(1);
        turns[2].group = Some(0);
        let (_, mut summaries) = summarize(&turns, 2);
        let observations = vec![
            FaceObservation { turn: 0, track: track(unit(&[1.0, 0.0])) },
            FaceObservation { turn: 2, track: track(unit(&[0.98, 0.1])) },
            FaceObservation { turn: 1, track: track(unit(&[0.0, 1.0])) },
        ];
        link_faces(&observations, &turns, &mut summaries);
        assert!(summaries[0].face.is_some());
        assert_eq!(summaries[0].face.as_ref().unwrap().observations, 2);
        assert!(summaries[1].face.is_none());
    }
}

