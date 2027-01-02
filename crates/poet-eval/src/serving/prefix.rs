use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::ServingError;

/// Deterministic or entropy-seeded generator and uniqueness tracker for cold-prefill prefixes.
///
/// Prefixes are generated and registered strictly *before* request timing starts so prefix
/// generation never pollutes TTFT and no cold prefix can be accidentally reused across requests.
#[derive(Debug, Clone)]
pub struct ColdPrefixGenerator {
    state: u64,
    counter: u64,
    seen: BTreeSet<String>,
}

impl ColdPrefixGenerator {
    /// Creates a deterministic generator from `seed` (ideal for reproducible offline tests).
    pub fn from_seed(seed: u64) -> Self {
        Self {
            state: seed ^ 0x9e37_79b9_7f4a_7c15,
            counter: 0,
            seen: BTreeSet::new(),
        }
    }

    /// Creates a generator seeded from wall-clock nanoseconds, process ID, and a monotonic counter.
    pub fn from_system_entropy() -> Self {
        static SALT: AtomicU64 = AtomicU64::new(1);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        let pid = u64::from(std::process::id());
        let salt = SALT.fetch_add(1, Ordering::Relaxed);
        let seed =
            splitmix64(nanos ^ pid.rotate_left(17) ^ salt.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        Self::from_seed(seed)
    }

    /// Generates a fresh 128-bit random prefix token, registers it, and returns it ready to
    /// prepend to a prompt before request timing begins.
    pub fn next_prefix(&mut self) -> String {
        loop {
            self.counter = self.counter.wrapping_add(1);
            self.state = splitmix64(self.state.wrapping_add(self.counter));
            let hi = self.state;
            self.state = splitmix64(self.state.wrapping_add(0xbf58_476d_1ce4_e5b9));
            let lo = self.state;
            let prefix = format!("[cold-prefix:{hi:016x}-{lo:016x}] ");
            if self.seen.insert(prefix.clone()) {
                return prefix;
            }
        }
    }

    /// Registers a caller-supplied cold prefix, returning [`ServingError::DuplicateColdPrefix`]
    /// if the same prefix was already used in this series.
    pub fn register_prefix(&mut self, prefix: &str) -> Result<(), ServingError> {
        if self.seen.insert(prefix.to_string()) {
            Ok(())
        } else {
            Err(ServingError::DuplicateColdPrefix {
                prefix: prefix.to_string(),
            })
        }
    }

    /// Returns how many unique cold prefixes have been issued or registered so far.
    pub fn count(&self) -> usize {
        self.seen.len()
    }
}

/// Verifies that a warm-prefill prompt starts with or contains the shared `anchor` prefix.
pub fn verify_warm_prefix(prompt: &str, anchor: &str) -> Result<(), ServingError> {
    if anchor.is_empty() || !prompt.contains(anchor) {
        return Err(ServingError::MissingWarmPrefix {
            expected: anchor.to_string(),
        });
    }
    Ok(())
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}
