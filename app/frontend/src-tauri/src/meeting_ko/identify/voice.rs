//! Voice features for grouping a meeting's sentences by speaker.
//!
//! WeSpeaker ResNet34 (VoxCeleb, Apache-2.0, sherpa-onnx export) turns one person's speech into a 256-dimension
//! vector. Sentences of one voice are then grouped by average-linkage agglomerative clustering on cosine distance.
//! The number of groups is not fixed, so meetings with more than eight people keep separate groups. A vector compares
//! voices inside this computer only; it is not an identity check.
use super::features::{kaldi_fbank, FbankOptions};
use ort::{session::Session, value::TensorRef};
use std::path::Path;

pub const DIMENSION: usize = 256;

pub struct VoiceEmbedder {
    session: Session,
    options: FbankOptions,
    mean_normalize: bool,
}

impl VoiceEmbedder {
    pub fn new(model: &Path, threads: usize) -> anyhow::Result<Self> {
        let session = Session::builder()?
            .with_intra_threads(threads.max(1))?
            .with_inter_threads(1)?
            .commit_from_file(model)?;
        // sherpa-onnx computes these features with snip_edges=false, high_freq=-400 and no mean normalization; the
        // Rust features matched its embeddings at cosine 1.00000 on two council recordings (2026-12-23).
        Ok(Self { session, options: FbankOptions { snip_edges: false, high_freq: -400.0, ..FbankOptions::default() }, mean_normalize: false })
    }

    #[cfg(test)]
    pub fn with_features(mut self, options: FbankOptions, mean_normalize: bool) -> Self {
        self.options = options;
        self.mean_normalize = mean_normalize;
        self
    }

    /// Unit-length voice vector of 16 kHz mono samples in [-1, 1). Needs at least half a second of sound.
    pub fn embed(&mut self, samples: &[f32]) -> anyhow::Result<Vec<f32>> {
        let (frames, mut features) = kaldi_fbank(samples, &self.options);
        anyhow::ensure!(frames >= 50, "voice sample too short");
        let bins = self.options.num_bins;
        if self.mean_normalize {
            for bin in 0..bins {
                let mean = (0..frames).map(|f| features[f * bins + bin]).sum::<f32>() / frames as f32;
                for f in 0..frames {
                    features[f * bins + bin] -= mean;
                }
            }
        }
        let outputs = self
            .session
            .run(ort::inputs!["feats" => TensorRef::from_array_view(([1usize, frames, bins], features.as_slice()))?])?;
        let (_, values) = outputs["embs"].try_extract_tensor::<f32>()?;
        anyhow::ensure!(values.len() == DIMENSION, "unexpected voice vector size");
        normalized(values.to_vec()).ok_or_else(|| anyhow::anyhow!("invalid voice vector"))
    }
}

