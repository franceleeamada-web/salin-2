//! [Claude] 1.0.1: VoiceID's "Find speakers": who speaks when in a file.
//!
//! Follows the pyannote 3 pipeline as the sherpa-onnx reference implements it
//! (speaker-diarization-onnx.py):
//! 1. The segmentation model (pyannote segmentation 3.0, MIT) looks at 10 s
//!    windows and says, for every 17 ms frame, which of up to three local
//!    speakers is talking (two at once for overlaps).
//! 2. Each local speaker of each window gets a voiceprint (WeSpeaker, the
//!    model VoiceID already uses).
//! 3. The voiceprints are grouped (average-linkage clustering): one group per
//!    voice. A fixed number of speakers stops the grouping at that number.
//! 4. The windows are stitched back together frame by frame, and each
//!    group's frames become pieces with start and end marks.
//!
//! Steps 1 and 2 are slow and run once (analyse). Steps 3 and 4 take a moment,
//! so the grouping settings can be changed and applied straight away.

use crate::voiceprint::{self, VoiceprintModel};
use ort::{session::Session, value::Tensor};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub const RATE: usize = 16_000;
/// Samples per window.
pub const WINDOW: usize = 160_000;
/// Frames per window, frame step and frame length (samples).
pub const FRAMES: usize = 589;
pub const FRAME_STEP: usize = 270;
pub const FRAME_SPAN: usize = 991;
const LOCAL: usize = 3;
const CLASSES: usize = 7;
/// The model's 7 classes: nobody, one of three speakers, or two at once.
const POWERSET: [[u8; LOCAL]; CLASSES] = [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [1, 1, 0], [1, 0, 1], [0, 1, 1]];
const BATCH: usize = 8;
/// More voiceprints than this are grouped from an even sample; the others join
/// the group they are closest to (keeps the grouping quick for long files).
const MAX_CLUSTERED: usize = 3000;
/// At most this many groups (lanes).
pub const MAX_GROUPS: usize = 40;

/// How closely Find speakers looks: the step between 10 s windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanDetail {
    Fast,
    Normal,
    Fine,
}

impl ScanDetail {
    pub fn step_samples(self) -> usize {
        match self {
            ScanDetail::Fast => 5 * RATE,
            ScanDetail::Normal => 5 * RATE / 2,
            ScanDetail::Fine => RATE,
        }
    }
}

/// Time (seconds) of the middle of a frame.
pub fn frame_time(frame: usize) -> f64 {
    (frame * FRAME_STEP) as f64 / RATE as f64 + FRAME_SPAN as f64 / RATE as f64 * 0.5
}

pub struct Segmenter {
    session: Session,
}

impl Segmenter {
    pub fn load(path: &Path) -> Result<Self, String> {
        let mut builder = Session::builder().map_err(|error| format!("could not set up ONNX Runtime: {error}"))?;
        let session = builder.commit_from_file(path).map_err(|error| format!("could not load the speaker-finding model: {error}"))?;
        Ok(Self { session })
    }

    /// For each window (WINDOW samples each), the active local speakers of
    /// each frame.
    fn run(&mut self, windows: &[f32]) -> Result<Vec<[u8; LOCAL]>, String> {
        let count = windows.len() / WINDOW;
        let input = Tensor::from_array(([count, 1_usize, WINDOW], windows.to_vec())).map_err(|error| format!("could not prepare the speaker-finding input: {error}"))?;
        let outputs = self.session.run(ort::inputs![input]).map_err(|error| format!("the speaker-finding model failed: {error}"))?;
        let (_, raw) = outputs[0].try_extract_tensor::<f32>().map_err(|error| format!("could not read the speaker-finding result: {error}"))?;
        if raw.len() != count * FRAMES * CLASSES {
            return Err(format!("the speaker-finding model returned {} numbers instead of {}", raw.len(), count * FRAMES * CLASSES));
        }
        Ok(raw
            .chunks_exact(CLASSES)
            .map(|scores| {
                let best = scores.iter().enumerate().fold(0, |best, (i, s)| if *s > scores[best] { i } else { best });
                POWERSET[best]
            })
            .collect())
    }
}

/// The voiceprint of one local speaker in one window.
#[derive(Clone, Debug)]
pub struct LocalVoice {
    pub window: usize,
    pub speaker: usize,
    pub print: Vec<f32>,
}

