//! Talking-face check for naming speakers from meeting video.
//!
//! A meeting broadcast often shows two people side by side and others seated behind them, so a face on screen is not
//! the speaker. For a two-second clip (25 frames a second and its sound) this module finds faces with YuNet, follows
//! them across frames, scores which face is talking with Light-ASD (faces and sound together) and describes each face
//! with SFace for comparison. Ported from JC-LIVE worker/face_review.py, which uses the same models through OpenCV and
//! PyTorch:
//! - YuNet 2023mar (opencv_zoo, MIT); input made dynamic, weights unchanged.
//! - SFace 2021dec (opencv_zoo, Apache-2.0).
//! - Light-ASD (Junhua-Liao/Light-ASD, MIT, AVA-ActiveSpeaker weights) exported to ONNX.
use super::features::psf_mfcc;
use ort::{session::Session, value::TensorRef};
use std::path::Path;

/// Faces smaller than this share of the clip's longest side carry too little detail (people seated at the back).
pub const MIN_FACE_SHARE: f32 = 40.0 / 1280.0;
pub const DETECTION_SCORE: f32 = 0.8;
const NMS_THRESHOLD: f32 = 0.3;
const TOP_K: usize = 5000;
const CROP_SCALE: f32 = 0.40;
pub const FPS: usize = 25;

#[derive(Clone)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub bgr: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Face {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub landmarks: [[f32; 2]; 5],
    pub score: f32,
}

fn session(model: &Path, threads: usize) -> anyhow::Result<Session> {
    Ok(Session::builder()?
        .with_intra_threads(threads.max(1))?
        .with_inter_threads(1)?
        .commit_from_file(model)?)
}

pub struct FaceDetector {
    session: Session,
}

impl FaceDetector {
    pub fn new(model: &Path, threads: usize) -> anyhow::Result<Self> {
        Ok(Self { session: session(model, threads)? })
    }

    /// YuNet as cv2.FaceDetectorYN: the frame is padded to multiples of 32, read as BGR 0..255.
    pub fn detect(&mut self, frame: &Frame, score_threshold: f32) -> anyhow::Result<Vec<Face>> {
        anyhow::ensure!(frame.width >= 32 && frame.height >= 32 && frame.bgr.len() == frame.width * frame.height * 3, "invalid frame");
        let pw = (frame.width - 1) / 32 * 32 + 32;
        let ph = (frame.height - 1) / 32 * 32 + 32;
        let plane = pw * ph;
        let mut input = vec![0f32; 3 * plane];
        for y in 0..frame.height {
            for x in 0..frame.width {
                let source = (y * frame.width + x) * 3;
                let target = y * pw + x;
                input[target] = frame.bgr[source] as f32;
                input[plane + target] = frame.bgr[source + 1] as f32;
                input[2 * plane + target] = frame.bgr[source + 2] as f32;
            }
        }
        let outputs = self
            .session
            .run(ort::inputs!["input" => TensorRef::from_array_view(([1usize, 3, ph, pw], input.as_slice()))?])?;
        let mut faces = Vec::new();
        for stride in [8usize, 16, 32] {
            let (cols, rows) = (pw / stride, ph / stride);
            let (_, cls) = outputs[format!("cls_{stride}").as_str()].try_extract_tensor::<f32>()?;
            let (_, obj) = outputs[format!("obj_{stride}").as_str()].try_extract_tensor::<f32>()?;
            let (_, bbox) = outputs[format!("bbox_{stride}").as_str()].try_extract_tensor::<f32>()?;
            let (_, kps) = outputs[format!("kps_{stride}").as_str()].try_extract_tensor::<f32>()?;
            anyhow::ensure!(cls.len() == rows * cols && bbox.len() == rows * cols * 4 && kps.len() == rows * cols * 10, "unexpected detector output");
            let s = stride as f32;
            for r in 0..rows {
                for c in 0..cols {
                    let i = r * cols + c;
                    let score = (cls[i].clamp(0.0, 1.0) * obj[i].clamp(0.0, 1.0)).sqrt();
                    if score < score_threshold {
                        continue;
                    }
                    let cx = (c as f32 + bbox[i * 4]) * s;
                    let cy = (r as f32 + bbox[i * 4 + 1]) * s;
                    let w = bbox[i * 4 + 2].exp() * s;
                    let h = bbox[i * 4 + 3].exp() * s;
                    let mut landmarks = [[0f32; 2]; 5];
                    for (n, point) in landmarks.iter_mut().enumerate() {
                        *point = [(kps[i * 10 + 2 * n] + c as f32) * s, (kps[i * 10 + 2 * n + 1] + r as f32) * s];
                    }
                    faces.push(Face { x: cx - w / 2.0, y: cy - h / 2.0, w, h, landmarks, score });
                }
            }
        }
        Ok(non_maximum_suppression(faces, score_threshold))
    }
}

