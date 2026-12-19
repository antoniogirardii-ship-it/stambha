//! AES-128-XTS data units on the processor's AES instructions (AES-NI),
//! for `--aes-hw`. The boot is built for a soft-float target and its crypto
//! crates are forced to their software AES (`.cargo/config.toml`), which
//! takes about 16 us a 4 KiB unit on this PC's processor where AES-NI takes
//! well under one. Each data unit's 256 blocks go through the instructions
//! four at a time in one `asm!` block that saves the SSE state first and
//! restores it after (`FXSAVE64`/`FXRSTOR64`), so no register the
//! translated code or the compiler keeps there changes; the block takes
//! only pointers and counts in general registers. Legacy (non-VEX) SSE
//! instructions leave the upper halves of the YMM/ZMM registers alone.
//!
//! The key schedules are built here with the cipher's own S-box (FIPS-197
//! 5.2), the decryption one as the Equivalent Inverse Cipher's (5.3.5);
//! the tweaks are made by the caller, as for the software path.
use core::sync::atomic::{AtomicBool, Ordering};

/// Whether `--aes-hw` asked for the instructions and the processor has them.
static ON: AtomicBool = AtomicBool::new(false);

/// The processor reports AES-NI (CPUID.1:ECX.AESNI[bit 25]) and the SSE2
/// its loads need (CPUID.1:EDX.SSE2[bit 26]).
pub fn available() -> bool {
    // CPUID leaf 1 exists on every x86-64 processor.
    let leaf = core::arch::x86_64::__cpuid(1);
    leaf.ecx & (1 << 25) != 0 && leaf.edx & (1 << 26) != 0
}

/// Use the instructions for inline data units from now on, if `on` and the
/// processor has them; whether it does.
pub fn set(on: bool) -> bool {
    let on = on && available();
    ON.store(on, Ordering::Relaxed);
    on
}

/// Whether inline data units go through the instructions.
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The S-box (FIPS-197 figure 7).
const SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

/// An AES-128 key schedule: eleven round keys of 16 bytes, in the order a
/// cipher pass uses them.
#[derive(Clone)]
#[repr(C, align(16))]
pub struct Schedule(pub [[u8; 16]; 11]);

impl Drop for Schedule {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}

/// The encryption schedule of `key` (FIPS-197 5.2).
pub fn expand(key: &[u8; 16]) -> Schedule {
    let mut words = [[0u8; 4]; 44];
    for (word, bytes) in words.iter_mut().zip(key.chunks_exact(4)) {
        word.copy_from_slice(bytes);
    }
    let mut rcon = 1u8;
    for index in 4..44 {
        let mut temp = words[index - 1];
        if index % 4 == 0 {
            temp = [
                SBOX[usize::from(temp[1])] ^ rcon,
                SBOX[usize::from(temp[2])],
                SBOX[usize::from(temp[3])],
                SBOX[usize::from(temp[0])],
            ];
            rcon = xtime(rcon);
        }
        for byte in 0..4 {
            words[index][byte] = words[index - 4][byte] ^ temp[byte];
        }
    }
    let mut schedule = Schedule([[0; 16]; 11]);
    for (round, key) in schedule.0.iter_mut().enumerate() {
        for word in 0..4 {
            key[word * 4..word * 4 + 4].copy_from_slice(&words[round * 4 + word]);
        }
    }
    zeroize::Zeroize::zeroize(&mut words);
    schedule
}

/// The Equivalent Inverse Cipher's schedule from the encryption one
/// (FIPS-197 5.3.5): the round keys reversed, those between the first and
/// the last through InvMixColumns, as `AESDEC` takes them.
pub fn inverse(schedule: &Schedule) -> Schedule {
    let mut inverse = Schedule([[0; 16]; 11]);
    inverse.0[0] = schedule.0[10];
    inverse.0[10] = schedule.0[0];
    for round in 1..10 {
        inverse.0[round] = inv_mix_columns(&schedule.0[10 - round]);
    }
    inverse
}

fn xtime(byte: u8) -> u8 {
    byte << 1 ^ if byte & 0x80 != 0 { 0x1b } else { 0 }
}

fn multiply(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0;
    while b != 0 {
        if b & 1 != 0 {
            product ^= a;
        }
        a = xtime(a);
        b >>= 1;
    }
    product
}

fn inv_mix_columns(state: &[u8; 16]) -> [u8; 16] {
    let mut out = [0; 16];
    for column in 0..4 {
        let c = &state[column * 4..column * 4 + 4];
        for row in 0..4 {
            out[column * 4 + row] = multiply(c[row], 0x0e)
                ^ multiply(c[(row + 1) % 4], 0x0b)
                ^ multiply(c[(row + 2) % 4], 0x0d)
                ^ multiply(c[(row + 3) % 4], 0x09);
        }
    }
    out
}