/// The slow part of Find speakers, kept so the grouping can be redone.
pub struct Analysis {
    pub step: usize,
    pub windows: usize,
    pub samples: usize,
    /// windows × FRAMES: which local speakers are active.
    pub labels: Vec<[u8; LOCAL]>,
    pub voices: Vec<LocalVoice>,
    /// The grouping tree of the voiceprints (made once).
    pub tree: Tree,
}

impl Analysis {
    fn window_start(&self, window: usize) -> usize {
        window * self.step
    }

    /// First global frame of a window.
    fn window_frame(&self, window: usize) -> usize {
        (window as f64 * self.step as f64 / FRAME_STEP as f64 + 0.5) as usize
    }

    pub fn total_frames(&self) -> usize {
        (self.samples / FRAME_STEP).max(1)
    }
}

/// Runs the segmentation model and makes the voiceprints. progress gets 0..1.
pub fn analyse(samples: &[f32], detail: ScanDetail, segmenter: &mut Segmenter, voiceprints: &mut VoiceprintModel, cancel: &AtomicBool, progress: &mut dyn FnMut(f32)) -> Result<Analysis, String> {
    let step = detail.step_samples();
    let mut windows = if samples.len() >= WINDOW { (samples.len() - WINDOW) / step + 1 } else { 0 };
    // A last, padded window when the file does not end on a window edge.
    if samples.len() < WINDOW || (samples.len() - WINDOW) % step > 0 {
        windows += 1;
    }
    let mut labels = Vec::with_capacity(windows * FRAMES);
    let mut batch = Vec::with_capacity(BATCH * WINDOW);
    for first in (0..windows).step_by(BATCH) {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".to_owned());
        }
        batch.clear();
        let last = (first + BATCH).min(windows);
        for w in first..last {
            let start = w * step;
            let end = (start + WINDOW).min(samples.len());
            batch.extend_from_slice(&samples[start.min(end)..end]);
            batch.resize((w - first + 1) * WINDOW, 0.0);
        }
        labels.extend(segmenter.run(&batch)?);
        progress(0.3 * last as f32 / windows as f32);
    }
    let mut analysis = Analysis { step, windows, samples: samples.len(), labels, voices: Vec::new(), tree: Tree::default() };
    let mut audio = Vec::with_capacity(WINDOW);
    for w in 0..windows {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".to_owned());
        }
        let frames = &analysis.labels[w * FRAMES..(w + 1) * FRAMES];
        let offset = analysis.window_start(w);
        for speaker in 0..LOCAL {
            let active = frames.iter().filter(|f| f[speaker] == 1).count();
            if active < 10 {
                continue;
            }
            // Leave out the frames where someone else talks too, when enough
            // clean speech is left.
            let clean = frames.iter().filter(|f| f[speaker] == 1 && f.iter().map(|v| *v as usize).sum::<usize>() == 1).count();
            let only_clean = clean as f32 * FRAME_STEP as f32 / RATE as f32 >= 1.0;
            audio.clear();
            let mut run_start = None;
            for k in 0..=FRAMES {
                let on = k < FRAMES && frames[k][speaker] == 1 && (!only_clean || frames[k].iter().map(|v| *v as usize).sum::<usize>() == 1);
                match (on, run_start) {
                    (true, None) => run_start = Some(k),
                    (false, Some(s)) => {
                        let from = (offset + s * WINDOW / FRAMES).min(samples.len());
                        let to = (offset + k * WINDOW / FRAMES).min(samples.len());
                        audio.extend_from_slice(&samples[from..to]);
                        run_start = None;
                    }
                    _ => {}
                }
            }
            if voiceprint::seconds(audio.len()) < voiceprint::MIN_SPEECH_SECONDS {
                continue;
            }
            if let Ok(print) = voiceprints.embed(&audio) {
                analysis.voices.push(LocalVoice { window: w, speaker, print });
            }
        }
        progress(0.3 + 0.68 * (w + 1) as f32 / windows as f32);
    }
    let prints: Vec<Vec<f32>> = analysis.voices.iter().map(|v| v.print.clone()).collect();
    analysis.tree = tree(&prints);
    progress(1.0);
    Ok(analysis)
}

