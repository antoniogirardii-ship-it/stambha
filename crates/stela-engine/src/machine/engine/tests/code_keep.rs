//! Kept code (`--code-keep`): what a whole instruction cache invalidation
//! keeps is only ever run after its bytes were checked, on one PE and on
//! PEs that share a board, whatever was being compiled meanwhile.

use super::sharing::Board;
use super::*;

const RET: u32 = 0xd65f_03c0;
const NOP: u32 = 0xd503_201f;
const B8: u32 = 0x1400_0002; // b .+8
const ADD: u32 = 0x9100_0400; // add x0, x0, #1
const IC_IALLU: u32 = 0xd508_751f;

type Pe = Machine<FakeHost, NoDevices>;

fn keep(machine: &Pe) {
    machine.code.keep.on.store(true, Ordering::Relaxed);
}

/// Write `word` at `pc` in `machine`'s RAM, with no maintenance.
fn poke(machine: &mut Pe, pc: u64, word: u32) {
    let at = (pc - machine.host.base) as usize;
    machine.host.ram[at..at + 4].copy_from_slice(&word.to_le_bytes());
}

fn fetch(machine: &mut Pe, pc: u64) -> usize {
    match machine.fetch_block(pc, false) {
        Ok(Fetched::Block(slot)) => slot,
        _ => panic!("a block at {pc:#x}"),
    }
}

/// Block `slot` is of the bytes `machine`'s RAM holds.
fn fresh(machine: &mut Pe, slot: usize) -> bool {
    let block = &machine.code.blocks[slot];
    let (physical, hash) = (block.physical, block.source_hash);
    let mut bytes = vec![0; block.source_bytes()];
    assert!(machine.host.read_ram(physical, &mut bytes));
    for word in bytes.as_chunks_mut::<4>().0 {
        *word = machine.admit(u32::from_le_bytes(*word)).to_le_bytes();
    }
    source_hash(&bytes) == hash
}

/// The in-page blocks `slot` chains into, by its record.
fn chained(machine: &Pe, slot: usize) -> Vec<u64> {
    let record = machine.code.blocks.record(slot);
    let exits = machine.code.blocks[slot].successors.iter().enumerate();
    exits
        .filter(|&(position, _)| record.chained(position))
        .map(|(_, exit)| exit.target.0)
        .collect()
}

#[test]
fn an_invalidation_keeps_the_blocks_whose_bytes_stayed() {
    let mut words = vec![RET; 2 * FETCH_PAGE as usize / 4];
    words[0] = ADD;
    let mut machine = machine(&words);
    keep(&machine);
    let base = machine.cpu.pc;
    let pcs = [base, base + 8, base + FETCH_PAGE];
    let slots = pcs.map(|pc| fetch(&mut machine, pc));
    let compiled = machine.statistics.compiled;
    // The block table reaches them without the index.
    assert!(!machine.code.cache().targets.is_empty());
    poke(&mut machine, base, NOP);
    machine.system_instruction(IC_IALLU).unwrap();
    assert!(machine.code.cache().targets.is_empty());
    assert!(slots.iter().all(|&slot| !machine.code.current(slot)));
    // Unchanged: the same blocks, with nothing compiled.
    assert_eq!(fetch(&mut machine, pcs[2]), slots[2]);
    assert_eq!(fetch(&mut machine, pcs[1]), slots[1]);
    assert_eq!(machine.statistics.compiled, compiled);
    // Changed: another block, of the new bytes.
    let again = fetch(&mut machine, pcs[0]);
    assert_ne!(again, slots[0]);
    assert_eq!(machine.statistics.compiled, compiled + 1);
    assert!(fresh(&mut machine, again));
    let counts = machine.code.keep.counts();
    assert_eq!((counts.invalidations, counts.pages), (1, 2));
    assert_eq!((counts.kept, counts.dropped), (2, 1));
    // Each page is checked once: the table takes its blocks again.
    assert_eq!(fetch(&mut machine, pcs[2]), slots[2]);
    assert_eq!(machine.code.keep.counts().pages, 2);
    assert_eq!(machine.statistics.code_discards.iter().sum::<u64>(), 0);
}

