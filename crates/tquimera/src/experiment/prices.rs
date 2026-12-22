//! Prices with nothing to find, and prices with a known effect (docs/EXPERIMENTS.md).
//!
//! All are made from the training and validation candles of a source, which is all that a
//! [`Dataset`] holds: no candle of the final test can come in. They keep its times, so the split
//! and the periods are the same.
use std::f64::consts::TAU;
use std::ops::Range;

use fvbe_engine::{Indicator, Level, Op, Operand, Rule, SideRules};

use crate::data::{Dataset, Training, Validation};
use crate::rng::Rng;
use crate::run::hash;
use crate::{Candles, Error, Result, Strategy};

/// Pieces of the way from the open to the close of a candle of a random walk.
const PIECES: usize = 12;

/// The planted effect: when RSI(14) is below 30 at the close of a candle, the mean of the next
/// candle is this share of its volatility above 0; when it is above 70, as much below 0.
pub const EFFECT: f64 = 0.2;
const RSI_PERIOD: u32 = 14;
const LOW: f64 = 30.0;
const HIGH: f64 = 70.0;

// The first number of each random stream. Evolution uses small numbers.
const WALK: u64 = 1001;
const SHUFFLE: u64 = 1002;
const PLANTED: u64 = 1003;

/// A random walk with the times, the volume and the volatility of the source, without drift.
///
/// "No drift" is about the arithmetic price: the expected price of tomorrow is the price of
/// today. Each trade has a fixed value in cash, so its expected profit before costs is then
/// exactly 0, long and short. With no drift in the log price the expected price would go up by
/// half the variance, and a long trade would earn it.
pub fn walk(source: &Dataset, seed: u64) -> Result<Dataset> {
    random_walk(source, Rng::stream(seed, &[WALK]), 0.0)
}

/// The same with [`EFFECT`], in all the parts. One series for all the seeds of evolution.
pub fn planted(source: &Dataset) -> Result<Dataset> {
    random_walk(source, Rng::stream(1, &[PLANTED]), EFFECT)
}

/// The rule that trades exactly the candles with the planted effect. The stop is far away: a
/// strategy must have one.
pub fn planted_rule() -> Strategy {
    let rsi = |op, level| {
        let rsi = Operand::Indicator(Indicator::Rsi { period: RSI_PERIOD });
        Rule::Is(rsi, op, Operand::Value(level))
    };
    let side = |entry, exit| {
        Some(SideRules {
            entry,
            exit: Some(exit),
            stop: Some(Level::Percent { value: 5.0 }),
            target: None,
        })
    };
    Strategy {
        name: "planted".into(),
        long: side(rsi(Op::Below, LOW), rsi(Op::Above, LOW)),
        short: side(rsi(Op::Above, HIGH), rsi(Op::Below, HIGH)),
    }
}

/// The candles of the source in another order, inside training and inside validation separately.
///
/// What moves is the complete candle relative to the close before it: gap, high, low, close and
/// volume. So each part keeps its return, its volatility and its extreme candles, and loses only
/// their order. The gap of a weekend can come to any hour. The first candle of training has no
/// candle before it: it stays where it is.
pub fn shuffle(source: &Dataset, seed: u64) -> Result<Dataset> {
    let c = &source.validation.candles;
    let relative = |i: usize| Relative {
        gap: c.open()[i] / c.close()[i - 1],
        high: c.high()[i] / c.open()[i],
        low: c.low()[i] / c.open()[i],
        close: c.close()[i] / c.open()[i],
        volume: c.volume()[i],
    };
    let mut rng = Rng::stream(seed, &[SHUFFLE]);
    let mut out = Columns::default();
    out.push(
        c.open()[0],
        c.high()[0],
        c.low()[0],
        c.close()[0],
        c.volume()[0],
    );
    let mut last = c.close()[0];
    for part in parts(source) {
        let mut moved: Vec<Relative> = (part.start.max(1)..part.end).map(relative).collect();
        for i in (1..moved.len()).rev() {
            moved.swap(i, rng.below(i + 1));
        }
        for r in moved {
            // Correct rounding keeps the order of the products, so high and low stay outside.
            let open = last * r.gap;
            last = open * r.close;
            out.push(open, open * r.high, open * r.low, last, r.volume);
        }
    }
    out.dataset(source)
}