/// Average-linkage clustering of unit-length voiceprints on cosine distance
/// (1 - similarity). Stops at a fixed number of groups, or else joins groups
/// while they are closer than threshold. Returns a group number for each
/// voiceprint, numbered in order of first appearance.
#[cfg(test)]
pub fn cluster(prints: &[Vec<f32>], fixed: Option<usize>, threshold: f32) -> Vec<usize> {
    cut(&tree(prints), prints, fixed, threshold)
}

/// Every merge of the grouping, closest first. Making it is the slow part of
/// grouping; cutting it at a number of groups or a distance is quick.
#[derive(Clone, Debug, Default)]
pub struct Tree {
    /// The voiceprints the tree was made from (an even sample of long files).
    picked: Option<Vec<usize>>,
    merges: Vec<(usize, usize, f32)>,
}

pub fn tree(prints: &[Vec<f32>]) -> Tree {
    let n = prints.len();
    if n > MAX_CLUSTERED {
        let stride = n as f64 / MAX_CLUSTERED as f64;
        let picked: Vec<usize> = (0..MAX_CLUSTERED).map(|i| ((i as f64 * stride) as usize).min(n - 1)).collect();
        let sample: Vec<Vec<f32>> = picked.iter().map(|i| prints[*i].clone()).collect();
        return Tree { merges: merges(&sample), picked: Some(picked) };
    }
    Tree { picked: None, merges: merges(prints) }
}

/// Cuts the tree: a group number for each voiceprint.
pub fn cut(tree: &Tree, prints: &[Vec<f32>], fixed: Option<usize>, threshold: f32) -> Vec<usize> {
    let n = prints.len();
    if n == 0 {
        return Vec::new();
    }
    if let Some(picked) = &tree.picked {
        // Group the sample, then give each voiceprint the nearest group.
        let sample: Vec<Vec<f32>> = picked.iter().map(|i| prints[*i].clone()).collect();
        let inner = Tree { picked: None, merges: tree.merges.clone() };
        let labels = cut(&inner, &sample, fixed, threshold);
        let groups = labels.iter().copied().max().map_or(0, |m| m + 1);
        let mut sums = vec![vec![0.0_f32; prints[0].len()]; groups];
        for (index, label) in labels.iter().enumerate() {
            for (s, v) in sums[*label].iter_mut().zip(&sample[index]) {
                *s += v;
            }
        }
        let centroids: Vec<Vec<f32>> = sums.into_iter().map(|s| voiceprint::normalized(s).unwrap_or_default()).collect();
        let assigned: Vec<usize> = prints
            .iter()
            .map(|p| centroids.iter().enumerate().map(|(g, c)| (g, voiceprint::similarity(p, c))).fold((0, f32::MIN), |b, x| if x.1 > b.1 { x } else { b }).0)
            .collect();
        return renumber(&assigned);
    }
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    let mut groups = n;
    for (a, b, d) in &tree.merges {
        let stop = match fixed {
            Some(k) => groups <= k.max(1),
            None => *d > threshold,
        };
        if stop {
            break;
        }
        let (ra, rb) = (find(&mut parent, *a), find(&mut parent, *b));
        if ra != rb {
            parent[rb] = ra;
            groups -= 1;
        }
    }
    let roots: Vec<usize> = (0..n).map(|i| find(&mut parent, i)).collect();
    renumber(&roots)
}