#[test]
fn a_kept_block_chains_no_more_into_one_that_changed() {
    let mut words = vec![RET; FETCH_PAGE as usize / 4];
    words[0] = B8;
    let mut machine = machine(&words);
    keep(&machine);
    let base = machine.cpu.pc;
    let source = fetch(&mut machine, base);
    machine.link(source, base + 8, ExitKind::Direct);
    let target = fetch(&mut machine, base + 8);
    machine.link(source, base + 8, ExitKind::Direct);
    assert_eq!(chained(&machine, source), [base + 8]);
    // Unchanged, the chain stays.
    machine.system_instruction(IC_IALLU).unwrap();
    assert_eq!(fetch(&mut machine, base), source);
    assert_eq!(chained(&machine, source), [base + 8]);
    assert!(machine.code.current(target));
    // The target changed: its chain goes before the source runs.
    poke(&mut machine, base + 8, ADD);
    machine.system_instruction(IC_IALLU).unwrap();
    assert_eq!(fetch(&mut machine, base), source);
    assert!(chained(&machine, source).is_empty());
    let again = fetch(&mut machine, base + 8);
    assert_ne!(again, target);
    assert!(fresh(&mut machine, again));
}

/// A PE compiled a block of the old bytes, and publishes it after another
/// PE's invalidation: the first fetch of it, by either, checks it.
#[test]
fn a_block_published_after_the_invalidation_is_checked() {
    for (reader, tier) in [(0, "the poster"), (1, "the installer")] {
        let mut memory = vec![0u8; 16 * 4096];
        let board = Board::new(2, &mut memory);
        let mut pes = [board.machine(0), board.machine(1)];
        keep(&pes[0]);
        let base = pes[0].cpu.pc;
        let variant = pes[1].fetch_variant(false).0;
        // The other PE's invalidation comes after this one read its bytes.
        pes[1].note_kept();
        for pe in &mut pes {
            pe.code.known_keys.forget_all();
        }
        let physical = pes[1].fetch_physical(base).ok().unwrap();
        pes[0].system_instruction(IC_IALLU).unwrap();
        let Ok(Fetched::Block(old)) = pes[1].compile(base, physical, variant) else {
            panic!("a block for {tier}");
        };
        assert!(!pes[1].code.current(old));
        for pe in &mut pes {
            poke(pe, base, ADD);
        }
        let found = fetch(&mut pes[reader], base);
        assert_ne!(found, old, "{tier}");
        assert!(fresh(&mut pes[reader], found), "{tier}");
        // Its PE caught up at its fetch: what it installs now is current.
        assert_eq!(fetch(&mut pes[1], base), found);
        let next = fetch(&mut pes[1], base + 24);
        assert!(pes[1].code.current(next));
    }
}

/// A stale block another PE published first does not win over a fresh one.
#[test]
fn a_fresh_install_takes_the_place_of_an_unchecked_block() {
    let mut memory = vec![0u8; 16 * 4096];
    let board = Board::new(2, &mut memory);
    let mut pes = [board.machine(0), board.machine(1)];
    keep(&pes[0]);
    let base = pes[0].cpu.pc;
    let variant = pes[0].fetch_variant(false).0;
    let physical = pes[0].fetch_physical(base).ok().unwrap();
    let old = fetch(&mut pes[1], base);
    poke(&mut pes[0], base, ADD);
    pes[0].system_instruction(IC_IALLU).unwrap();
    let Ok(Fetched::Block(new)) = pes[0].compile(base, physical, variant) else {
        panic!("a block");
    };
    assert_ne!(new, old);
    assert!(pes[0].code.current(new));
    assert_eq!(fetch(&mut pes[0], base), new);
}

#[test]
fn the_stamps_start_over_with_no_block_left() {
    let mut machine = machine(&[RET; 8]);
    keep(&machine);
    let base = machine.cpu.pc;
    machine.code.kept.store(0xfffe, Ordering::Relaxed);
    let slot = fetch(&mut machine, base);
    machine.system_instruction(IC_IALLU).unwrap();
    assert_eq!(fetch(&mut machine, base), slot);
    assert!(!machine.code.index().is_empty());
    machine.system_instruction(IC_IALLU).unwrap();
    assert!(machine.code.index().is_empty());
    let again = fetch(&mut machine, base);
    assert!(machine.code.current(again));
}