/// cv2.dnn.NMSBoxes on integer boxes, as OpenCV's detector calls it.
fn non_maximum_suppression(faces: Vec<Face>, score_threshold: f32) -> Vec<Face> {
    if faces.len() <= 1 {
        return faces;
    }
    let boxes: Vec<[i64; 4]> = faces.iter().map(|f| [f.x as i64, f.y as i64, f.w as i64, f.h as i64]).collect();
    let mut order: Vec<usize> = (0..faces.len()).filter(|&i| faces[i].score > score_threshold).collect();
    order.sort_by(|&a, &b| faces[b].score.partial_cmp(&faces[a].score).unwrap_or(std::cmp::Ordering::Equal));
    order.truncate(TOP_K);
    let overlap = |a: &[i64; 4], b: &[i64; 4]| -> f32 {
        let w = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
        let h = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
        if w <= 0 || h <= 0 {
            return 0.0;
        }
        let inter = (w * h) as f64;
        (inter / ((a[2] * a[3] + b[2] * b[3]) as f64 - inter)) as f32
    };
    let mut kept: Vec<usize> = Vec::new();
    for index in order {
        if kept.iter().all(|&k| overlap(&boxes[index], &boxes[k]) <= NMS_THRESHOLD) {
            kept.push(index);
        }
    }
    kept.into_iter().map(|i| faces[i].clone()).collect()
}

/// cv2.FaceRecognizerSF.alignCrop: the similarity transform (Umeyama) taking the five landmarks to the ArcFace template.
pub fn alignment(landmarks: &[[f32; 2]; 5]) -> [[f64; 3]; 2] {
    const DST: [[f64; 2]; 5] = [[38.2946, 51.6963], [73.5318, 51.5014], [56.0252, 71.7366], [41.5493, 92.3655], [70.7299, 92.2041]];
    const DST_MEAN: [f64; 2] = [56.0262, 71.9008];
    let mean = [
        landmarks.iter().map(|p| p[0] as f64).sum::<f64>() / 5.0,
        landmarks.iter().map(|p| p[1] as f64).sum::<f64>() / 5.0,
    ];
    let (mut a00, mut a01, mut a10, mut a11, mut variance) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for i in 0..5 {
        let s = [landmarks[i][0] as f64 - mean[0], landmarks[i][1] as f64 - mean[1]];
        let d = [DST[i][0] - DST_MEAN[0], DST[i][1] - DST_MEAN[1]];
        a00 += d[0] * s[0];
        a01 += d[0] * s[1];
        a10 += d[1] * s[0];
        a11 += d[1] * s[1];
        variance += s[0] * s[0] + s[1] * s[1];
    }
    let (a00, a01, a10, a11, variance) = (a00 / 5.0, a01 / 5.0, a10 / 5.0, a11 / 5.0, variance / 5.0);
    // For a 2x2 cross-covariance the optimal rotation (or reflection when the determinant is negative) and the sum of
    // the signed singular values have closed forms.
    let (rotation, singular) = if a00 * a11 - a01 * a10 >= 0.0 {
        let angle = (a10 - a01).atan2(a00 + a11);
        ([[angle.cos(), -angle.sin()], [angle.sin(), angle.cos()]], (a00 + a11).hypot(a10 - a01))
    } else {
        let angle = (a10 + a01).atan2(a00 - a11);
        ([[angle.cos(), angle.sin()], [angle.sin(), -angle.cos()]], (a00 - a11).hypot(a10 + a01))
    };
    let scale = if variance > 0.0 { singular / variance } else { 1.0 };
    let tx = DST_MEAN[0] - scale * (rotation[0][0] * mean[0] + rotation[0][1] * mean[1]);
    let ty = DST_MEAN[1] - scale * (rotation[1][0] * mean[0] + rotation[1][1] * mean[1]);
    [[scale * rotation[0][0], scale * rotation[0][1], tx], [scale * rotation[1][0], scale * rotation[1][1], ty]]
}