/// Average-linkage merges of unit voiceprints, sorted by distance.
fn merges(prints: &[Vec<f32>]) -> Vec<(usize, usize, f32)> {
    let n = prints.len();
    if n < 2 {
        return Vec::new();
    }
    // Condensed distance matrix.
    let index = |i: usize, j: usize| -> usize {
        let (a, b) = if i < j { (i, j) } else { (j, i) };
        a * n - a * (a + 1) / 2 + (b - a - 1)
    };
    let mut distance = vec![0.0_f32; n * (n - 1) / 2];
    for i in 0..n {
        for j in i + 1..n {
            distance[index(i, j)] = 1.0 - voiceprint::similarity(&prints[i], &prints[j]);
        }
    }
    // Nearest-neighbour chain: every merge of the full tree, then replayed in
    // order of distance.
    let mut size = vec![1_usize; n];
    let mut active = vec![true; n];
    let mut merges: Vec<(usize, usize, f32)> = Vec::with_capacity(n.saturating_sub(1));
    let mut chain: Vec<usize> = Vec::new();
    let mut remaining = n;
    while remaining > 1 {
        if chain.is_empty() {
            chain.push(active.iter().position(|a| *a).expect("an active group remains"));
        }
        loop {
            let a = *chain.last().expect("chain has a group");
            let previous = if chain.len() >= 2 { Some(chain[chain.len() - 2]) } else { None };
            let mut best = previous.unwrap_or(usize::MAX);
            let mut best_d = previous.map(|p| distance[index(a, p)]).unwrap_or(f32::INFINITY);
            for k in 0..n {
                if k != a && active[k] {
                    let d = distance[index(a, k)];
                    if d < best_d {
                        best_d = d;
                        best = k;
                    }
                }
            }
            if Some(best) == previous {
                chain.pop();
                chain.pop();
                // Merge best into a (Lance-Williams update for average linkage).
                let (sa, sb) = (size[a] as f32, size[best] as f32);
                for k in 0..n {
                    if k != a && k != best && active[k] {
                        let merged = (sa * distance[index(a, k)] + sb * distance[index(best, k)]) / (sa + sb);
                        distance[index(a, k)] = merged;
                    }
                }
                active[best] = false;
                size[a] += size[best];
                merges.push((a, best, best_d));
                remaining -= 1;
                break;
            }
            chain.push(best);
        }
    }
    merges.sort_by(|x, y| x.2.total_cmp(&y.2));
    merges
}

fn renumber(labels: &[usize]) -> Vec<usize> {
    let mut map = std::collections::HashMap::new();
    labels
        .iter()
        .map(|label| {
            let next = map.len();
            *map.entry(*label).or_insert(next)
        })
        .collect()
}

