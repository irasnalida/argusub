//! Side interval index over subtitle cues.
//!
//! Keeps `Editor::cues` in exact file order while answering point-in-time
//! queries in `O(log N + k)` time even when events are unsorted or overlap
//! (for example, songs/signs grouped at the end of an ASS `[Events]` block or
//! episode-long overlays).

use crate::subtitles::Cue;

/// Playhead interval `[lo, hi)` across which the set of displayed cues
/// (`start_ms <= ms && ms <= end_ms`) across the document does not change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::editor) struct DisplayWindow {
    pub lo: u64,
    pub hi: Option<u64>,
}

impl DisplayWindow {
    pub const fn always() -> Self {
        Self { lo: 0, hi: None }
    }

    pub fn contains(self, ms: u64) -> bool {
        ms >= self.lo && self.hi.is_none_or(|hi| ms < hi)
    }
}

#[derive(Clone, Copy, Debug)]
struct TimedSpan {
    start_ms: u64,
    end_ms: u64,
    cue_index: usize,
}

/// Immutable interval index over a snapshot of `Vec<Cue>`.
///
/// Spans are sorted by `(start_ms, cue_index)` and backed by an iterative
/// bottom-up segment tree storing the maximum `end_ms` per subtree. Sorted
/// `starts` and `ends` arrays answer global display-window boundary queries
/// in `O(log N)` time.
#[derive(Clone, Debug, Default)]
pub(in crate::editor) struct CueTimeIndex {
    spans: Vec<TimedSpan>,
    /// Power-of-two leaf capacity; `max_end` has length `2 * cap` when non-empty.
    cap: usize,
    max_end: Vec<u64>,
    starts: Vec<u64>,
    ends: Vec<u64>,
}

impl CueTimeIndex {
    /// Builds an index for `cues` without reordering `cues` itself.
    pub fn build(cues: &[Cue]) -> Self {
        let n = cues.len();
        if n == 0 {
            return Self::default();
        }
        let mut spans: Vec<TimedSpan> = cues
            .iter()
            .enumerate()
            .map(|(cue_index, cue)| TimedSpan {
                start_ms: cue.start_ms,
                end_ms: cue.end_ms,
                cue_index,
            })
            .collect();
        spans.sort_unstable_by_key(|span| (span.start_ms, span.cue_index));

        let cap = n.next_power_of_two();
        let mut max_end = vec![0u64; cap * 2];
        let mut starts = Vec::with_capacity(n);
        let mut ends = Vec::with_capacity(n);
        for (i, span) in spans.iter().enumerate() {
            max_end[cap + i] = span.end_ms;
            if span.start_ms <= span.end_ms {
                starts.push(span.start_ms);
                ends.push(span.end_ms);
            }
        }
        ends.sort_unstable();
        for node in (1..cap).rev() {
            max_end[node] = max_end[node * 2].max(max_end[node * 2 + 1]);
        }

        Self {
            spans,
            cap,
            max_end,
            starts,
            ends,
        }
    }

    /// Visits every cue index active at `ms`, returning how many probes/nodes
    /// were inspected for benchmark accounting.
    fn visit_at(&self, ms: u64, inclusive_end: bool, mut visit: impl FnMut(usize)) -> u64 {
        if self.spans.is_empty() {
            return 0;
        }
        let mut scanned = 0u64;
        let upper = self.spans.partition_point(|span| {
            scanned += 1;
            span.start_ms <= ms
        });
        if upper == 0 {
            return scanned;
        }

        // Iterative DFS bounded by tree height + 1 (<= 65 for 64-bit `usize`).
        let mut stack = [(0usize, 0usize, 0usize); 128];
        let mut sp = 1usize;
        stack[0] = (1, 0, self.cap);

        while sp > 0 {
            sp -= 1;
            let (node, left, right) = stack[sp];
            scanned += 1;

            if left >= upper {
                continue;
            }
            let node_max = self.max_end[node];
            let can_match = if inclusive_end {
                node_max >= ms
            } else {
                node_max > ms
            };
            if !can_match {
                continue;
            }

            if node >= self.cap {
                let idx = node - self.cap;
                let span = self.spans[idx];
                let end_ok = if inclusive_end {
                    ms <= span.end_ms
                } else {
                    ms < span.end_ms
                };
                if span.start_ms <= ms && end_ok {
                    visit(span.cue_index);
                }
            } else {
                let mid = (left + right) / 2;
                if mid < upper {
                    stack[sp] = (node * 2 + 1, mid, right);
                    sp += 1;
                }
                stack[sp] = (node * 2, left, mid);
                sp += 1;
            }
        }

        scanned
    }