fn bilinear(frame: &Frame, x: f64, y: f64, channel: usize, border: f64) -> f64 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let pixel = |px: f64, py: f64| -> f64 {
        if px < 0.0 || py < 0.0 || px >= frame.width as f64 || py >= frame.height as f64 {
            border
        } else {
            frame.bgr[(py as usize * frame.width + px as usize) * 3 + channel] as f64
        }
    };
    pixel(x0, y0) * (1.0 - fx) * (1.0 - fy) + pixel(x0 + 1.0, y0) * fx * (1.0 - fy) + pixel(x0, y0 + 1.0) * (1.0 - fx) * fy + pixel(x0 + 1.0, y0 + 1.0) * fx * fy
}

/// warpAffine(frame, transform, 112x112, INTER_LINEAR, BORDER_CONSTANT 0) into planar RGB floats, as SFace reads it
/// (blobFromImage with swapRB).
pub fn aligned_face(frame: &Frame, landmarks: &[[f32; 2]; 5]) -> Vec<f32> {
    let m = alignment(landmarks);
    let det = m[0][0] * m[1][1] - m[0][1] * m[1][0];
    let inverse = if det.abs() > 1e-12 {
        let (i00, i01, i10, i11) = (m[1][1] / det, -m[0][1] / det, -m[1][0] / det, m[0][0] / det);
        [[i00, i01, -(i00 * m[0][2] + i01 * m[1][2])], [i10, i11, -(i10 * m[0][2] + i11 * m[1][2])]]
    } else {
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
    };
    let plane = 112 * 112;
    let mut out = vec![0f32; 3 * plane];
    for y in 0..112 {
        for x in 0..112 {
            let sx = inverse[0][0] * x as f64 + inverse[0][1] * y as f64 + inverse[0][2];
            let sy = inverse[1][0] * x as f64 + inverse[1][1] * y as f64 + inverse[1][2];
            for (target, channel) in [(0usize, 2usize), (1, 1), (2, 0)] {
                out[target * plane + y * 112 + x] = bilinear(frame, sx, sy, channel, 0.0).round() as f32;
            }
        }
    }
    out
}

pub struct FaceEmbedder {
    session: Session,
}

impl FaceEmbedder {
    pub fn new(model: &Path, threads: usize) -> anyhow::Result<Self> {
        Ok(Self { session: session(model, threads)? })
    }

    /// Unit-length 128-dimension SFace vector of an aligned face.
    pub fn embed(&mut self, frame: &Frame, face: &Face) -> anyhow::Result<Vec<f32>> {
        let input = aligned_face(frame, &face.landmarks);
        let outputs = self
            .session
            .run(ort::inputs!["data" => TensorRef::from_array_view(([1usize, 3, 112, 112], input.as_slice()))?])?;
        let (_, values) = outputs["fc1"].try_extract_tensor::<f32>()?;
        anyhow::ensure!(values.len() == 128, "unexpected face vector size");
        super::voice::normalized(values.to_vec()).ok_or_else(|| anyhow::anyhow!("invalid face vector"))
    }
}

pub struct TalkingScorer {
    session: Session,
}

impl TalkingScorer {
    pub fn new(model: &Path, threads: usize) -> anyhow::Result<Self> {
        Ok(Self { session: session(model, threads)? })
    }

    /// Light-ASD talking logits per video frame. mfcc: 100 frames a second x 13; faces: frames x 112 x 112 grey at
    /// 25 frames a second. Returns None for tracks shorter than five frames.
    pub fn scores(&mut self, mfcc: &[f32], faces: &[u8], frames: usize) -> anyhow::Result<Option<Vec<f32>>> {
        let audio_frames = mfcc.len() / 13;
        let usable = (audio_frames - audio_frames % 4) / 4;
        let video = usable.min(frames);
        if video < 5 {
            return Ok(None);
        }
        let audio: &[f32] = &mfcc[..video * 4 * 13];
        let pixels: Vec<f32> = faces[..video * 112 * 112].iter().map(|v| *v as f32).collect();
        let outputs = self.session.run(ort::inputs![
            "audio" => TensorRef::from_array_view(([1usize, video * 4, 13], audio))?,
            "faces" => TensorRef::from_array_view(([1usize, video, 112, 112], pixels.as_slice()))?,
        ])?;
        let (_, values) = outputs["talking"].try_extract_tensor::<f32>()?;
        anyhow::ensure!(values.len() == video, "unexpected talking output");
        Ok(Some(values.to_vec()))
    }
}

fn box_overlap(a: &Face, b: &Face) -> f32 {
    let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    let inter = w * h;
    inter / (a.w * a.h + b.w * b.h - inter)
}