/// How the grouping and the pieces are made from an analysis.
#[derive(Clone, Debug, PartialEq)]
pub struct Grouping {
    /// None: as many groups as there are voices.
    pub speakers: Option<usize>,
    /// Cosine distance under which voiceprints count as one voice.
    pub threshold: f32,
    /// Pieces shorter than this (seconds) are dropped.
    pub shortest: f32,
    /// Silences shorter than this inside one person's speech are filled.
    pub gap: f32,
    /// Seconds added before and after each piece.
    pub padding: f32,
    /// Groups with less speech than this (seconds) go to Unsorted.
    pub smallest_group: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FoundPiece {
    pub start: f64,
    pub end: f64,
    /// None: Unsorted.
    pub group: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct FoundGroup {
    /// The group's voice: the average of its voiceprints.
    pub centroid: Vec<f32>,
    pub speech: f32,
}

#[derive(Clone, Debug)]
pub struct Found {
    pub groups: Vec<FoundGroup>,
    pub pieces: Vec<FoundPiece>,
    /// Where two or more people talk at once.
    pub overlaps: Vec<(f64, f64)>,
}

/// Steps 3 and 4: groups the voiceprints and makes the pieces.
pub fn group(analysis: &Analysis, settings: &Grouping) -> Found {
    let prints: Vec<Vec<f32>> = analysis.voices.iter().map(|v| v.print.clone()).collect();
    let mut labels = cut(&analysis.tree, &prints, settings.speakers, settings.threshold);
    let mut count = labels.iter().copied().max().map_or(0, |m| m + 1);
    if count > MAX_GROUPS {
        // Far too many voices: stop the grouping at MAX_GROUPS.
        labels = cut(&analysis.tree, &prints, Some(MAX_GROUPS), settings.threshold);
        count = labels.iter().copied().max().map_or(0, |m| m + 1);
    }
    let total = analysis.total_frames();
    let mut votes = vec![0.0_f32; total * count.max(1)];
    let mut speakers = vec![0.0_f32; total];
    let mut covered = vec![0.0_f32; total];
    let mut assignment = vec![[usize::MAX; LOCAL]; analysis.windows];
    for (voice, label) in analysis.voices.iter().zip(&labels) {
        assignment[voice.window][voice.speaker] = *label;
    }
    for w in 0..analysis.windows {
        let first = analysis.window_frame(w);
        for k in 0..FRAMES {
            let frame = first + k;
            if frame >= total {
                break;
            }
            let row = analysis.labels[w * FRAMES + k];
            speakers[frame] += row.iter().map(|v| *v as f32).sum::<f32>();
            covered[frame] += 1.0;
            for (s, on) in row.iter().enumerate() {
                let g = assignment[w][s];
                if *on == 1 && g != usize::MAX {
                    votes[frame * count + g] += 1.0;
                }
            }
        }
    }
    // Each frame: as many people as the windows saw on average, the ones with
    // the most votes.
    let mut active = vec![0_u64; total];
    let mut order: Vec<usize> = (0..count).collect();
    for frame in 0..total {
        let people = (speakers[frame] / covered[frame].max(1.0e-6) + 0.5) as usize;
        if people == 0 || count == 0 {
            continue;
        }
        let row = &votes[frame * count..(frame + 1) * count];
        order.sort_by(|a, b| row[*b].total_cmp(&row[*a]));
        for g in order.iter().take(people.min(count)) {
            if row[*g] > 0.0 {
                active[frame] |= 1 << g;
            }
        }
    }
    // Overlaps, before any filling or padding.
    let mut overlaps = Vec::new();
    let mut start = None;
    for frame in 0..=total {
        let both = frame < total && active[frame].count_ones() >= 2;
        match (both, start) {
            (true, None) => start = Some(frame),
            (false, Some(s)) => {
                overlaps.push((frame_time(s) - FRAME_STEP as f64 / RATE as f64 * 0.5, frame_time(frame) - FRAME_STEP as f64 / RATE as f64 * 0.5));
                start = None;
            }
            _ => {}
        }
    }
    let duration = analysis.samples as f64 / RATE as f64;
    let half = FRAME_STEP as f64 / RATE as f64 * 0.5;
    let mut groups = Vec::with_capacity(count);
    let mut pieces = Vec::new();
    for g in 0..count {
        let mut segments: Vec<(f64, f64)> = Vec::new();
        let mut start = None;
        for frame in 0..=total {
            let on = frame < total && active[frame] & (1 << g) != 0;
            match (on, start) {
                (true, None) => start = Some(frame),
                (false, Some(s)) => {
                    segments.push((frame_time(s) - half, frame_time(frame) - half));
                    start = None;
                }
                _ => {}
            }
        }
        // Fill short silences, then drop very short pieces.
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for segment in segments {
            match merged.last_mut() {
                Some(last) if segment.0 - last.1 < settings.gap as f64 => last.1 = segment.1,
                _ => merged.push(segment),
            }
        }
        merged.retain(|(s, e)| e - s >= settings.shortest as f64);
        let speech: f64 = merged.iter().map(|(s, e)| e - s).sum();
        let mut sum = vec![0.0_f32; voiceprint::EMBEDDING_SIZE];
        for (voice, label) in analysis.voices.iter().zip(&labels) {
            if *label == g {
                for (total, v) in sum.iter_mut().zip(&voice.print) {
                    *total += v;
                }
            }
        }
        groups.push(FoundGroup { centroid: voiceprint::normalized(sum).unwrap_or_default(), speech: speech as f32 });
        for (s, e) in merged {
            pieces.push(FoundPiece { start: (s - settings.padding as f64).max(0.0), end: (e + settings.padding as f64).min(duration), group: Some(g) });
        }
    }
    // Small groups go to Unsorted; the rest are renumbered by first speech.
    let small: Vec<bool> = groups.iter().map(|g| g.speech < settings.smallest_group || g.centroid.is_empty()).collect();
    for piece in &mut pieces {
        if let Some(g) = piece.group {
            if small[g] {
                piece.group = None;
            }
        }
    }
    pieces.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut map = vec![usize::MAX; groups.len()];
    let mut kept = Vec::new();
    for piece in &mut pieces {
        if let Some(g) = piece.group {
            if map[g] == usize::MAX {
                map[g] = kept.len();
                kept.push(groups[g].clone());
            }
            piece.group = Some(map[g]);
        }
    }
    Found { groups: kept, pieces, overlaps }
}

/// The parts of start..end that are not inside an overlap.
pub fn without_overlaps(start: f64, end: f64, overlaps: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut parts = vec![(start, end)];
    for (os, oe) in overlaps {
        if *oe <= start || *os >= end {
            continue;
        }
        let mut next = Vec::with_capacity(parts.len() + 1);
        for (s, e) in parts {
            if *oe <= s || *os >= e {
                next.push((s, e));
                continue;
            }
            if *os > s {
                next.push((s, *os));
            }
            if *oe < e {
                next.push((*oe, e));
            }
        }
        parts = next;
    }
    parts.retain(|(s, e)| e - s > 0.01);
    parts
}

/// Two numbers for each voiceprint, placing alike voices close together: the
/// two strongest directions of the voiceprints (principal components).
pub fn map_points(prints: &[Vec<f32>]) -> Vec<[f32; 2]> {
    let n = prints.len();
    if n == 0 {
        return Vec::new();
    }
    let dim = prints[0].len();
    let mut mean = vec![0.0_f32; dim];
    for p in prints {
        for (m, v) in mean.iter_mut().zip(p) {
            *m += v / n as f32;
        }
    }
    let centred: Vec<Vec<f32>> = prints.iter().map(|p| p.iter().zip(&mean).map(|(v, m)| v - m).collect()).collect();
    let mut axes: Vec<Vec<f32>> = Vec::new();
    for axis in 0..2 {
        // Power iteration on the covariance, without forming it.
        let mut v: Vec<f32> = (0..dim).map(|i| (((i * 7 + axis * 13) % 17) as f32 - 8.0) / 8.0).collect();
        for _ in 0..60 {
            let mut next = vec![0.0_f32; dim];
            for c in &centred {
                let dot: f32 = c.iter().zip(&v).map(|(a, b)| a * b).sum();
                for (n, x) in next.iter_mut().zip(c) {
                    *n += dot * x;
                }
            }
            for previous in &axes {
                let dot: f32 = next.iter().zip(previous).map(|(a, b)| a * b).sum();
                for (n, p) in next.iter_mut().zip(previous) {
                    *n -= dot * p;
                }
            }
            match voiceprint::normalized(next) {
                Some(unit) => v = unit,
                None => break,
            }
        }
        axes.push(v);
    }
    centred.iter().map(|c| [c.iter().zip(&axes[0]).map(|(a, b)| a * b).sum(), c.iter().zip(&axes[1]).map(|(a, b)| a * b).sum()]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(direction: usize, noise: f32, seed: usize) -> Vec<f32> {
        let mut v = vec![0.0_f32; voiceprint::EMBEDDING_SIZE];
        v[direction] = 1.0;
        for (i, x) in v.iter_mut().enumerate() {
            *x += noise * ((((i + 1) * (seed + 3) * 2654435761) % 1000) as f32 / 1000.0 - 0.5);
        }
        voiceprint::normalized(v).unwrap()
    }

    #[test]
    fn clustering_finds_the_voices() {
        let prints: Vec<Vec<f32>> = (0..30).map(|i| unit(i % 3, 0.06, i)).collect();
        let labels = cluster(&prints, None, 0.7);
        assert_eq!(labels.iter().max(), Some(&2));
        for i in 0..30 {
            assert_eq!(labels[i], labels[i % 3], "voiceprint {i}");
        }
        let two = cluster(&prints, Some(2), 0.7);
        assert_eq!(two.iter().max(), Some(&1));
        let strict = cluster(&prints, None, 0.01);
        assert!(strict.iter().max().unwrap() > &2);
    }

    #[test]
    fn big_sets_are_grouped_from_a_sample() {
        let prints: Vec<Vec<f32>> = (0..(MAX_CLUSTERED + 500)).map(|i| unit(i % 2, 0.2, i)).collect();
        let labels = cluster(&prints, None, 0.7);
        assert_eq!(labels.iter().max(), Some(&1));
        assert!(labels.iter().enumerate().all(|(i, l)| *l == labels[i % 2]));
    }

    fn fake_analysis() -> Analysis {
        // Two 10 s windows, 5 s apart: speaker 0 talks 0–4 s, speaker 1
        // 6–12 s, both at 3–4 s.
        let step = 5 * RATE;
        let windows = 2;
        let samples = 15 * RATE;
        let mut labels = vec![[0_u8; LOCAL]; windows * FRAMES];
        for w in 0..windows {
            for k in 0..FRAMES {
                let t = (w * step) as f64 / RATE as f64 + frame_time(k);
                let row = &mut labels[w * FRAMES + k];
                if t < 4.0 {
                    row[0] = 1;
                }
                if (6.0..12.0).contains(&t) || (3.0..4.0).contains(&t) {
                    row[1] = 1;
                }
            }
        }
        let voices = vec![
            LocalVoice { window: 0, speaker: 0, print: unit(0, 0.1, 1) },
            LocalVoice { window: 0, speaker: 1, print: unit(1, 0.1, 2) },
            LocalVoice { window: 1, speaker: 1, print: unit(1, 0.1, 3) },
        ];
        let prints: Vec<Vec<f32>> = voices.iter().map(|v| v.print.clone()).collect();
        Analysis { step, windows, samples, labels, tree: tree(&prints), voices }
    }

    fn settings() -> Grouping {
        Grouping { speakers: None, threshold: 0.7, shortest: 0.3, gap: 0.5, padding: 0.0, smallest_group: 0.5 }
    }

    #[test]
    fn pieces_have_start_and_end_marks() {
        let found = group(&fake_analysis(), &settings());
        assert_eq!(found.groups.len(), 2);
        let a: Vec<&FoundPiece> = found.pieces.iter().filter(|p| p.group == Some(0)).collect();
        let b: Vec<&FoundPiece> = found.pieces.iter().filter(|p| p.group == Some(1)).collect();
        assert_eq!(a.len(), 1);
        assert!((a[0].start - 0.0).abs() < 0.1 && (a[0].end - 4.0).abs() < 0.1, "{:?}", a[0]);
        assert_eq!(b.len(), 2, "{b:?}");
        assert!((b[0].start - 3.0).abs() < 0.1 && (b[0].end - 4.0).abs() < 0.1);
        assert!((b[1].start - 6.0).abs() < 0.1 && (b[1].end - 12.0).abs() < 0.1);
        assert_eq!(found.overlaps.len(), 1);
        assert!((found.overlaps[0].0 - 3.0).abs() < 0.1 && (found.overlaps[0].1 - 4.0).abs() < 0.1);
    }

    #[test]
    fn gap_shortest_padding_and_small_groups() {
        let mut s = settings();
        s.gap = 2.5;
        let found = group(&fake_analysis(), &s);
        let b: Vec<&FoundPiece> = found.pieces.iter().filter(|p| p.group == Some(1)).collect();
        assert_eq!(b.len(), 1, "a 2 s silence is filled");
        s.gap = 0.5;
        s.shortest = 1.5;
        let found = group(&fake_analysis(), &s);
        assert_eq!(found.pieces.iter().filter(|p| p.group == Some(1)).count(), 1, "the 1 s piece is dropped");
        s.shortest = 0.3;
        s.padding = 0.25;
        let found = group(&fake_analysis(), &s);
        let first = &found.pieces[0];
        assert_eq!(first.start, 0.0, "padding stops at the start of the file");
        assert!((first.end - 4.25).abs() < 0.1);
        s.padding = 0.0;
        s.smallest_group = 5.0;
        let found = group(&fake_analysis(), &s);
        assert_eq!(found.groups.len(), 1);
        assert!(found.pieces.iter().any(|p| p.group.is_none()));
        s.smallest_group = 0.5;
        s.speakers = Some(1);
        let found = group(&fake_analysis(), &s);
        assert_eq!(found.groups.len(), 1);
    }

    #[test]
    fn overlaps_are_cut_out() {
        let parts = without_overlaps(0.0, 10.0, &[(2.0, 3.0), (5.0, 6.0), (9.5, 12.0)]);
        assert_eq!(parts, vec![(0.0, 2.0), (3.0, 5.0), (6.0, 9.5)]);
        assert_eq!(without_overlaps(2.0, 3.0, &[(1.0, 4.0)]), Vec::<(f64, f64)>::new());
    }

    fn load_wav(name: &str) -> Vec<f32> {
        let bytes = std::fs::read(std::env::var(name).expect(name)).unwrap();
        let data = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
        bytes[data..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect()
    }

    /// Real-model check: a made-up conversation of two voices (A, B, A, B,
    /// then both at once) gives two groups with the right pieces. Needs
    /// SALIN_SEGMENT_MODEL, SALIN_VOICE_MODEL and four 16 kHz mono WAVs:
    /// SALIN_VOICE_A1, SALIN_VOICE_A2 (same voice), SALIN_VOICE_B,
    /// SALIN_VOICE_B2. Run with -- --ignored --nocapture.
    #[test]
    #[ignore]
    fn finds_two_voices_in_a_conversation() {
        let parts = [load_wav("SALIN_VOICE_A1"), load_wav("SALIN_VOICE_B"), load_wav("SALIN_VOICE_A2"), load_wav("SALIN_VOICE_B2")];
        let pause = vec![0.0_f32; RATE * 6 / 10];
        let mut audio = Vec::new();
        let mut truth = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            let start = audio.len() as f64 / RATE as f64;
            audio.extend_from_slice(part);
            truth.push((start, audio.len() as f64 / RATE as f64, i % 2));
            audio.extend_from_slice(&pause);
        }
        let overlap_start = audio.len() as f64 / RATE as f64;
        let both: Vec<f32> = parts[0].iter().zip(parts[1].iter().chain(std::iter::repeat(&0.0))).map(|(a, b)| 0.7 * (a + b)).collect();
        audio.extend_from_slice(&both);
        audio.extend_from_slice(&pause);
        let mut segmenter = Segmenter::load(Path::new(&std::env::var("SALIN_SEGMENT_MODEL").unwrap())).unwrap();
        let mut voices = VoiceprintModel::load(Path::new(&std::env::var("SALIN_VOICE_MODEL").unwrap())).unwrap();
        for detail in [ScanDetail::Fast, ScanDetail::Normal, ScanDetail::Fine] {
            let started = std::time::Instant::now();
            let analysis = analyse(&audio, detail, &mut segmenter, &mut voices, &AtomicBool::new(false), &mut |_| {}).unwrap();
            let took = started.elapsed();
            let found = group(&analysis, &Grouping { speakers: None, threshold: 0.7, shortest: 0.5, gap: 0.5, padding: 0.0, smallest_group: 2.0 });
            println!("{detail:?}: {:.1} s of sound in {took:?} ({:.3}x real time), {} voiceprints, {} groups", audio.len() as f32 / RATE as f32, took.as_secs_f32() / (audio.len() as f32 / RATE as f32), analysis.voices.len(), found.groups.len());
            for piece in &found.pieces {
                println!("  {:6.2} - {:6.2}  {:?}", piece.start, piece.end, piece.group);
            }
            println!("  truth {truth:?}, overlap from {overlap_start:.2}");
            println!("  overlaps {:?}", found.overlaps);
            if found.groups.len() == 2 {
                println!("  the two voices are {:.0}% alike", voiceprint::similarity(&found.groups[0].centroid, &found.groups[1].centroid) * 100.0);
            }
            assert_eq!(found.groups.len(), 2);
            // Each true turn is mostly covered by one group, alternating.
            let mut owners = Vec::new();
            for (s, e, _) in &truth {
                let mut cover = [0.0_f64; 2];
                for p in &found.pieces {
                    if let Some(g) = p.group {
                        cover[g] += (p.end.min(*e) - p.start.max(*s)).max(0.0);
                    }
                }
                owners.push(if cover[0] >= cover[1] { 0 } else { 1 });
            }
            assert_ne!(owners[0], owners[1]);
            assert_eq!(owners[0], owners[2]);
            assert_eq!(owners[1], owners[3]);
            assert!(found.overlaps.iter().any(|(s, e)| *e > overlap_start && *s < overlap_start + 3.0), "the overlap is found");
        }
    }

    #[test]
    fn map_keeps_voices_apart() {
        let prints: Vec<Vec<f32>> = (0..20).map(|i| unit(i % 2, 0.2, i)).collect();
        let points = map_points(&prints);
        let centre = |g: usize| {
            let members: Vec<&[f32; 2]> = points.iter().enumerate().filter(|(i, _)| i % 2 == g).map(|(_, p)| p).collect();
            [members.iter().map(|p| p[0]).sum::<f32>() / members.len() as f32, members.iter().map(|p| p[1]).sum::<f32>() / members.len() as f32]
        };
        let (a, b) = (centre(0), centre(1));
        let apart = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
        let spread = points.iter().enumerate().map(|(i, p)| {
            let c = if i % 2 == 0 { a } else { b };
            ((p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2)).sqrt()
        }).fold(0.0, f32::max);
        assert!(apart > 2.0 * spread, "apart {apart}, spread {spread}");
    }
}