struct Relative {
    gap: f64,
    high: f64,
    low: f64,
    close: f64,
    volume: f64,
}

/// Training and validation.
fn parts(source: &Dataset) -> [Range<usize>; 2] {
    let window = &source.validation.window;
    [0..window.start, window.clone()]
}

#[derive(Default)]
struct Columns([Vec<f64>; 5]);

impl Columns {
    fn push(&mut self, open: f64, high: f64, low: f64, close: f64, volume: f64) {
        for (column, value) in self.0.iter_mut().zip([open, high, low, close, volume]) {
            column.push(value);
        }
    }

    /// The split of the source with these candles.
    fn dataset(self, source: &Dataset) -> Result<Dataset> {
        let time = source.validation.candles.time();
        let first = |n: usize| {
            let [open, high, low, close, volume] = self.0.each_ref().map(|c| c[..n].to_vec());
            let candles = Candles::new(time[..n].to_vec(), open, high, low, close, volume)?;
            // The same times, so the same swap nights.
            match source.validation.candles.nights() {
                Some(nights) => candles.with_nights(nights[..n].to_vec()),
                None => Ok(candles),
            }
        };
        let training = first(source.validation.window.start)?;
        let candles = first(time.len())?;
        let mut text = Vec::new();
        fvbe_engine::data::write_csv(&candles, &mut text)
            .map_err(|e| Error::new(format!("prices: {e}")))?;
        Ok(Dataset {
            split: source.split.clone(),
            has_volume: training.volume().iter().any(|&v| v != 0.0),
            training: Training {
                candles: training,
                windows: source.training.windows.clone(),
            },
            validation: Validation {
                candles,
                window: source.validation.window.clone(),
            },
            hash: hash(&text),
        })
    }
}

/// Standard deviations of the log price in one part of the source.
struct Volatility {
    /// From a close to the next open.
    gap: f64,
    /// The same after a pause of the market, for example a weekend.
    pause: f64,
    /// From the open to the close.
    body: f64,
}

impl Volatility {
    fn of(c: &Candles, part: Range<usize>, usual: i64) -> Self {
        let gaps = |after_pause: bool| {
            (part.start.max(1)..part.end)
                .filter(|&i| is_pause(c, i, usual) == after_pause)
                .map(|i| (c.open()[i] / c.close()[i - 1]).ln())
                .collect()
        };
        Self {
            gap: deviation(gaps(false)),
            pause: deviation(gaps(true)),
            body: deviation(
                part.clone()
                    .map(|i| (c.close()[i] / c.open()[i]).ln())
                    .collect(),
            ),
        }
    }
}

fn is_pause(c: &Candles, i: usize, usual: i64) -> bool {
    c.time()[i] - c.time()[i - 1] > usual
}

/// The usual time between two candles: the median.
fn usual_step(c: &Candles) -> i64 {
    let mut steps: Vec<i64> = c.time().windows(2).map(|w| w[1] - w[0]).collect();
    steps.sort_unstable();
    steps[steps.len() / 2]
}

/// 0 for no values.
fn deviation(values: Vec<f64>) -> f64 {
    let n = values.len().max(1) as f64;
    let mean = values.iter().sum::<f64>() / n;
    (values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n).sqrt()
}

fn normal(rng: &mut Rng) -> f64 {
    (-2.0 * (1.0 - rng.f64()).ln()).sqrt() * (TAU * rng.f64()).cos()
}

/// A step of the log price that does not change the expected price.
fn fair_step(sigma: f64, rng: &mut Rng) -> f64 {
    sigma * normal(rng) - sigma * sigma / 2.0
}

