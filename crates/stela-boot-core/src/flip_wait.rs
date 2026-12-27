//! When a flip the GPU's display engine answered busy is asked again
//! (`--display-flip-wait`), in counter ticks.

/// The blanks a dated vertical blank still tells the phase of: past them
/// the counter's rate and the monitor's have drifted apart. A still screen
/// reads none for as long as it stays still.
const BLANKS: u64 = 120;

/// The count just past the display's next vertical blank, when a flip it
/// was busy with can be taken: from the last `blank` read while that is
/// recent, else a quarter of a `period` from `now`.
pub fn next_flip(now: u64, period: u64, blank: Option<u64>) -> u64 {
    if period == 0 {
        return now;
    }
    match blank.and_then(|blank| now.checked_sub(blank)) {
        // A sixteenth of a period after the blank, for the flip to land.
        Some(age) if age / period < BLANKS => now + (period - age % period) + period / 16,
        _ => now + period / 4,
    }
}

/// The count a flip is held until after a flush: `held` as it was when the
/// flush asked for none (`answer` is `None`), `next` when the display
/// answered busy, and none once it took the flip.
pub fn held_until(held: u64, answer: Option<bool>, next: u64) -> u64 {
    match answer {
        None => held,
        Some(true) => next,
        Some(false) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_flip_waits_for_the_next_blank() {
        let period = 16_000;
        // A blank 4,000 ticks ago: the next is 12,000 ahead.
        assert_eq!(next_flip(104_000, period, Some(100_000)), 117_000);
        // Several blanks passed since the one read.
        assert_eq!(next_flip(152_000, period, Some(100_000)), 165_000);
        // At a blank, the whole period.
        assert_eq!(next_flip(100_000, period, Some(100_000)), 117_000);
    }

    #[test]
    fn a_blank_too_old_or_missing_or_ahead_tells_nothing() {
        let period = 16_000;
        let now = 100 * period * BLANKS;
        let quarter = now + period / 4;
        assert_eq!(next_flip(now, period, None), quarter);
        assert_eq!(next_flip(now, period, Some(now - period * BLANKS)), quarter);
        assert_eq!(next_flip(now, period, Some(now + 1)), quarter);
        assert_eq!(next_flip(now, 0, Some(1)), now);
    }

    /// A flush made for another reason (a picture to compose, a brightness
    /// change) asks for no flip, and leaves the hold.
    #[test]
    fn a_flush_that_asks_nothing_keeps_the_hold() {
        assert_eq!(held_until(500, None, 900), 500);
        assert_eq!(held_until(500, Some(true), 900), 900);
        assert_eq!(held_until(500, Some(false), 900), 0);
    }
}