pub fn normalized(mut vector: Vec<f32>) -> Option<Vec<f32>> {
    let norm = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
    if !norm.is_finite() || norm <= 1e-9 || vector.iter().any(|v| !v.is_finite()) {
        return None;
    }
    vector.iter_mut().for_each(|v| *v /= norm);
    Some(vector)
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

pub fn mean_vector(vectors: &[&[f32]]) -> Option<Vec<f32>> {
    let first = vectors.first()?;
    let mut sum = vec![0f32; first.len()];
    for vector in vectors {
        for (slot, value) in sum.iter_mut().zip(vector.iter()) {
            *slot += value;
        }
    }
    normalized(sum)
}

/// Average-linkage agglomerative clustering of unit vectors (nearest-neighbour chain, O(n^2) memory and time).
/// Clusters closer than distance_threshold (1 - cosine) are merged. Returns one label per vector, numbered from 0 in
/// order of first appearance. The chain finds merges out of height order, so the whole tree is built first; average
/// linkage never merges below a child merge, so applying every merge up to the threshold gives the flat clustering.
pub fn cluster(vectors: &[Vec<f32>], distance_threshold: f32) -> Vec<usize> {
    let n = vectors.len();
    if n == 0 {
        return Vec::new();
    }
    let mut distance = vec![0f32; n * n];
    for i in 0..n {
        for j in i + 1..n {
            let value = (1.0 - cosine(&vectors[i], &vectors[j])).max(0.0);
            distance[i * n + j] = value;
            distance[j * n + i] = value;
        }
    }
    let mut size = vec![1usize; n];
    let mut active = vec![true; n];
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    let mut remaining = n;
    let mut chain: Vec<usize> = Vec::new();
    let mut merges: Vec<(usize, usize, f32)> = Vec::with_capacity(n.saturating_sub(1));
    while remaining > 1 {
        if chain.is_empty() {
            chain.push((0..n).find(|&i| active[i]).expect("an active cluster"));
        }
        let a = *chain.last().expect("chain");
        let previous = if chain.len() >= 2 { Some(chain[chain.len() - 2]) } else { None };
        let mut best = usize::MAX;
        let mut best_distance = f32::INFINITY;
        for k in 0..n {
            if k == a || !active[k] {
                continue;
            }
            let d = distance[a * n + k];
            if d < best_distance || (d == best_distance && Some(k) == previous) {
                best = k;
                best_distance = d;
            }
        }
        if Some(best) == previous {
            chain.pop();
            chain.pop();
            let (keep, gone) = (a.min(best), a.max(best));
            let (sk, sg) = (size[keep] as f32, size[gone] as f32);
            for k in 0..n {
                if !active[k] || k == keep || k == gone {
                    continue;
                }
                let value = (sk * distance[keep * n + k] + sg * distance[gone * n + k]) / (sk + sg);
                distance[keep * n + k] = value;
                distance[k * n + keep] = value;
            }
            size[keep] += size[gone];
            active[gone] = false;
            merges.push((keep, gone, best_distance));
            remaining -= 1;
        } else {
            chain.push(best);
        }
    }
    for (keep, gone, height) in merges {
        if height <= distance_threshold {
            let (rk, rg) = (find(&mut parent, keep), find(&mut parent, gone));
            parent[rg] = rk;
        }
    }
    let mut labels = vec![usize::MAX; n];
    let mut names: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    for i in 0..n {
        let root = find(&mut parent, i);
        let next = names.len();
        labels[i] = *names.entry(root).or_insert(next);
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(values: &[f32]) -> Vec<f32> {
        normalized(values.to_vec()).unwrap()
    }

    #[test]
    fn clusters_follow_the_threshold() {
        let vectors = vec![unit(&[1.0, 0.0, 0.0]), unit(&[0.95, 0.05, 0.0]), unit(&[0.0, 1.0, 0.0]), unit(&[0.02, 0.97, 0.0]), unit(&[0.0, 0.0, 1.0])];
        assert_eq!(cluster(&vectors, 0.2), vec![0, 0, 1, 1, 2]);
        assert_eq!(cluster(&vectors, 1.5), vec![0, 0, 0, 0, 0]);
        assert_eq!(cluster(&vectors, 0.0001), vec![0, 1, 2, 3, 4]);
        assert!(cluster(&[], 0.5).is_empty());
    }

    #[test]
    fn average_linkage_does_not_chain_distant_vectors() {
        // a-b and b-c are close, a-c far: with average linkage the three join only if the mean distance is small.
        let a = unit(&[1.0, 0.0]);
        let b = unit(&[0.8, 0.6]);
        let c = unit(&[0.28, 0.96]);
        let labels = cluster(&[a, b, c], 0.25);
        assert_eq!(labels[0] == labels[2], false);
    }

    #[test]
    fn invalid_vectors_are_rejected() {
        assert!(normalized(vec![0.0, 0.0]).is_none());
        assert!(normalized(vec![f32::NAN, 1.0]).is_none());
        assert_eq!(mean_vector(&[&[1.0, 0.0][..], &[0.0, 1.0][..]]).unwrap().len(), 2);
    }
}