fn random_walk(source: &Dataset, mut rng: Rng, effect: f64) -> Result<Dataset> {
    let c = &source.validation.candles;
    let usual = usual_step(c);
    let mut out = Columns::default();
    // The log price.
    let mut at = c.open()[0].ln();
    let mut rsi = Rsi::default();
    let mut last_close = None;
    for part in parts(source) {
        let volatility = Volatility::of(c, part.clone(), usual);
        for i in part {
            if i > 0 {
                let sigma = if is_pause(c, i, usual) {
                    volatility.pause
                } else {
                    volatility.gap
                };
                at += fair_step(sigma, &mut rng);
            }
            // Known at the close of the candle before. NaN, the start of the RSI, is neither.
            let drift = if rsi.value < LOW {
                effect * volatility.body
            } else if rsi.value > HIGH {
                -effect * volatility.body
            } else {
                0.0
            };
            // A stop inside the candle must be as fair as the close, so high and low are the
            // extremes of a real path, not a random distance from open and close.
            let sigma = volatility.body / (PIECES as f64).sqrt();
            let (open, mut high, mut low) = (at, at, at);
            for _ in 0..PIECES {
                let next = at + fair_step(sigma, &mut rng) + drift / PIECES as f64;
                // The exact distribution of the extremes of a path between two known points.
                let mut span = || {
                    let u = 1.0 - rng.f64();
                    ((next - at).powi(2) - 2.0 * sigma * sigma * u.ln()).sqrt()
                };
                high = high.max((at + next + span()) / 2.0);
                low = low.min((at + next - span()) / 2.0);
                at = next;
            }
            let (open, close) = (open.exp(), at.exp());
            // `exp` can round two near values into the wrong order.
            let high = high.exp().max(open).max(close);
            let low = low.exp().min(open).min(close);
            out.push(open, high, low, close, c.volume()[i]);
            if let Some(last) = last_close {
                rsi.add(close - last);
            }
            last_close = Some(close);
        }
    }
    out.dataset(source)
}

/// RSI as the engine calculates it, one candle after the other.
struct Rsi {
    changes: u32,
    gain: f64,
    loss: f64,
    /// NaN until there are enough changes.
    value: f64,
}

impl Default for Rsi {
    fn default() -> Self {
        Self {
            changes: 0,
            gain: 0.0,
            loss: 0.0,
            value: f64::NAN,
        }
    }
}

