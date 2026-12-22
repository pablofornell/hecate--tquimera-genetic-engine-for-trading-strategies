//! SplitMix64 with independent streams. No `rand` crate: a new version of it
//! could change the results of an old seed.

#[derive(Debug, Clone)]
pub struct Rng(u64);

const GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

impl Rng {
    /// The stream of `path`, for example `[restart, generation, island, child]`.
    /// Each child has its own stream, so no result depends on the order of the work.
    pub fn stream(seed: u64, path: &[u64]) -> Self {
        Self(path.iter().fold(mix(seed.wrapping_add(GAMMA)), |h, p| {
            mix(h ^ mix(p.wrapping_add(GAMMA))).wrapping_add(GAMMA)
        }))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(GAMMA);
        mix(self.0)
    }

    /// Uniform in [0, 1).
    pub fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform in 0..n. `n` must be more than 0.
    pub fn below(&mut self, n: usize) -> usize {
        ((self.next_u64() as u128 * n as u128) >> 64) as usize
    }

    pub fn chance(&mut self, p: f64) -> bool {
        self.f64() < p
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_are_different_and_repeat() {
        let first = |path: &[u64]| Rng::stream(1, path).next_u64();
        let all = [
            first(&[]),
            first(&[0]),
            first(&[0, 0]),
            first(&[0, 1]),
            first(&[1, 0]),
        ];
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| a != b));
        }
        assert_eq!(first(&[3, 4]), first(&[3, 4]));
    }
}
