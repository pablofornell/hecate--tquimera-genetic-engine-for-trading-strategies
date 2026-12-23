//! Which strategies were tested before, in a limited memory (SPEC section 7).
use std::collections::HashSet;

use serde::{de::Error as _, Deserialize, Deserializer, Serialize, Serializer};

use crate::databank::Counters;

/// More different strategies than this are an estimate. Their ids take about 250 MB of memory at
/// most, and 80 MB in the file.
const EXACT: usize = 10_000_000;

/// The ids of all the tested strategies, while they are not too many.
#[derive(Debug, Clone)]
pub(crate) struct Ids {
    known: HashSet<u64>,
    /// The part of `known` that is not in the file of the ids yet, in the order of the tests.
    unsaved: Vec<u64>,
    limit: usize,
}

impl Default for Ids {
    fn default() -> Self {
        Self::with_limit(EXACT)
    }
}

impl Ids {
    pub(crate) fn with_limit(limit: usize) -> Self {
        Self {
            known: HashSet::new(),
            unsaved: Vec::new(),
            limit,
        }
    }

    pub(crate) fn unsaved(&self) -> &[u64] {
        &self.unsaved
    }

    pub(crate) fn saved(&mut self) {
        self.unsaved.clear();
    }

    /// All the ids of the file. Gives their number.
    pub(crate) fn load(&mut self, ids: impl Iterator<Item = u64>) -> u64 {
        self.known = ids.collect();
        self.known.len() as u64
    }
}

/// Estimates of the two counts that need the ids. They are in the checkpoint.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Sketches {
    distinct: Sketch,
    passed: Sketch,
}

/// Counts tested strategies: the id of each one, and if it passed the training filter. Sets
/// `distinct`, `passed` and `estimated`; `tested` must be the new number.
///
/// The step from exact to estimated comes at the same generation with and without a pause.
pub(crate) fn count(
    counters: &mut Counters,
    ids: &mut Ids,
    sketches: &mut Sketches,
    tested: impl Iterator<Item = (u64, bool)>,
) {
    for (id, passes) in tested {
        sketches.distinct.add(id);
        if passes {
            sketches.passed.add(id);
        }
        if !counters.estimated && ids.known.insert(id) {
            ids.unsaved.push(id);
            // The same id has the same result, so its first test is enough.
            counters.passed += u64::from(passes);
        }
    }
    if !counters.estimated {
        counters.distinct = ids.known.len() as u64;
        if ids.known.len() <= ids.limit {
            return;
        }
        counters.estimated = true;
        *ids = Ids::with_limit(ids.limit);
    }
    // A count never goes down, also not at the step from the exact number.
    let next = |before: u64, sketch: &Sketch, most: u64| sketch.estimate().max(before).min(most);
    counters.distinct = next(counters.distinct, &sketches.distinct, counters.tested);
    counters.passed = next(counters.passed, &sketches.passed, counters.distinct);
}

const INDEX_BITS: u32 = 14;
const REGISTERS: usize = 1 << INDEX_BITS;
/// The first bit after the index is at place 1; if all of them are 0, this place.
const MAX_PLACE: u8 = (64 - INDEX_BITS + 1) as u8;
/// Place 0 in the text of the checkpoint.
const FIRST_LETTER: u8 = b'0';

/// HyperLogLog (Flajolet et al., 2007): the number of different ids from 16 KB, with a standard
/// error of 0.8 %. It works because an id is a part of a SHA-256, so its bits are random.
#[derive(Debug, Clone, PartialEq)]
struct Sketch(Vec<u8>);

impl Default for Sketch {
    fn default() -> Self {
        Self(vec![0; REGISTERS])
    }
}

impl Sketch {
    fn add(&mut self, id: u64) {
        let place = ((id << INDEX_BITS).leading_zeros() as u8 + 1).min(MAX_PLACE);
        let register = &mut self.0[(id >> (64 - INDEX_BITS)) as usize];
        *register = place.max(*register);
    }

