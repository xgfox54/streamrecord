//! Voice turns from diarization spans and their grouping by voice vectors. Pure functions without file or model
//! access, so the same code runs in the application and in the reference comparison (tools/identify).
use super::voice;

/// One diarization interval: seconds from the start of the recording and the engine's local speaker number.
#[derive(Clone, Copy, Debug)]
pub struct Span {
    pub start: f64,
    pub end: f64,
    pub speaker: u8,
}

/// One stretch of one Nemotron speaker, with the parts no other speaker overlaps.
#[derive(Clone, Debug)]
pub struct Turn {
    pub start: f64,
    pub end: f64,
    pub speaker: u8,
    pub clean: Vec<(f64, f64)>,
    pub clean_seconds: f64,
    pub vector: Option<Vec<f32>>,
    pub group: Option<usize>,
}

/// Joins a speaker's consecutive segments (gaps up to 0.8 s with no other speaker between) into turns and subtracts
/// the time other speakers overlap them.
pub fn build_turns(segments: &[Span]) -> Vec<Turn> {
    let mut sorted: Vec<&Span> = segments.iter().filter(|s| s.end > s.start).collect();
    sorted.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    let mut turns: Vec<Turn> = Vec::new();
    for segment in sorted {
        if let Some(last) = turns.last_mut() {
            if last.speaker == segment.speaker && segment.start - last.end <= 0.8 {
                last.end = last.end.max(segment.end);
                continue;
            }
        }
        turns.push(Turn { start: segment.start, end: segment.end, speaker: segment.speaker, clean: Vec::new(), clean_seconds: 0.0, vector: None, group: None });
    }
    for turn in &mut turns {
        let mut pieces = vec![(turn.start, turn.end)];
        for other in segments.iter().filter(|s| s.speaker != turn.speaker && s.end > turn.start && s.start < turn.end) {
            pieces = pieces
                .into_iter()
                .flat_map(|(a, b)| {
                    let mut out = Vec::new();
                    if other.start > a {
                        out.push((a, other.start.min(b)));
                    }
                    if other.end < b {
                        out.push((other.end.max(a), b));
                    }
                    out
                })
                .filter(|(a, b)| b - a > 0.05)
                .collect();
        }
        turn.clean_seconds = pieces.iter().map(|(a, b)| b - a).sum();
        turn.clean = pieces;
    }
    turns
}

/// Groups with less clean speech than this are joined to the closest larger group when their mean voices are within
/// MINOR_DISTANCE. Without it a three-hour committee meeting ended with 261 groups, most of one or two sentences
/// (2026-12-23 check).
pub const MINOR_SECONDS: f64 = 15.0;
pub const MINOR_DISTANCE: f32 = 0.45;

/// Groups turns by voice. Turns too short for a vector take the group of the nearest described turn of the same
/// Nemotron speaker (within five minutes), then the speaker's most common group. Groups are numbered by first speech.
pub fn assign_groups(turns: &mut [Turn], distance: f32) -> usize {
    assign_groups_with(turns, distance, MINOR_SECONDS, MINOR_DISTANCE)
}