    /// First cue index in document order containing `ms` (end-exclusive).
    pub fn first_at(&self, ms: u64) -> (Option<usize>, u64) {
        let mut best: Option<usize> = None;
        let scanned = self.visit_at(ms, false, |cue_index| {
            best = Some(best.map_or(cue_index, |prev| prev.min(cue_index)));
        });
        (best, scanned)
    }

    /// All cue indices active at `ms`, sorted in document order.
    pub fn collect_at(&self, ms: u64, inclusive_end: bool, out: &mut Vec<usize>) -> u64 {
        out.clear();
        let scanned = self.visit_at(ms, inclusive_end, |cue_index| {
            out.push(cue_index);
        });
        if out.len() > 1 {
            out.sort_unstable();
        }
        scanned
    }

    /// Maximal `[lo, hi)` playhead window around `ms` across which the set of
    /// displayed cues (`start_ms <= t && t <= end_ms`) across the whole
    /// document remains identical.
    pub fn display_window_at(&self, ms: u64) -> (DisplayWindow, u64) {
        if self.starts.is_empty() {
            return (DisplayWindow::always(), 0);
        }
        let mut scanned = 0u64;
        let mut lo = 0u64;
        let mut hi: Option<u64> = None;

        let s_idx = self.starts.partition_point(|&start| {
            scanned += 1;
            start <= ms
        });
        if s_idx > 0 {
            lo = lo.max(self.starts[s_idx - 1]);
        }
        if s_idx < self.starts.len() {
            hi = Some(self.starts[s_idx]);
        }

        let e_idx = self.ends.partition_point(|&end| {
            scanned += 1;
            end < ms
        });
        if e_idx > 0 {
            // `ends[e_idx - 1] < ms`, so `+ 1` is `<= ms` without overflow.
            lo = lo.max(self.ends[e_idx - 1] + 1);
        }
        if e_idx < self.ends.len()
            && let Some(exit_ms) = self.ends[e_idx].checked_add(1)
        {
            hi = Some(hi.map_or(exit_ms, |prev| prev.min(exit_ms)));
        }

        (DisplayWindow { lo, hi }, scanned)
    }
}

/// Lazily rebuilt cache of [`CueTimeIndex`] keyed by `(cue_timing_gen, len)`.
#[derive(Clone, Debug, Default)]
pub(in crate::editor) struct CueTimeIndexCache {
    generation: u64,
    len: usize,
    valid: bool,
    pub index: CueTimeIndex,
}

impl CueTimeIndexCache {
    pub fn ensure(&mut self, cues: &[Cue], generation: u64) -> &CueTimeIndex {
        let len = cues.len();
        if !self.valid || self.generation != generation || self.len != len {
            self.index = CueTimeIndex::build(cues);
            self.generation = generation;
            self.len = len;
            self.valid = true;
        }
        &self.index
    }

    #[cfg(test)]
    pub fn is_valid_for(&self, generation: u64, len: usize) -> bool {
        self.valid && self.generation == generation && self.len == len
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(id: u64, start_ms: u64, end_ms: u64) -> Cue {
        Cue::new(id, start_ms, end_ms, format!("line-{id}"))
    }

    #[test]
    fn handles_empty_and_out_of_order_songs_with_overlaps() {
        let empty = CueTimeIndex::build(&[]);
        assert_eq!(empty.first_at(0).0, None);
        assert_eq!(empty.display_window_at(0).0, DisplayWindow::always());
        let mut out = Vec::new();
        empty.collect_at(0, true, &mut out);
        assert!(out.is_empty());

        // Dialogue in chronological order, plus an episode-wide sign and a
        // mid-episode song stored at the bottom of the file.
        let cues = vec![
            cue(1, 1_000, 3_000),
            cue(2, 4_000, 6_000),
            cue(3, 8_000, 10_000),
            cue(4, 0, 20_000),    // watermark / episode sign at EOF
            cue(5, 4_500, 7_000), // mid-episode song verse placed at EOF
            cue(6, 4_500, 4_500), // zero-duration marker
        ];
        let index = CueTimeIndex::build(&cues);

        // End-exclusive: boundary goes to next cue, zero-duration matches neither.
        assert_eq!(index.first_at(0).0, Some(3));
        assert_eq!(index.first_at(1_500).0, Some(0));
        assert_eq!(index.first_at(4_500).0, Some(1));
        assert_eq!(index.first_at(6_000).0, Some(3));
        assert_eq!(index.first_at(20_000).0, None);

        // Document order preserved in collected results.
        index.collect_at(4_500, false, &mut out);
        assert_eq!(out, vec![1, 3, 4]);

        // End-inclusive includes end_ms boundaries and zero-duration `4500..4500`.
        index.collect_at(4_500, true, &mut out);
        assert_eq!(out, vec![1, 3, 4, 5]);
        index.collect_at(20_000, true, &mut out);
        assert_eq!(out, vec![3]);
    }

    #[test]
    fn matches_linear_scan_across_unsorted_overlapping_inputs() {
        // Deterministic pseudo-random generator for broad edge-case coverage.
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next_u64 = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };

        let mut cues = Vec::with_capacity(120);
        for i in 0..120u64 {
            let start = next_u64() % 2_000;
            let len = next_u64() % 500;
            cues.push(cue(i + 1, start, start + len));
        }

        let index = CueTimeIndex::build(&cues);
        let mut got = Vec::new();

        for ms in (0..=2_500).step_by(17) {
            let expected_first = cues
                .iter()
                .position(|cue| cue.start_ms <= ms && ms < cue.end_ms);
            assert_eq!(index.first_at(ms).0, expected_first, "first_at({ms})");

            let expected_excl: Vec<usize> = cues
                .iter()
                .enumerate()
                .filter(|(_, cue)| cue.start_ms <= ms && ms < cue.end_ms)
                .map(|(i, _)| i)
                .collect();
            index.collect_at(ms, false, &mut got);
            assert_eq!(got, expected_excl, "collect_at({ms}, false)");

            let expected_incl: Vec<usize> = cues
                .iter()
                .enumerate()
                .filter(|(_, cue)| cue.start_ms <= ms && ms <= cue.end_ms)
                .map(|(i, _)| i)
                .collect();
            index.collect_at(ms, true, &mut got);
            assert_eq!(got, expected_incl, "collect_at({ms}, true)");
        }
    }

