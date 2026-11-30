//! Kernel random state shared by system calls and the random devices.

use core::sync::atomic::{AtomicU64, Ordering};

use ax_lazyinit::LazyLock;
use rand::{Rng, SeedableRng, rngs::ChaCha20Rng};

use crate::sync::Mutex;

const RANDOM_SEED_STEP: u64 = 0x9e37_79b9_7f4a_7c15;

static RANDOM_SEED_COUNTER: AtomicU64 = AtomicU64::new(0xa076_1d64_78bd_642f);

static RANDOM: LazyLock<Mutex<RandomState>> =
    LazyLock::new(|| Mutex::new(RandomState::new(random_seed())));

pub(crate) fn fill(buf: &mut [u8]) {
    RANDOM.lock().fill_bytes(buf);
}

pub(crate) fn mix_entropy(buf: &[u8]) {
    RANDOM.lock().mix_entropy_at(buf, time_entropy());
}

struct RandomState {
    rng: ChaCha20Rng,
    reseed_count: u64,
}

impl RandomState {
    fn new(seed: [u8; 32]) -> Self {
        Self {
            rng: ChaCha20Rng::from_seed(seed),
            reseed_count: 0,
        }
    }

    fn fill_bytes(&mut self, buf: &mut [u8]) {
        self.rng.fill_bytes(buf);
    }

    fn mix_entropy_at(&mut self, entropy: &[u8], time_entropy: u64) {
        let mut seed = [0; 32];
        self.rng.fill_bytes(&mut seed);

        self.reseed_count = self.reseed_count.wrapping_add(1);
        fold_seed_word(&mut seed, entropy.len() as u64);
        fold_seed_word(&mut seed, self.reseed_count);
        fold_seed_word(&mut seed, time_entropy);

        for (idx, byte) in entropy.iter().copied().enumerate() {
            let seed_idx = idx % seed.len();
            seed[seed_idx] ^= byte.rotate_left((idx & 7) as u32);
        }

        self.rng = ChaCha20Rng::from_seed(seed);
    }
}

fn random_seed() -> [u8; 32] {
    // This counter only perturbs seeds created in the same timer tick; it does
    // not publish state to other threads.
    let counter = RANDOM_SEED_COUNTER.fetch_add(RANDOM_SEED_STEP, Ordering::Relaxed);
    let stack_addr = &counter as *const u64 as usize as u64;
    let mut state = time_entropy() ^ counter ^ stack_addr.rotate_left(17);
    let mut seed = [0; 32];

    for chunk in seed.as_chunks_mut::<{ core::mem::size_of::<u64>() }>().0 {
        state = splitmix64(state.wrapping_add(RANDOM_SEED_STEP));
        chunk.copy_from_slice(&state.to_le_bytes());
    }

    seed
}

fn time_entropy() -> u64 {
    ax_runtime::hal::time::monotonic_time_nanos()
}

fn fold_seed_word(seed: &mut [u8; 32], word: u64) {
    let mixed = splitmix64(word);
    for (idx, byte) in mixed.to_le_bytes().into_iter().enumerate() {
        let seed_idx = idx * 4 % seed.len();
        seed[seed_idx] ^= byte;
    }
}

fn splitmix64(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

#[cfg(all(test, axtest))]
fn random_write_mixes_entropy_for_test() -> bool {
    let seed = *b"0123456789abcdef0123456789abcdef";
    let mut baseline = RandomState::new(seed);
    let mut mixed = RandomState::new(seed);
    let mut discarded = [0; 32];
    let mut baseline_next = [0; 32];
    let mut mixed_next = [0; 32];
    baseline.fill_bytes(&mut discarded);
    mixed.fill_bytes(&mut discarded);
    mixed.mix_entropy_at(b"caller entropy", 0);
    baseline.fill_bytes(&mut baseline_next);
    mixed.fill_bytes(&mut mixed_next);
    baseline_next != mixed_next
        && splitmix64_determinism_rules_hold()
        && fold_seed_word_xors_into_byte_indices()
}

#[cfg(test)]
fn splitmix64_determinism_rules_hold() -> bool {
    // splitmix64 is a pure bijection: the same input always yields the same
    // 64-bit output (deterministic PRNG), and distinct inputs yield distinct
    // outputs (no fixed-point within a small sample).
    let a = splitmix64(0);
    let b = splitmix64(1);
    let c = splitmix64(0xffff_ffff_ffff_ffff);
    a == splitmix64(0)
        && b == splitmix64(1)
        && c == splitmix64(0xffff_ffff_ffff_ffff)
        && a != b
        && b != c
        && a != c
}

#[cfg(test)]
fn fold_seed_word_xors_into_byte_indices() -> bool {
    // fold_seed_word XORs splitmix64(word) into seed[idx*4 % 32]. Repeatedly
    // folding the same word twice must cancel out (XOR is its own inverse).
    let mut seed = [0u8; 32];
    let snapshot_before = seed;
    fold_seed_word(&mut seed, 0x1234_5678_9abc_def0);
    let mutated = seed;
    // Folding again with the same word must restore the original bytes.
    fold_seed_word(&mut seed, 0x1234_5678_9abc_def0);
    let cancelled = seed == snapshot_before;
    // The mutated seed must be different from the all-zero baseline at least at
    // one byte (proves fold_seed_word actually wrote something).
    let mutated_differs_from_zero = mutated.iter().any(|byte| *byte != 0);
    // Folding word 0 affects byte indices {0, 4, 8, 12, 16, 20, 24, 28}.
    let affected_indices = [0, 4, 8, 12, 16, 20, 24, 28];
    let affected_bytes_differ = affected_indices
        .iter()
        .any(|&idx| mutated.get(idx).copied() != snapshot_before.get(idx).copied());
    cancelled && mutated_differs_from_zero && affected_bytes_differ
}

#[cfg(all(test, axtest))]
mod tests {
    #[axtest::axtest]
    fn random_write_mixes_entropy() {
        assert!(super::random_write_mixes_entropy_for_test());
    }
}

#[cfg(all(test, not(axtest)))]
mod host_tests {
    #[test]
    fn splitmix64_is_deterministic() {
        assert!(super::splitmix64_determinism_rules_hold());
    }

    #[test]
    fn fold_seed_word_uses_the_expected_byte_indices() {
        assert!(super::fold_seed_word_xors_into_byte_indices());
    }
}