/// Paired frames name their continuation by address: none lives through an
/// invalidation, kept or not.
#[test]
fn an_invalidation_fails_every_paired_frame() {
    for on in [false, true] {
        let mut memory = vec![0u8; 16 * 4096];
        let board = Board::new(1, &mut memory);
        let mut machine = board.machine(0);
        if on {
            keep(&machine);
        }
        let before = machine.code.blocks.epoch();
        machine.system_instruction(IC_IALLU).unwrap();
        assert_ne!(machine.code.blocks.epoch(), before, "kept: {on}");
    }
}

/// Three PEs of one board fetch, link, write code and invalidate at random:
/// after an invalidation every block a fetch gives a PE is of the bytes in
/// memory then, and so is every block it chains into.
#[test]
fn random_writes_and_invalidations_never_run_old_bytes() {
    const FORMS: [u32; 5] = [RET, B8, ADD, NOP, 0x1400_0003];
    for seed in 1..=6u64 {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut random = move |below: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) % below
        };
        let mut memory = vec![0u8; 64 * 4096];
        let board = Board::new(3, &mut memory);
        let mut pes = [board.machine(0), board.machine(1), board.machine(2)];
        keep(&pes[0]);
        let base = pes[0].cpu.pc;
        let mut checked = 0;
        for _ in 0..6000 {
            let pe = random(3) as usize;
            // Within reach of the forms' branches, in one page.
            let pc = base + 4 * random(24);
            match random(40) {
                // A write and its invalidation, as a guest completes both:
                // every PE applied it before the writer goes on.
                0 => {
                    for _ in 0..=random(3) {
                        let at = base + 4 * random(24);
                        let word = FORMS[random(5) as usize];
                        for pe in &mut pes {
                            poke(pe, at, word);
                        }
                    }
                    pes[pe].system_instruction(IC_IALLU).unwrap();
                    for (other, machine) in pes.iter_mut().enumerate() {
                        if other != pe && random(2) == 0 {
                            machine.catch_up_kept();
                        }
                    }
                }
                1 => {
                    pes[pe].invalidate_code_page(base);
                }
                _ => {
                    let slot = fetch(&mut pes[pe], pc);
                    assert!(fresh(&mut pes[pe], slot), "seed {seed}: {pc:#x}");
                    for target in chained(&pes[pe], slot) {
                        let block = &pes[pe].code.blocks[slot];
                        let physical = block.physical + target.wrapping_sub(block.pc);
                        let variant = block.variant;
                        let held = pes[pe].code.find(target, physical, variant);
                        let held = held.expect("a chained exit's block");
                        assert!(fresh(&mut pes[pe], held), "seed {seed}: into {target:#x}");
                        checked += 1;
                    }
                    let exits: Vec<_> = pes[pe].code.blocks[slot]
                        .successors
                        .iter()
                        .map(|exit| (exit.target.0, exit.word()))
                        .collect();
                    for (target, word) in exits {
                        pes[pe].link(slot, target, word);
                    }
                }
            }
        }
        let counts = pes[0].code.keep.counts();
        assert!(checked > 500, "chains were made: {checked}");
        assert!(counts.kept > 100 && counts.dropped > 100, "{counts:?}");
    }
}

/// A mailbox that filled with pages asks a PE that published nothing since
/// it last read its mail for its own caches alone; one that did may have
/// published old bytes after a page went, and has every block checked.
#[test]
fn a_filled_mailbox_checks_the_board_only_for_a_pe_that_published() {
    let mut memory = vec![0u8; 16 * 4096];
    let board = Board::new(2, &mut memory);
    let mut pes = [board.machine(0), board.machine(1)];
    keep(&pes[0]);
    let base = pes[0].cpu.pc;
    let slot = fetch(&mut pes[0], base);
    assert!(pes[0].placed && !pes[1].placed);
    // It slept: the board's blocks stay as they are, its own caches go.
    let generation = pes[1].jump_generation();
    pes[1].maintain(parallel::Maintenance::Code(None)).unwrap();
    assert!(pes[1].code.current(slot));
    assert_ne!(pes[1].jump_generation(), generation);
    assert!(!pes[1].code.cache().targets.is_empty());
    // It published: no block runs unchecked.
    pes[0].maintain(parallel::Maintenance::Code(None)).unwrap();
    assert!(!pes[0].code.current(slot));
    assert_eq!(fetch(&mut pes[0], base), slot);
    assert_eq!(pes[0].code.keep.counts().invalidations, 1);
}
