//! Kept code (`--code-keep`): a whole instruction cache invalidation (IC
//! IALLU, IC IALLUIS) keeps the board's compiled blocks and checks a page's
//! against its bytes before any of them runs again, instead of forgetting
//! every block of the board and compiling them all again.
//!
//! **Why.** After an invalidation a PE must fetch what memory holds now. A
//! discard ensures that by making every block unreachable, whether or not
//! its bytes changed, and each PE that applies the posted invalidation does
//! it again. On a boot with 3.9 M blocks installed one guest instruction
//! took all 65 of the board's locks eight times, about 120 ms each, and
//! then 0.8 M blocks were installed again within ten seconds: every PE stood
//! still for 2 to 6.6 seconds.
//!
//! **Stamps.** The board counts its kept invalidations
//! ([`board::Code::kept`]) and each block's record holds the count its bytes
//! are known good for. A block whose stamp is the count now is *current*.
//!
//! - An invalidation advances the count, then empties the block table and
//!   its cells. The index keeps the blocks, none of them current.
//! - The block table takes only current blocks, checked under its lock, so
//!   an entry put in after the table was emptied is of the new count.
//! - A fetch that finds a block that is not current in the index checks its
//!   whole page ([`Machine::check_kept_page`]), under the lock of the page's
//!   shard: a block whose hash its guest bytes still give takes the count
//!   read before the bytes, any other leaves the index as a replaced block
//!   does, its links in and out cut. A chained exit stays in its page, so
//!   the blocks a checked block chains into were checked with it.
//! - An exit is chained only into a block that is current, or of its own
//!   stamp ([`board::Code::chains`]).
//!
//! **Installs under way.** A PE may have read a page before the write and
//! publish the block after the invalidation. A block takes the count its PE
//! last emptied its own caches of guest bytes at (`Machine::code_kept`), read
//! before they were emptied, so such a block is not current and the next
//! fetch of it checks it. A PE catches up with the count at every fetch from
//! the engine, before it reads any byte.
//!
//! **What a block's bytes are.** Its hash covers all it was compiled from: a
//! contiguous source in one page, for tier 2 as for tier 1. An HLE
//! composite's function may run past what its hash covers, so a check never
//! keeps one: its page's next fetch makes it again.
//!
//! **Paired returns.** A paired frame names its continuation by host
//! address and never reaches a fetch: the board's retire epoch advances with
//! the count, and again when each PE applies the invalidation, for frames it
//! pushed between.
//!
//! Shared aliases (`--share-aliases on`) keep the discard: an alias has no
//! stamp apart from its owner's.
use super::{FETCH_PAGE, INSTRUCTION, Machine, board, churn, source_hash};
use crate::machine::{Devices, Host};
use alloc::{sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Whether every board keeps its code, as the boot options say.
static KEEP: AtomicBool = AtomicBool::new(false);

/// Keep code at whole invalidations (`--code-keep`), or discard it.
pub fn set_code_keep(on: bool) {
    KEEP.store(on, Ordering::Relaxed);
}

/// Whether whole invalidations keep the code they find.
pub fn code_keep() -> bool {
    KEEP.load(Ordering::Relaxed)
}

/// What kept invalidations came to on a board.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeepCounts {
    /// Kept invalidations, and the host counter's ticks they took.
    pub invalidations: u64,
    pub ticks: u64,
    /// Pages checked since, the ticks that took, and the blocks the checks
    /// kept and dropped.
    pub pages: u64,
    pub page_ticks: u64,
    pub kept: u64,
    pub dropped: u64,
}

/// [`KeepCounts`], counted by every PE, and a board's own switch.
#[derive(Default)]
pub(super) struct Keep {
    /// Keep on this board alone, for tests.
    #[cfg(test)]
    pub(super) on: AtomicBool,
    invalidations: AtomicU64,
    ticks: AtomicU64,
    pages: AtomicU64,
    page_ticks: AtomicU64,
    kept: AtomicU64,
    dropped: AtomicU64,
}

impl Keep {
    pub(super) fn counts(&self) -> KeepCounts {
        let count = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        KeepCounts {
            invalidations: count(&self.invalidations),
            ticks: count(&self.ticks),
            pages: count(&self.pages),
            page_ticks: count(&self.page_ticks),
            kept: count(&self.kept),
            dropped: count(&self.dropped),
        }
    }

    fn on(&self) -> bool {
        #[cfg(test)]
        if self.on.load(Ordering::Relaxed) {
            return true;
        }
        code_keep()
    }
}

/// The stamp of invalidation count `kept`. It wraps: the invalidation that
/// brings it to zero discards every block, so no two counts' blocks share it.
pub(super) fn stamp(kept: u64) -> u16 {
    kept as u16
}

impl<H: Host, D: Devices> Machine<H, D> {
    /// Whether a whole invalidation keeps the board's code.
    pub(super) fn keeps_code(&self) -> bool {
        self.code.keep.on() && !self.share.on
    }

