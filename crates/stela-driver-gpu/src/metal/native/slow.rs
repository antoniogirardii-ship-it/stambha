//! The slowest pipeline compiles of this boot, named by the functions they
//! were made of, for the log: `GPU SLOW PIPELINE ms=… <label>` as each one
//! passes [`SLOW_NS`], and `GPU SLOW TOP` with the slowest when the ranking
//! changed since the last report.

use alloc::{format, string::String, vec::Vec};

/// A compile at least this long (100 ms) is a slow one.
pub(super) const SLOW_NS: u64 = 100_000_000;
/// How many the ranking keeps.
const TOP: usize = 10;
/// Slow compiles logged one by one each boot; past it only the ranking.
const LINES_PER_BOOT: u32 = 200;
/// A label longer than this is cut, as mangled names can run long.
const LABEL_BYTES: usize = 200;

#[derive(Default)]
pub(super) struct Slow {
    /// What the pipelines being created now are made of.
    label: Option<String>,
    /// The slowest compile of each label, slowest first.
    top: Vec<(u64, String)>,
    /// Lines not yet reported.
    lines: Vec<String>,
    logged: u32,
    count: u64,
    total_ns: u64,
    changed: bool,
}

impl Slow {
    pub(super) fn set_label(&mut self, label: Option<String>) {
        self.label = label.map(cut);
    }

    /// The label of the pipelines being created now.
    pub(super) fn label(&self) -> Option<String> {
        self.label.clone()
    }

    /// A compile of `ns` of the pipeline `label` names (the current one
    /// when `None`).
    pub(super) fn note(&mut self, ns: u64, label: Option<&str>) {
        if ns < SLOW_NS {
            return;
        }
        let label = label.or(self.label.as_deref()).unwrap_or("?");
        let label = String::from(label);
        self.count += 1;
        self.total_ns = self.total_ns.saturating_add(ns);
        if self.logged < LINES_PER_BOOT {
            self.logged += 1;
            self.lines
                .push(format!("GPU SLOW PIPELINE ms={} {label}", ns / 1_000_000));
        }
        match self.top.iter_mut().find(|(_, kept)| *kept == label) {
            Some(kept) if ns > kept.0 => {
                kept.0 = ns;
                self.changed = true;
            }
            Some(_) => {}
            None => {
                self.changed |= self.top.len() < TOP || self.top.iter().any(|kept| ns > kept.0);
                self.top.push((ns, label));
            }
        }
        self.top.sort_by_key(|kept| core::cmp::Reverse(kept.0));
        self.top.truncate(TOP);
    }

    /// The lines since the last report, joined, if any.
    pub(super) fn report(&mut self) -> Option<String> {
        let mut out = core::mem::take(&mut self.lines);
        if self.changed {
            self.changed = false;
            let mut line = format!(
                "GPU SLOW TOP count={} total_ms={}",
                self.count,
                self.total_ns / 1_000_000
            );
            for (rank, (ns, label)) in self.top.iter().enumerate() {
                line.push_str(&format!(" | {}. {}ms {label}", rank + 1, ns / 1_000_000));
            }
            out.push(line);
        }
        (!out.is_empty()).then(|| out.join("\n"))
    }
}

fn cut(mut label: String) -> String {
    if label.len() > LABEL_BYTES {
        let mut end = LABEL_BYTES;
        while !label.is_char_boundary(end) {
            end -= 1;
        }
        label.truncate(end);
        label.push('…');
    }
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_compiles_are_not_ranked() {
        let mut slow = Slow::default();
        slow.note(SLOW_NS - 1, Some("render vertex=a fragment=b"));
        assert_eq!(slow.report(), None);
    }

    #[test]
    fn slow_compiles_are_logged_and_ranked_slowest_first() {
        let mut slow = Slow::default();
        slow.set_label(Some(String::from("render vertex=a fragment=b")));
        slow.note(150_000_000, None);
        slow.note(400_000_000, Some("compute kernel=k"));
        let report = slow.report().unwrap();
        let lines: Vec<&str> = report.lines().collect();
        assert_eq!(
            lines[0],
            "GPU SLOW PIPELINE ms=150 render vertex=a fragment=b"
        );
        assert_eq!(lines[1], "GPU SLOW PIPELINE ms=400 compute kernel=k");
        assert_eq!(
            lines[2],
            "GPU SLOW TOP count=2 total_ms=550 | 1. 400ms compute kernel=k | 2. 150ms render vertex=a fragment=b"
        );
        // Nothing new, nothing to say.
        assert_eq!(slow.report(), None);
    }

    #[test]
    fn a_label_keeps_its_slowest_compile_once() {
        let mut slow = Slow::default();
        slow.note(200_000_000, Some("x"));
        slow.note(300_000_000, Some("x"));
        slow.note(250_000_000, Some("x"));
        let report = slow.report().unwrap();
        assert!(report.ends_with("count=3 total_ms=750 | 1. 300ms x"));
    }

    #[test]
    fn the_ranking_keeps_the_slowest_ten() {
        let mut slow = Slow::default();
        for i in 0..15u64 {
            slow.note(SLOW_NS + i * 1_000_000, Some(&format!("p{i}")));
        }
        let report = slow.report().unwrap();
        let top = report.lines().last().unwrap();
        assert!(top.contains("1. 114ms p14"));
        assert!(top.contains("10. 105ms p5"));
        assert!(!top.contains("p4"));
    }

    #[test]
    fn long_labels_are_cut() {
        let mut slow = Slow::default();
        slow.set_label(Some("é".repeat(300)));
        assert!(slow.label().unwrap().len() <= LABEL_BYTES + '…'.len_utf8());
    }
}