pub fn assign_groups_with(turns: &mut [Turn], distance: f32, minor_seconds: f64, minor_distance: f32) -> usize {
    let described: Vec<usize> = (0..turns.len()).filter(|&i| turns[i].vector.is_some()).collect();
    let vectors: Vec<Vec<f32>> = described.iter().map(|&i| turns[i].vector.clone().expect("described")).collect();
    let mut labels = voice::cluster(&vectors, distance);
    let count = labels.iter().copied().max().map_or(0, |m| m + 1);
    let mut seconds = vec![0f64; count];
    for (&index, &label) in described.iter().zip(labels.iter()) {
        seconds[label] += turns[index].clean_seconds;
    }
    let centroids: Vec<Option<Vec<f32>>> = (0..count)
        .map(|label| {
            let members: Vec<&[f32]> = labels.iter().zip(vectors.iter()).filter(|(l, _)| **l == label).map(|(_, v)| v.as_slice()).collect();
            voice::mean_vector(&members)
        })
        .collect();
    let major: Vec<usize> = (0..count).filter(|&label| seconds[label] >= minor_seconds && centroids[label].is_some()).collect();
    if !major.is_empty() {
        let mut target: Vec<usize> = (0..count).collect();
        for label in (0..count).filter(|label| !major.contains(label)) {
            let Some(centroid) = &centroids[label] else { continue };
            let best = major
                .iter()
                .map(|&m| (m, 1.0 - voice::cosine(centroid, centroids[m].as_ref().expect("major centroid"))))
                .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
            if let Some((m, d)) = best {
                if d <= minor_distance {
                    target[label] = m;
                }
            }
        }
        labels.iter_mut().for_each(|label| *label = target[*label]);
    }
    for (&index, &label) in described.iter().zip(labels.iter()) {
        turns[index].group = Some(label);
    }
    let snapshot: Vec<(f64, u8, Option<usize>)> = turns.iter().map(|t| ((t.start + t.end) / 2.0, t.speaker, t.group)).collect();
    for turn in turns.iter_mut().filter(|t| t.group.is_none()) {
        let middle = (turn.start + turn.end) / 2.0;
        let nearest = snapshot
            .iter()
            .filter(|(at, speaker, group)| *speaker == turn.speaker && group.is_some() && (at - middle).abs() <= 300.0)
            .min_by(|a, b| (a.0 - middle).abs().partial_cmp(&(b.0 - middle).abs()).unwrap_or(std::cmp::Ordering::Equal))
            .and_then(|(_, _, group)| *group);
        turn.group = nearest.or_else(|| {
            let mut counts = std::collections::HashMap::new();
            for (_, speaker, group) in &snapshot {
                if *speaker == turn.speaker {
                    if let Some(group) = group {
                        *counts.entry(*group).or_insert(0usize) += 1;
                    }
                }
            }
            counts.into_iter().max_by_key(|(group, count)| (*count, usize::MAX - group)).map(|(group, _)| group)
        });
    }
    // Renumber by first appearance.
    let mut order: Vec<usize> = Vec::new();
    let mut by_start: Vec<usize> = (0..turns.len()).collect();
    by_start.sort_by(|&a, &b| turns[a].start.partial_cmp(&turns[b].start).unwrap_or(std::cmp::Ordering::Equal));
    for index in by_start {
        if let Some(group) = turns[index].group {
            if !order.contains(&group) {
                order.push(group);
            }
        }
    }
    for turn in turns.iter_mut() {
        turn.group = turn.group.and_then(|g| order.iter().position(|o| *o == g));
    }
    order.len()
}


#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: f64, end: f64, speaker: u8) -> Span {
        Span { start, end, speaker }
    }

    #[test]
    fn turns_join_one_speaker_and_drop_overlapped_time() {
        let turns = build_turns(&[span(0.0, 2.0, 1), span(2.5, 4.0, 1), span(3.5, 6.0, 2), span(6.2, 7.0, 1)]);
        assert_eq!(turns.len(), 3);
        assert_eq!((turns[0].start, turns[0].end, turns[0].speaker), (0.0, 4.0, 1));
        assert_eq!(turns[0].clean, vec![(0.0, 3.5)]);
        assert_eq!(turns[1].clean, vec![(4.0, 6.0)]);
        assert!((turns[2].clean_seconds - 0.8).abs() < 1e-9);
    }

    #[test]
    fn short_turns_follow_their_speakers_described_neighbour() {
        let unit = |v: &[f32]| voice::normalized(v.to_vec());
        let mut turns = build_turns(&[span(0.0, 5.0, 1), span(5.0, 9.0, 2), span(9.0, 9.6, 1), span(10.0, 14.0, 3)]);
        turns[0].vector = unit(&[1.0, 0.0]);
        turns[1].vector = unit(&[0.0, 1.0]);
        turns[3].vector = unit(&[0.99, 0.05]);
        let groups = assign_groups(&mut turns, 0.3);
        assert_eq!(groups, 2);
        assert_eq!(turns.iter().map(|t| t.group).collect::<Vec<_>>(), vec![Some(0), Some(1), Some(0), Some(0)]);
    }
}