    /// The one invalidation a mailbox that filled with pages' (IC IVAU)
    /// keeps in their place. Their posters forgot the pages on the board, so
    /// only what this PE published since it last read its mail may still be
    /// of their old bytes ([`Machine::invalidate_posted_code_page`]), of
    /// pages no longer known. A PE that slept while its mailbox filled, the
    /// usual one, published none: its own caches go, and the board's code
    /// stays as it is.
    pub(super) fn keep_posted_code(&mut self) {
        if self.placed {
            self.keep_code();
        } else {
            self.catch_up_kept();
        }
    }

    /// A whole invalidation that keeps the code: no block of the board is
    /// current after it, nor reached without a fetch's check.
    pub(super) fn keep_code(&mut self) {
        let started = self.host.counter();
        self.flush_exits();
        let code = Arc::clone(&self.code);
        let kept = code.kept.fetch_add(1, Ordering::SeqCst) + 1;
        if stamp(kept) == 0 {
            // The stamps start over: no block may keep an older turn's.
            self.forget_shared_code();
        } else {
            code.cache_at(board::LockSite::Discard).targets.clear();
        }
        self.catch_up_kept();
        let ticks = self.host.counter().wrapping_sub(started);
        code.keep.invalidations.fetch_add(1, Ordering::Relaxed);
        code.keep.ticks.fetch_add(ticks, Ordering::Relaxed);
    }

    /// Empty this PE's own caches of guest bytes and of blocks, and take the
    /// board's count of kept invalidations: what it installs from here on
    /// is of bytes read after them.
    pub(super) fn catch_up_kept(&mut self) {
        // Read first: an invalidation that comes after it leaves this PE
        // behind, and what it installs unchecked, never the other way.
        self.code_kept = self.code.kept.load(Ordering::SeqCst);
        self.direct_exit = None;
        self.pages.clear();
        self.code.known_keys.forget_all();
        self.scalable_leaves.clear();
        self.code_generation += 1;
        self.code.blocks.advance_epoch();
    }

    /// Catch up with the board's kept invalidations before a fetch reads
    /// anything, if there was one since.
    pub(super) fn note_kept(&mut self) {
        if self.code.kept.load(Ordering::Acquire) != self.code_kept {
            self.catch_up_kept();
        }
    }

    /// The indexed block at `pc`, `physical` and `variant`, whose bytes a
    /// check found unchanged if an invalidation came since it was last known
    /// good.
    pub(super) fn find_current(
        &mut self,
        pc: u64,
        physical: u64,
        variant: super::VariantId,
    ) -> Option<usize> {
        let found = self.code.find(pc, physical, variant)?;
        if self.code.current(found) {
            return Some(found);
        }
        self.check_kept_page(physical);
        self.code.find(pc, physical, variant)
    }

    /// Check the blocks of the page holding `physical` that are not current
    /// against the page's bytes: those still of them are current from now,
    /// the others leave the index.
    #[cold]
    pub(super) fn check_kept_page(&mut self, physical: u64) {
        const BYTES: usize = FETCH_PAGE as usize;
        let started = self.host.counter();
        let frame = physical & !(FETCH_PAGE - 1);
        let code = Arc::clone(&self.code);
        let mut cache = code.page_at(frame, board::LockSite::Invalidate);
        // Before the bytes: an invalidation meanwhile leaves the blocks not
        // current, and they are checked again.
        let now = stamp(code.kept.load(Ordering::SeqCst));
        let mut bytes = [0; BYTES];
        let readable = self.host.read_ram(frame, &mut bytes);
        // A block's hash is of the bytes its compile admitted.
        for word in bytes.as_chunks_mut::<{ INSTRUCTION as usize }>().0 {
            *word = self.admit(u32::from_le_bytes(*word)).to_le_bytes();
        }
        let page: Vec<usize> = cache.index.page(frame).collect();
        let mut kept = 0;
        let mut gone: Vec<usize> = Vec::new();
        for slot in page {
            let record = code.blocks.record(slot);
            if record.stamp() == now {
                continue;
            }
            let block = &code.blocks[slot];
            let start = (block.physical - frame) as usize;
            let same = readable
                && block.hle.is_none()
                && bytes
                    .get(start..start + block.source_bytes())
                    .is_some_and(|source| source_hash(source) == block.source_hash);
            if same {
                record.restamp(now);
                kept += 1;
            } else {
                gone.push(slot);
            }
        }
        if !gone.is_empty() {
            for &slot in &gone {
                self.note_gone(&mut cache, slot, churn::Gone::Invalidated);
            }
            // They leave the index, so no detach finds them as sources
            // again, and no paired frame may come back into them.
            self.unlink_sources(&gone);
            code.blocks.advance_epoch();
            let mut slots: Vec<u32> = gone.iter().map(|&slot| slot as u32).collect();
            slots.sort_unstable();
            cache
                .index
                .forget_marked(frame, |slot| slots.binary_search(&slot).is_ok());
            self.detach(&mut cache, &slots);
        }
        drop(cache);
        let ticks = self.host.counter().wrapping_sub(started);
        let add = |counter: &AtomicU64, by: u64| counter.fetch_add(by, Ordering::Relaxed);
        add(&code.keep.pages, 1);
        add(&code.keep.page_ticks, ticks);
        add(&code.keep.kept, kept);
        add(&code.keep.dropped, gone.len() as u64);
    }
}
