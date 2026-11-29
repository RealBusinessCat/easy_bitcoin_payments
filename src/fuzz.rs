//! Helpers for the fuzz tests (test builds only).
//!
//! The fuzz tests feed the money code and every parser that reads outside input
//! with thousands of random and broken inputs. No extra crates: a fixed-seed
//! generator makes every run the same, so a failure always reproduces from the
//! case number in its message. Every `cargo test` runs a quick number of cases;
//! the scheduled fuzz job runs many more with `EBP_FUZZ_CASES`.

/// How many cases to run: `default` normally, `EBP_FUZZ_CASES` when set.
pub(crate) fn cases(default: u64) -> u64 {
    std::env::var("EBP_FUZZ_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// xorshift64*: tiny, fast, the same on every machine.
pub(crate) struct Rng(u64);

impl Rng {
    /// A generator for one case of one test.
    pub(crate) fn for_case(test: u64, case: u64) -> Self {
        Rng((test ^ (case + 1).wrapping_mul(0xD6E8_FEB8_6659_FD93)).max(1))
    }
    pub(crate) fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// A number in `0..n` (0 when `n` is 0).
    pub(crate) fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            self.next() % n
        }
    }
    /// Random bytes, up to `max` long.
    pub(crate) fn bytes(&mut self, max: usize) -> Vec<u8> {
        let len = self.below(max as u64 + 1) as usize;
        (0..len).map(|_| self.next() as u8).collect()
    }
    /// A copy of `base` with one to three random changes (a byte changed, removed or added).
    pub(crate) fn mutate(&mut self, base: &[u8]) -> Vec<u8> {
        let mut v = base.to_vec();
        for _ in 0..1 + self.below(3) {
            match self.below(3) {
                0 if !v.is_empty() => {
                    let i = self.below(v.len() as u64) as usize;
                    v[i] = self.next() as u8;
                }
                1 if !v.is_empty() => {
                    let i = self.below(v.len() as u64) as usize;
                    v.remove(i);
                }
                _ => {
                    let i = self.below(v.len() as u64 + 1) as usize;
                    v.insert(i, self.next() as u8);
                }
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_generator_repeats_and_mutations_change_something() {
        let (mut a, mut b) = (Rng::for_case(7, 3), Rng::for_case(7, 3));
        assert_eq!(a.next(), b.next());
        assert_ne!(Rng::for_case(7, 3).next(), Rng::for_case(7, 4).next());
        assert_eq!(a.below(0), 0);
        let base = b"hello world".to_vec();
        let mut changed = 0;
        for _ in 0..100 {
            if a.mutate(&base) != base {
                changed += 1;
            }
        }
        assert!(changed > 90);
    }
}