impl Rsi {
    fn add(&mut self, change: f64) {
        let p = f64::from(RSI_PERIOD);
        self.changes += 1;
        // First the mean of `p` changes, then the average of Wilder.
        let keep = if self.changes <= RSI_PERIOD {
            1.0
        } else {
            (p - 1.0) / p
        };
        self.gain = self.gain * keep + change.max(0.0) / p;
        self.loss = self.loss * keep + (-change).max(0.0) / p;
        if self.changes >= RSI_PERIOD {
            self.value = 100.0 * self.gain / (self.gain + self.loss);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::Catalogue;
    use crate::data::prepare;
    use crate::evaluator::{Evaluator, Fvbe};
    use crate::settings::{Account, Costs};
    use crate::Settings;

    const HOUR: i64 = 3_600_000;

    fn settings() -> Settings {
        let mut s = Settings::default();
        s.split.period_months = 3;
        s
    }

    /// Hourly candles without weekends, with a larger gap after each one. The volume is the number
    /// of the candle, so a moved candle is known.
    fn market(count: usize, seed: u64) -> Candles {
        let c = fvbe_engine::data::synthetic(count, seed);
        let mut columns = Columns::default();
        let mut time = Vec::new();
        let mut factor = 1.0;
        for i in 0..count {
            let hour = c.time()[i] / HOUR;
            // The epoch was a Thursday: days 2 and 3 are Saturday and Sunday.
            if matches!(hour / 24 % 7, 2 | 3) {
                continue;
            }
            if hour / 24 % 7 == 4 && hour % 24 == 0 {
                factor *= if hour / 24 % 2 == 0 { 1.02 } else { 0.985 };
            }
            time.push(c.time()[i]);
            let p = |v: &[f64]| v[i] * factor;
            columns.push(
                p(c.open()),
                p(c.high()),
                p(c.low()),
                p(c.close()),
                (i + 1) as f64,
            );
        }
        let [o, h, l, c, v] = columns.0;
        Candles::new(time, o, h, l, c, v).unwrap()
    }

    fn source() -> Dataset {
        prepare(market(30_000, 4), &settings()).unwrap()
    }

    fn returns(d: &Dataset, part: Range<usize>) -> Vec<f64> {
        let close = d.validation.candles.close();
        (part.start.max(1)..part.end)
            .map(|i| close[i] / close[i - 1] - 1.0)
            .collect()
    }

    fn same_shape(a: &Dataset, b: &Dataset) {
        assert_eq!(a.split, b.split);
        assert_eq!(a.training.windows, b.training.windows);
        assert_eq!(a.validation.window, b.validation.window);
        assert_eq!(a.validation.candles.time(), b.validation.candles.time());
        assert_eq!(a.has_volume, b.has_volume);
        // Training is the start of validation, as in `data::prepare`.
        let n = a.training.candles.len();
        assert_eq!(n, a.validation.window.start);
        for (t, v) in [
            (a.training.candles.close(), a.validation.candles.close()),
            (a.training.candles.high(), a.validation.candles.high()),
        ] {
            assert_eq!(t, &v[..n]);
        }
    }

    #[test]
    fn a_shuffle_moves_the_complete_candles_inside_each_part() {
        let source = source();
        let shuffled = shuffle(&source, 1).unwrap();
        same_shape(&shuffled, &source);
        let sorted = |d: &Dataset, part: Range<usize>| {
            let c = &d.validation.candles;
            let mut list: Vec<[f64; 5]> = (part.start.max(1)..part.end)
                .map(|i| {
                    let before = c.close()[i - 1];
                    let [o, h, l, close] = [c.open(), c.high(), c.low(), c.close()];
                    let [o, h, l, close] = [o[i], h[i], l[i], close[i]].map(|v| v / before);
                    [o, h, l, close, c.volume()[i]]
                })
                .collect();
            list.sort_by(|a, b| a[4].total_cmp(&b[4]));
            list
        };
        for part in parts(&source) {
            let (a, b) = (
                sorted(&source, part.clone()),
                sorted(&shuffled, part.clone()),
            );
            assert_eq!(a.len(), b.len());
            for (a, b) in a.iter().zip(&b) {
                assert!(
                    a.iter().zip(b).all(|(a, b)| (a / b - 1.0).abs() < 1e-9),
                    "{a:?} {b:?}"
                );
            }
            let total = |d: &Dataset| {
                let close = d.validation.candles.close();
                close[part.end - 1] / close[part.start.max(1) - 1]
            };
            assert!((total(&source) / total(&shuffled) - 1.0).abs() < 1e-9);
            // It is another order.
            let (a, b) = (returns(&source, part.clone()), returns(&shuffled, part));
            let same = a
                .iter()
                .zip(&b)
                .filter(|(a, b)| (*a - *b).abs() < 1e-9)
                .count();
            assert!(same < a.len() / 20, "{same} of {}", a.len());
        }
    }

    fn correlation(x: &[f64], y: &[f64]) -> f64 {
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        let (mx, my) = (mean(x), mean(y));
        let sum = |f: &dyn Fn(f64, f64) -> f64| {
            x.iter().zip(y).map(|(a, b)| f(a - mx, b - my)).sum::<f64>()
        };
        sum(&|a, b| a * b) / (sum(&|a, _| a * a) * sum(&|_, b| b * b)).sqrt()
    }

    #[test]
    fn a_walk_has_no_memory_and_the_volatility_of_each_part() {
        let source = source();
        let c = &source.validation.candles;
        let usual = usual_step(c);
        for seed in 1..=5 {
            let walk = walk(&source, seed).unwrap();
            same_shape(&walk, &source);
            assert_eq!(walk.validation.candles.volume(), c.volume());
            assert_eq!(walk.validation.candles.open()[0], c.open()[0].ln().exp());
            let all = returns(&walk, 0..c.len());
            let limit = 4.0 / (all.len() as f64).sqrt();
            let lag_1 = correlation(&all[1..], &all[..all.len() - 1]);
            assert!(lag_1.abs() < limit, "seed {seed}: {lag_1}");
            for part in parts(&source) {
                let [a, b] = [&source, &walk]
                    .map(|d| Volatility::of(&d.validation.candles, part.clone(), usual));
                for (name, a, b, tolerance) in [
                    ("body", a.body, b.body, 0.04),
                    ("gap", a.gap, b.gap, 0.04),
                    // About 100 weekends.
                    ("pause", a.pause, b.pause, 0.35),
                ] {
                    assert!((b / a - 1.0).abs() < tolerance, "{name}: {a} {b}");
                }
                assert!(a.pause > 3.0 * a.gap, "the test must see the pauses");
            }
        }
    }

    /// With this volatility half the variance is far more than the noise of the mean.
    #[test]
    fn the_expected_price_of_a_walk_does_not_move() {
        let mut candles = fvbe_engine::data::synthetic(20_000, 1);
        let c = &candles;
        let up = |v: &[f64]| v.iter().map(|v| v / 50.0).collect::<Vec<_>>();
        let close: Vec<f64> = (0..c.len())
            .map(|i| if i % 2 == 0 { 0.9 } else { 1.1 } * up(&c.open()[i..=i])[0])
            .collect();
        let open = up(c.open());
        let high = open.iter().zip(&close).map(|(a, b)| a.max(*b)).collect();
        let low = open.iter().zip(&close).map(|(a, b)| a.min(*b)).collect();
        candles = Candles::new(
            c.time().to_vec(),
            open,
            high,
            low,
            close,
            c.volume().to_vec(),
        )
        .unwrap();
        let source = prepare(candles, &settings()).unwrap();
        let walk = walk(&source, 3).unwrap();
        let c = &walk.validation.candles;
        let bodies: Vec<f64> = (0..c.len())
            .map(|i| c.close()[i] / c.open()[i] - 1.0)
            .collect();
        let n = bodies.len() as f64;
        let mean = bodies.iter().sum::<f64>() / n;
        let sigma = deviation(bodies);
        assert!(sigma > 0.09);
        assert!(mean.abs() < 3.0 * sigma / n.sqrt(), "{mean}");
        // A walk without drift in the log price would not pass.
        assert!(sigma * sigma / 2.0 > 5.0 * sigma / n.sqrt());
    }

    /// The proof that high and low fit the closes: with stops and targets of different sizes a
    /// trade without costs still has an expected profit of 0. With wider or narrower candles it
    /// has not.
    #[test]
    fn stops_and_targets_are_fair_on_a_walk() {
        let source = source();
        let engine = Fvbe::new(&Costs::default(), &Account::default()).unwrap();
        for (stop, target) in [(1.0, 4.0), (4.0, 1.0)] {
            let mut strategy = planted_rule();
            let always = Rule::Is(
                Operand::Price(fvbe_engine::PriceField::Close),
                Op::Above,
                Operand::Value(0.0),
            );
            strategy.long = Some(SideRules {
                entry: always,
                exit: None,
                stop: Some(Level::Percent { value: stop }),
                target: Some(Level::Percent { value: target }),
            });
            strategy.short = None;
            let mut profits = Vec::new();
            for seed in 1..=20 {
                let walk = walk(&source, seed).unwrap();
                let c = &walk.validation.candles;
                let detail = engine.detail(c, &strategy, 0..c.len()).unwrap();
                profits.extend(detail.trades.iter().map(|t| t.profit));
            }
            let n = profits.len() as f64;
            let mean = profits.iter().sum::<f64>() / n;
            let error = deviation(profits) / n.sqrt();
            println!("stop {stop}, target {target}: {n} trades, mean {mean:.3} +/- {error:.3}");
            assert!(mean.abs() < 3.0 * error);
            // 1 % of the trade value is 100: this test sees a small error.
            assert!(error < 4.0);
        }
    }

    #[test]
    fn a_seed_repeats_and_another_seed_differs() {
        let source = source();
        for make in [walk, shuffle] {
            let [a, b, c] = [1, 1, 2].map(|seed| make(&source, seed).unwrap());
            assert_eq!(a.validation.candles, b.validation.candles);
            assert_eq!(a.hash, b.hash);
            assert_ne!(a.validation.candles, c.validation.candles);
            assert_ne!(a.hash, c.hash);
        }
        assert_eq!(
            planted(&source).unwrap().hash,
            planted(&source).unwrap().hash
        );
    }

    #[test]
    fn the_final_test_candles_are_in_no_series() {
        let candles = market(30_000, 4);
        let end = prepare(candles.clone(), &settings())
            .unwrap()
            .validation
            .window
            .end;
        let from = |from: usize| {
            let change = |column: &[f64], factor: f64| {
                let new = |(i, v): (usize, &f64)| if i < from { *v } else { v * factor };
                column.iter().enumerate().map(new).collect::<Vec<_>>()
            };
            let changed = Candles::new(
                candles.time().to_vec(),
                change(candles.open(), 7.0),
                change(candles.high(), 9.0),
                change(candles.low(), 5.0),
                change(candles.close(), 6.0),
                change(candles.volume(), 3.0),
            );
            let source = prepare(changed.unwrap(), &settings()).unwrap();
            [walk(&source, 1), shuffle(&source, 1), planted(&source)].map(|d| d.unwrap().hash)
        };
        let expected = from(candles.len());
        assert_eq!(from(end), expected);
        // The last validation candle is in all of them.
        let changed = from(end - 1);
        assert!(changed.iter().zip(&expected).all(|(a, b)| a != b));
    }

    #[test]
    fn the_planted_rule_trades_exactly_the_candles_with_the_effect() {
        let source = source();
        let planted = planted(&source).unwrap();
        same_shape(&planted, &source);
        let rule = planted_rule();
        for has_volume in [false, true] {
            let blocks = Settings::default().blocks;
            Catalogue::new(&blocks, has_volume)
                .unwrap()
                .check(&rule)
                .unwrap();
        }
        // The state that the walk used, candle by candle.
        let c = &planted.validation.candles;
        let mut rsi = Rsi::default();
        let mut state = vec![0];
        for pair in c.close().windows(2) {
            rsi.add(pair[1] - pair[0]);
            state.push(i32::from(rsi.value < LOW) - i32::from(rsi.value > HIGH));
        }
        let engine = Fvbe::new(&Costs::default(), &Account::default()).unwrap();
        let detail = engine.detail(c, &rule, 0..c.len()).unwrap();
        let mut held = vec![0; c.len()];
        for t in &detail.trades {
            // The exit is at the open, so its candle is not held.
            let side = if t.side == fvbe_engine::Side::Long {
                1
            } else {
                -1
            };
            held[t.entry_index..t.exit_index].fill(side);
        }
        let differ = (1..c.len()).filter(|&i| held[i] != state[i - 1]).count();
        let active = state.iter().filter(|s| **s != 0).count();
        assert!(active > 500, "{active}");
        // The stop ends a few trades early, and the end of the data one.
        assert!(differ <= active / 50, "{differ} of {active}");
        // The mean of these candles is the effect, and the others have none.
        let sigma = Volatility::of(c, 0..c.len(), usual_step(c)).body;
        let mean = |want: bool| {
            let bodies: Vec<f64> = (1..c.len())
                .filter(|&i| (state[i - 1] != 0) == want)
                .map(|i| {
                    let side = if state[i - 1] < 0 { -1.0 } else { 1.0 };
                    side * (c.close()[i] / c.open()[i] - 1.0) / sigma
                })
                .collect();
            let n = bodies.len() as f64;
            (bodies.iter().sum::<f64>() / n, 1.0 / n.sqrt())
        };
        let ((with, error), (without, small)) = (mean(true), mean(false));
        println!("{active} of {} candles: {with:.3} +/- {error:.3}", c.len());
        assert!((with - EFFECT).abs() < 3.0 * error);
        assert!(without.abs() < 3.0 * small, "{without}");
    }
}