/// scipy.signal.medfilt with zero padding, as Light-ASD smooths the face boxes.
fn median_smooth(values: &[f32], kernel: usize) -> Vec<f32> {
    let half = kernel / 2;
    (0..values.len())
        .map(|i| {
            let mut window: Vec<f32> = (0..kernel)
                .map(|k| {
                    let index = i as isize + k as isize - half as isize;
                    if index < 0 || index >= values.len() as isize { 0.0 } else { values[index as usize] }
                })
                .collect();
            window.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            window[half]
        })
        .collect()
}

fn grey(b: u8, g: u8, r: u8) -> u8 {
    // OpenCV's fixed-point BGR2GRAY.
    ((r as u32 * 4899 + g as u32 * 9617 + b as u32 * 1868 + (1 << 13)) >> 14) as u8
}

/// Light-ASD's crop (Columbia_test.py crop_video): a square around the smoothed box, padded with grey 110, resized to
/// 224 and cut to the middle 112.
fn track_crops(frames: &[Frame], indices: &[usize], boxes: &[Face]) -> Option<Vec<u8>> {
    let sizes = median_smooth(&boxes.iter().map(|b| b.w.max(b.h) / 2.0).collect::<Vec<_>>(), 13);
    let ys = median_smooth(&boxes.iter().map(|b| b.y + b.h / 2.0).collect::<Vec<_>>(), 13);
    let xs = median_smooth(&boxes.iter().map(|b| b.x + b.w / 2.0).collect::<Vec<_>>(), 13);
    let mut out = Vec::with_capacity(indices.len() * 112 * 112);
    for (i, &index) in indices.iter().enumerate() {
        let frame = &frames[index];
        let bs = sizes[i];
        let pad = (bs * (1.0 + 2.0 * CROP_SCALE)) as isize;
        let (my, mx) = (ys[i] + pad as f32, xs[i] + pad as f32);
        let (top, bottom) = ((my - bs) as isize, (my + bs * (1.0 + 2.0 * CROP_SCALE)) as isize);
        let (left, right) = ((mx - bs * (1.0 + CROP_SCALE)) as isize, (mx + bs * (1.0 + CROP_SCALE)) as isize);
        let (padded_w, padded_h) = (frame.width as isize + 2 * pad, frame.height as isize + 2 * pad);
        let (top, left) = (top.max(0), left.max(0));
        let (bottom, right) = (bottom.min(padded_h), right.min(padded_w));
        if bottom <= top || right <= left {
            return None;
        }
        let (crop_h, crop_w) = ((bottom - top) as usize, (right - left) as usize);
        let sample = |cx: isize, cy: isize| -> u8 {
            let (fx, fy) = (cx + left - pad, cy + top - pad);
            if fx < 0 || fy < 0 || fx >= frame.width as isize || fy >= frame.height as isize {
                return 110;
            }
            let p = (fy as usize * frame.width + fx as usize) * 3;
            grey(frame.bgr[p], frame.bgr[p + 1], frame.bgr[p + 2])
        };
        let (scale_x, scale_y) = (crop_w as f64 / 224.0, crop_h as f64 / 224.0);
        for y in 56..168 {
            let sy = ((y as f64 + 0.5) * scale_y - 0.5).max(0.0);
            let y0 = (sy.floor() as isize).min(crop_h as isize - 1);
            let y1 = (y0 + 1).min(crop_h as isize - 1);
            let fy = sy - y0 as f64;
            for x in 56..168 {
                let sx = ((x as f64 + 0.5) * scale_x - 0.5).max(0.0);
                let x0 = (sx.floor() as isize).min(crop_w as isize - 1);
                let x1 = (x0 + 1).min(crop_w as isize - 1);
                let fx = sx - x0 as f64;
                let value = sample(x0, y0) as f64 * (1.0 - fx) * (1.0 - fy)
                    + sample(x1, y0) as f64 * fx * (1.0 - fy)
                    + sample(x0, y1) as f64 * (1.0 - fx) * fy
                    + sample(x1, y1) as f64 * fx * fy;
                out.push(value.round().clamp(0.0, 255.0) as u8);
            }
        }
    }
    Some(out)
}