    #[test]
    fn display_window_tracks_overlaps_and_end_inclusive_exits() {
        // Long background sign `0..10_000`, overlapping dialogue `2_000..4_000`,
        // zero-duration `4_500..4_500`, and inverted `5_000..4_900` (ignored).
        let mut inverted = cue(4, 5_000, 5_000);
        inverted.end_ms = 4_900;
        let cues = vec![
            cue(1, 0, 10_000),
            cue(2, 2_000, 4_000),
            cue(3, 4_500, 4_500),
            inverted,
        ];
        let index = CueTimeIndex::build(&cues);

        assert_eq!(
            index.display_window_at(0).0,
            DisplayWindow {
                lo: 0,
                hi: Some(2_000)
            }
        );
        // Overlapping cue 2 enters at 2000 and stays displayed through 4000 inclusive.
        let w_mid = index.display_window_at(2_000).0;
        assert_eq!(
            w_mid,
            DisplayWindow {
                lo: 2_000,
                hi: Some(4_001)
            }
        );
        assert!(w_mid.contains(4_000));
        assert!(!w_mid.contains(4_001));

        // Zero-duration cue 3 is displayed only at t = 4500.
        assert_eq!(
            index.display_window_at(4_499).0,
            DisplayWindow {
                lo: 4_001,
                hi: Some(4_500)
            }
        );
        assert_eq!(
            index.display_window_at(4_500).0,
            DisplayWindow {
                lo: 4_500,
                hi: Some(4_501)
            }
        );
        assert_eq!(
            index.display_window_at(4_501).0,
            DisplayWindow {
                lo: 4_501,
                hi: Some(10_001)
            }
        );

        // At ms = 10_000 cue 1 is still displayed; at 10_001 it exits cleanly.
        assert_eq!(
            index.display_window_at(10_000).0,
            DisplayWindow {
                lo: 4_501,
                hi: Some(10_001)
            }
        );
        assert_eq!(
            index.display_window_at(10_001).0,
            DisplayWindow {
                lo: 10_001,
                hi: None
            }
        );
    }

    #[test]
    fn cache_reuses_index_until_generation_or_len_changes() {
        let mut cues = vec![cue(1, 0, 1_000), cue(2, 1_000, 2_000)];
        let mut cache = CueTimeIndexCache::default();

        assert!(!cache.is_valid_for(1, 2));
        assert_eq!(cache.ensure(&cues, 1).first_at(1_500).0, Some(1));
        assert!(cache.is_valid_for(1, 2));

        // Text-only edit does not bump generation or length; cache stays valid.
        cues[0].translation = "edited".into();
        assert!(cache.is_valid_for(1, 2));

        // Timing edit bumps generation; cache rebuilds on next query.
        cues[1].start_ms = 5_000;
        cues[1].end_ms = 6_000;
        assert!(!cache.is_valid_for(2, 2));
        assert_eq!(cache.ensure(&cues, 2).first_at(1_500).0, None);
        assert!(cache.is_valid_for(2, 2));
    }
}