/// The SSE state one block saves and restores.
#[repr(C, align(16))]
struct Saved([u8; 512]);

/// Blocks of 16 bytes in one data unit.
pub const UNIT_BLOCKS: usize = 256;

/// XTS on one 4 KiB data unit in place: each block XORed with its tweak
/// from `tweaks` (one per block, little-endian, as the caller doubled
/// them), through the cipher under `schedule` (the encryption schedule to
/// encrypt, [`inverse`] to decrypt) and XORed with the tweak again.
///
/// # Panics
/// Where the instructions are not on ([`on`]).
pub fn unit(
    schedule: &Schedule,
    tweaks: &[[u8; 16]; UNIT_BLOCKS],
    data: &mut [u8; UNIT_BLOCKS * 16],
    encrypt: bool,
) {
    assert!(
        on(),
        "AES-NI used without --aes-hw on a processor that has it"
    );
    let mut saved = Saved([0; 512]);
    let keys = schedule.0.as_ptr().cast::<u8>();
    // Four blocks a pass.
    let passes = UNIT_BLOCKS / 4;
    if encrypt {
        // SAFETY: the processor has AES-NI and SSE2 (`on`); the block reads
        // `keys` (176 bytes) and `tweaks` and writes `data`, each exactly as
        // long as it walks, and saves every SSE register it uses first and
        // restores them before it ends; it touches no stack.
        unsafe {
            core::arch::asm!(
            "fxsave64 [{fx}]",
            "2:",
            "movdqu xmm0, [{d} + 0]",
            "movdqu xmm1, [{d} + 16]",
            "movdqu xmm2, [{d} + 32]",
            "movdqu xmm3, [{d} + 48]",
            "movdqu xmm4, [{t} + 0]",
            "movdqu xmm5, [{t} + 16]",
            "movdqu xmm6, [{t} + 32]",
            "movdqu xmm7, [{t} + 48]",
            "pxor xmm0, xmm4",
            "pxor xmm1, xmm5",
            "pxor xmm2, xmm6",
            "pxor xmm3, xmm7",
            "movdqu xmm8, [{k}]",
            "pxor xmm0, xmm8",
            "pxor xmm1, xmm8",
            "pxor xmm2, xmm8",
            "pxor xmm3, xmm8",
            "movdqu xmm8, [{k} + 16]",
            "aesenc xmm0, xmm8",
            "aesenc xmm1, xmm8",
            "aesenc xmm2, xmm8",
            "aesenc xmm3, xmm8",
            "movdqu xmm8, [{k} + 32]",
            "aesenc xmm0, xmm8",
            "aesenc xmm1, xmm8",
            "aesenc xmm2, xmm8",
            "aesenc xmm3, xmm8",
            "movdqu xmm8, [{k} + 48]",
            "aesenc xmm0, xmm8",
            "aesenc xmm1, xmm8",
            "aesenc xmm2, xmm8",
            "aesenc xmm3, xmm8",
            "movdqu xmm8, [{k} + 64]",
            "aesenc xmm0, xmm8",
            "aesenc xmm1, xmm8",
            "aesenc xmm2, xmm8",
            "aesenc xmm3, xmm8",
            "movdqu xmm8, [{k} + 80]",
            "aesenc xmm0, xmm8",
            "aesenc xmm1, xmm8",
            "aesenc xmm2, xmm8",
            "aesenc xmm3, xmm8",
            "movdqu xmm8, [{k} + 96]",
            "aesenc xmm0, xmm8",
            "aesenc xmm1, xmm8",
            "aesenc xmm2, xmm8",
            "aesenc xmm3, xmm8",
            "movdqu xmm8, [{k} + 112]",
            "aesenc xmm0, xmm8",
            "aesenc xmm1, xmm8",
            "aesenc xmm2, xmm8",
            "aesenc xmm3, xmm8",
            "movdqu xmm8, [{k} + 128]",
            "aesenc xmm0, xmm8",
            "aesenc xmm1, xmm8",
            "aesenc xmm2, xmm8",
            "aesenc xmm3, xmm8",
            "movdqu xmm8, [{k} + 144]",
            "aesenc xmm0, xmm8",
            "aesenc xmm1, xmm8",
            "aesenc xmm2, xmm8",
            "aesenc xmm3, xmm8",
            "movdqu xmm8, [{k} + 160]",
            "aesenclast xmm0, xmm8",
            "aesenclast xmm1, xmm8",
            "aesenclast xmm2, xmm8",
            "aesenclast xmm3, xmm8",
            "pxor xmm0, xmm4",
            "pxor xmm1, xmm5",
            "pxor xmm2, xmm6",
            "pxor xmm3, xmm7",
            "movdqu [{d} + 0], xmm0",
            "movdqu [{d} + 16], xmm1",
            "movdqu [{d} + 32], xmm2",
            "movdqu [{d} + 48], xmm3",
            "add {d}, 64",
            "add {t}, 64",
            "sub {n}, 1",
            "jnz 2b",
            "fxrstor64 [{fx}]",
                fx = in(reg) saved.0.as_mut_ptr(),
                d = inout(reg) data.as_mut_ptr() => _,
                t = inout(reg) tweaks.as_ptr().cast::<u8>() => _,
                n = inout(reg) passes => _,
                k = in(reg) keys,
                options(nostack),
            );
        }
    } else {
        // SAFETY: as above, with the decryption rounds.
        unsafe {
            core::arch::asm!(
            "fxsave64 [{fx}]",
            "2:",
            "movdqu xmm0, [{d} + 0]",
            "movdqu xmm1, [{d} + 16]",
            "movdqu xmm2, [{d} + 32]",
            "movdqu xmm3, [{d} + 48]",
            "movdqu xmm4, [{t} + 0]",
            "movdqu xmm5, [{t} + 16]",
            "movdqu xmm6, [{t} + 32]",
            "movdqu xmm7, [{t} + 48]",
            "pxor xmm0, xmm4",
            "pxor xmm1, xmm5",
            "pxor xmm2, xmm6",
            "pxor xmm3, xmm7",
            "movdqu xmm8, [{k}]",
            "pxor xmm0, xmm8",
            "pxor xmm1, xmm8",
            "pxor xmm2, xmm8",
            "pxor xmm3, xmm8",
            "movdqu xmm8, [{k} + 16]",
            "aesdec xmm0, xmm8",
            "aesdec xmm1, xmm8",
            "aesdec xmm2, xmm8",
            "aesdec xmm3, xmm8",
            "movdqu xmm8, [{k} + 32]",
            "aesdec xmm0, xmm8",
            "aesdec xmm1, xmm8",
            "aesdec xmm2, xmm8",
            "aesdec xmm3, xmm8",
            "movdqu xmm8, [{k} + 48]",
            "aesdec xmm0, xmm8",
            "aesdec xmm1, xmm8",
            "aesdec xmm2, xmm8",
            "aesdec xmm3, xmm8",
            "movdqu xmm8, [{k} + 64]",
            "aesdec xmm0, xmm8",
            "aesdec xmm1, xmm8",
            "aesdec xmm2, xmm8",
            "aesdec xmm3, xmm8",
            "movdqu xmm8, [{k} + 80]",
            "aesdec xmm0, xmm8",
            "aesdec xmm1, xmm8",
            "aesdec xmm2, xmm8",
            "aesdec xmm3, xmm8",
            "movdqu xmm8, [{k} + 96]",
            "aesdec xmm0, xmm8",
            "aesdec xmm1, xmm8",
            "aesdec xmm2, xmm8",
            "aesdec xmm3, xmm8",
            "movdqu xmm8, [{k} + 112]",
            "aesdec xmm0, xmm8",
            "aesdec xmm1, xmm8",
            "aesdec xmm2, xmm8",
            "aesdec xmm3, xmm8",
            "movdqu xmm8, [{k} + 128]",
            "aesdec xmm0, xmm8",
            "aesdec xmm1, xmm8",
            "aesdec xmm2, xmm8",
            "aesdec xmm3, xmm8",
            "movdqu xmm8, [{k} + 144]",
            "aesdec xmm0, xmm8",
            "aesdec xmm1, xmm8",
            "aesdec xmm2, xmm8",
            "aesdec xmm3, xmm8",
            "movdqu xmm8, [{k} + 160]",
            "aesdeclast xmm0, xmm8",
            "aesdeclast xmm1, xmm8",
            "aesdeclast xmm2, xmm8",
            "aesdeclast xmm3, xmm8",
            "pxor xmm0, xmm4",
            "pxor xmm1, xmm5",
            "pxor xmm2, xmm6",
            "pxor xmm3, xmm7",
            "movdqu [{d} + 0], xmm0",
            "movdqu [{d} + 16], xmm1",
            "movdqu [{d} + 32], xmm2",
            "movdqu [{d} + 48], xmm3",
            "add {d}, 64",
            "add {t}, 64",
            "sub {n}, 1",
            "jnz 2b",
            "fxrstor64 [{fx}]",
                fx = in(reg) saved.0.as_mut_ptr(),
                d = inout(reg) data.as_mut_ptr() => _,
                t = inout(reg) tweaks.as_ptr().cast::<u8>() => _,
                n = inout(reg) passes => _,
                k = in(reg) keys,
                options(nostack),
            );
        }
    }
    zeroize::Zeroize::zeroize(&mut saved.0);
}