/// A face followed through a clip, with its talking score.
#[derive(Clone, Debug)]
#[allow(dead_code)] // frames, first, center_x and talking_share are read by the reference comparison (tools/identify).
pub struct FaceTrack {
    pub frames: usize,
    pub first: usize,
    /// Largest box side as a share of the clip's longest side.
    pub size: f32,
    pub center_x: f32,
    /// Mean Light-ASD logit; above 0 the model judges the face to be talking.
    pub talking: Option<f32>,
    pub talking_share: Option<f32>,
    pub vector: Vec<f32>,
    /// 64x64 BGR thumbnail of the face from the middle of the track.
    pub thumbnail: Vec<u8>,
}

pub struct ClipModels<'a> {
    pub detector: &'a mut FaceDetector,
    pub embedder: &'a mut FaceEmbedder,
    pub talking: &'a mut TalkingScorer,
}

/// Faces of a clip sorted by talking score (highest first). sound: 16 kHz mono samples in [-1, 1) covering the frames.
pub fn analyse_clip(models: &mut ClipModels<'_>, frames: &[Frame], sound: &[f32]) -> anyhow::Result<Vec<FaceTrack>> {
    let Some(first_frame) = frames.first() else { return Ok(Vec::new()) };
    let longest = first_frame.width.max(first_frame.height) as f32;
    let min_face = MIN_FACE_SHARE * longest;
    struct Track {
        frames: Vec<usize>,
        boxes: Vec<Face>,
        vectors: Vec<Vec<f32>>,
    }
    let mut tracks: Vec<Track> = Vec::new();
    for (index, frame) in frames.iter().enumerate() {
        for face in models.detector.detect(frame, DETECTION_SCORE)? {
            if face.w.min(face.h) < min_face {
                continue;
            }
            // The first track with the largest overlap, as Python's max() picks it.
            let mut candidate: Option<(usize, f32)> = None;
            for (i, t) in tracks.iter().enumerate() {
                let overlap = box_overlap(&t.boxes[t.boxes.len() - 1], &face);
                if index - t.frames[t.frames.len() - 1] <= 2 && overlap >= 0.3 && candidate.map_or(true, |(_, best)| overlap > best) {
                    candidate = Some((i, overlap));
                }
            }
            let candidate = candidate.map(|(i, _)| i);
            let track = match candidate {
                Some(i) if tracks[i].frames[tracks[i].frames.len() - 1] != index => i,
                _ => {
                    tracks.push(Track { frames: Vec::new(), boxes: Vec::new(), vectors: Vec::new() });
                    tracks.len() - 1
                }
            };
            let entry = &mut tracks[track];
            entry.frames.push(index);
            entry.boxes.push(face.clone());
            if entry.frames.len() % 8 == 1 && entry.vectors.len() < 4 {
                entry.vectors.push(models.embedder.embed(frame, &face)?);
            }
        }
    }
    let samples: Vec<f32> = sound.iter().map(|v| (v * 32768.0).round().clamp(-32768.0, 32767.0)).collect();
    let (_, mfcc) = psf_mfcc(&samples);
    let mut out = Vec::new();
    for track in tracks {
        if track.frames.len() < 10 || track.vectors.is_empty() {
            continue;
        }
        let (first, last) = (track.frames[0], track.frames[track.frames.len() - 1]);
        let mut filled_frames: Vec<usize> = Vec::new();
        let mut filled_boxes: Vec<Face> = Vec::new();
        for (index, face) in track.frames.iter().zip(track.boxes.iter()) {
            while let Some(&previous) = filled_frames.last() {
                if previous + 1 >= *index {
                    break;
                }
                filled_frames.push(previous + 1);
                let copy = filled_boxes[filled_boxes.len() - 1].clone();
                filled_boxes.push(copy);
            }
            filled_frames.push(*index);
            filled_boxes.push(face.clone());
        }
        let logits = match track_crops(frames, &filled_frames, &filled_boxes) {
            Some(faces) if !mfcc.is_empty() => {
                let start = (first * 4 * 13).min(mfcc.len());
                let end = ((last + 1) * 4 * 13).min(mfcc.len());
                models.talking.scores(&mfcc[start..end], &faces, filled_frames.len())?
            }
            _ => None,
        };
        let refs: Vec<&[f32]> = track.vectors.iter().map(|v| v.as_slice()).collect();
        let Some(vector) = super::voice::mean_vector(&refs) else { continue };
        let size = track.boxes.iter().map(|b| b.w.max(b.h)).fold(0.0f32, f32::max) / longest;
        let center_x = track.boxes.iter().map(|b| b.x + b.w / 2.0).sum::<f32>() / track.boxes.len() as f32 / first_frame.width as f32;
        let middle = track.boxes.len() / 2;
        let thumbnail = face_thumbnail(&frames[track.frames[middle]], &track.boxes[middle], 64);
        out.push(FaceTrack {
            frames: track.frames.len(),
            first,
            size,
            center_x,
            talking: logits.as_ref().map(|v| v.iter().sum::<f32>() / v.len() as f32),
            talking_share: logits.as_ref().map(|v| v.iter().filter(|x| **x > 0.0).count() as f32 / v.len() as f32),
            vector,
            thumbnail,
        });
    }
    out.sort_by(|a, b| b.talking.unwrap_or(-99.0).partial_cmp(&a.talking.unwrap_or(-99.0)).unwrap_or(std::cmp::Ordering::Equal));
    Ok(out)
}