    fn estimate(&self) -> u64 {
        let m = REGISTERS as f64;
        let sum: f64 = self.0.iter().map(|&r| 0.5f64.powi(i32::from(r))).sum();
        let estimate = 0.7213 / (1.0 + 1.079 / m) * m * m / sum;
        let empty = self.0.iter().filter(|&&r| r == 0).count();
        // Few ids: the number of empty registers is more exact.
        let estimate = if estimate <= 2.5 * m && empty > 0 {
            m * (m / empty as f64).ln()
        } else {
            estimate
        };
        estimate.round() as u64
    }
}

/// One letter for each register.
impl Serialize for Sketch {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let letters = self.0.iter().map(|r| char::from(FIRST_LETTER + r));
        serializer.serialize_str(&letters.collect::<String>())
    }
}

impl<'de> Deserialize<'de> for Sketch {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let places = text.bytes().map(|b| b.checked_sub(FIRST_LETTER));
        places
            .map(|p| p.filter(|&p| p <= MAX_PLACE))
            .collect::<Option<Vec<u8>>>()
            .filter(|r| r.len() == REGISTERS)
            .map(Self)
            .ok_or_else(|| D::Error::custom("a sketch of the ids is damaged"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::Rng;

    #[test]
    fn an_estimate_is_near_the_exact_number() {
        for seed in 0..5 {
            let mut rng = Rng::stream(seed, &[]);
            let mut sketch = Sketch::default();
            assert_eq!(sketch.estimate(), 0);
            let mut exact = 0u64;
            for next in [1, 10, 1000, 30_000, 41_000, 60_000, 1_000_000, 4_000_000] {
                while exact < next {
                    let id = rng.next_u64();
                    sketch.add(id);
                    sketch.add(id);
                    exact += 1;
                }
                let error = (sketch.estimate() as f64 / exact as f64 - 1.0).abs();
                // 4 standard errors.
                assert!(error < 0.033, "seed {seed}, {exact}: {error}");
            }
        }
    }

    #[test]
    fn the_text_of_a_sketch_gives_it_back() {
        let mut sketch = Sketch::default();
        let mut rng = Rng::stream(1, &[]);
        (0..100_000).for_each(|_| sketch.add(rng.next_u64()));
        // The last place, and the letter that JSON must escape.
        sketch.add(0);
        sketch.0[1] = b'\\' - FIRST_LETTER;
        assert_eq!(sketch.0[0], MAX_PLACE);
        let text = serde_json::to_string(&sketch).unwrap();
        assert_eq!(serde_json::from_str::<Sketch>(&text).unwrap(), sketch);
        for bad in ["\"\"".into(), text.replace('0', "~"), text.replace('1', "")] {
            assert!(serde_json::from_str::<Sketch>(&bad).is_err());
        }
    }

    /// Batches with many copies, and 30 % of the ids pass.
    #[test]
    fn counts_are_exact_up_to_the_limit_and_then_near() {
        let run = |limit: usize| {
            let (mut c, mut sketches) = (Counters::default(), Sketches::default());
            let mut ids = Ids::with_limit(limit);
            let mut rng = Rng::stream(3, &[]);
            let mut all = Vec::new();
            for _ in 0..200 {
                let batch: Vec<(u64, bool)> = (0..1000)
                    .map(|_| {
                        let id = Rng::stream(rng.below(150_000) as u64, &[]).next_u64();
                        (id, id % 10 < 3)
                    })
                    .collect();
                c.tested += 1000;
                count(&mut c, &mut ids, &mut sketches, batch.into_iter());
                all.push((c, ids.known.len(), ids.unsaved.len()));
            }
            all
        };
        let (exact, limited) = (run(usize::MAX), run(50_000));
        let mut before = Counters::default();
        for ((e, ..), (l, known, unsaved)) in exact.into_iter().zip(limited) {
            assert!(!e.estimated);
            if e.distinct <= 50_000 {
                assert_eq!(l, e);
                assert_eq!(known as u64, e.distinct);
            } else {
                assert!(l.estimated);
                assert_eq!((known, unsaved), (0, 0), "nothing grows");
                for (l, e) in [(l.distinct, e.distinct), (l.passed, e.passed)] {
                    assert!((l as f64 / e as f64 - 1.0).abs() < 0.033, "{l} {e}");
                }
            }
            assert!(before.distinct <= l.distinct && before.passed <= l.passed);
            assert!(l.passed <= l.distinct && l.distinct <= l.tested);
            before = l;
        }
        assert!(before.estimated);
    }
}