/// Square BGR thumbnail around a face box with some margin.
pub fn face_thumbnail(frame: &Frame, face: &Face, size: usize) -> Vec<u8> {
    let side = face.w.max(face.h) as f64 * 1.3;
    let (cx, cy) = ((face.x + face.w / 2.0) as f64, (face.y + face.h / 2.0) as f64);
    let (left, top) = (cx - side / 2.0, cy - side / 2.0);
    let mut out = Vec::with_capacity(size * size * 3);
    for y in 0..size {
        for x in 0..size {
            let sx = left + (x as f64 + 0.5) * side / size as f64 - 0.5;
            let sy = top + (y as f64 + 0.5) * side / size as f64 - 0.5;
            for channel in 0..3 {
                out.push(bilinear(frame, sx, sy, channel, 255.0).round().clamp(0.0, 255.0) as u8);
            }
        }
    }
    out
}

/// A 24-bit BMP of BGR pixels, for showing face thumbnails as data URLs without an image codec dependency.
pub fn bmp(width: usize, height: usize, bgr: &[u8]) -> Vec<u8> {
    let row = (width * 3 + 3) / 4 * 4;
    let size = 54 + row * height;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(height as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]);
    for y in (0..height).rev() {
        out.extend_from_slice(&bgr[y * width * 3..(y + 1) * width * 3]);
        out.extend(std::iter::repeat(0u8).take(row - width * 3));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_maps_the_template_onto_itself() {
        let template = [[38.2946f32, 51.6963], [73.5318, 51.5014], [56.0252, 71.7366], [41.5493, 92.3655], [70.7299, 92.2041]];
        let m = alignment(&template);
        assert!((m[0][0] - 1.0).abs() < 1e-3 && m[0][1].abs() < 1e-3 && m[1][0].abs() < 1e-3 && (m[1][1] - 1.0).abs() < 1e-3);
        assert!(m[0][2].abs() < 0.01 && m[1][2].abs() < 0.01);
        // Twice the size, shifted: the transform halves and moves back.
        let moved = template.map(|p| [p[0] * 2.0 + 100.0, p[1] * 2.0 + 40.0]);
        let m = alignment(&moved);
        assert!((m[0][0] - 0.5).abs() < 1e-3 && (m[1][1] - 0.5).abs() < 1e-3);
        assert!((m[0][2] + 50.0).abs() < 0.05 && (m[1][2] + 20.0).abs() < 0.05);
    }

    #[test]
    fn suppression_keeps_the_best_of_overlapping_boxes() {
        let face = |x: f32, score: f32| Face { x, y: 10.0, w: 50.0, h: 60.0, landmarks: [[0.0; 2]; 5], score };
        let kept = non_maximum_suppression(vec![face(10.0, 0.9), face(12.0, 0.95), face(200.0, 0.85)], 0.8);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].x, 12.0);
        assert_eq!(kept[1].x, 200.0);
    }

    #[test]
    fn median_smoothing_pads_with_zero() {
        assert_eq!(median_smooth(&[5.0, 5.0, 5.0], 3), vec![5.0, 5.0, 5.0]);
        assert_eq!(median_smooth(&[1.0, 9.0, 1.0, 1.0], 3), vec![1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn grey_matches_opencv_weights() {
        assert_eq!(grey(0, 0, 255), 76);
        assert_eq!(grey(0, 255, 0), 150);
        assert_eq!(grey(255, 0, 0), 29);
        assert_eq!(grey(255, 255, 255), 255);
    }

    #[test]
    fn bitmap_header_and_padding() {
        let image = bmp(2, 1, &[1, 2, 3, 4, 5, 6]);
        assert_eq!(&image[..2], b"BM");
        assert_eq!(image.len(), 54 + 8);
        assert_eq!(&image[54..62], &[1, 2, 3, 4, 5, 6, 0, 0]);
    }
}
