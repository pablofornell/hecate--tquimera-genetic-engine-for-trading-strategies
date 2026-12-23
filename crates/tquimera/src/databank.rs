//! The databank: the best strategies of the archive that behave differently in training and that
//! pass validation (SPEC section 9). It runs only after evolution ends.
use std::collections::BTreeMap;
use std::sync::OnceLock;

use fvbe_engine::Detail;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::data::{Dataset, Part, Split, Training};
use crate::evaluator::{buy_and_hold, by_side, Evaluator, SideResult};
use crate::score::{validation_failures, warnings};
use crate::types::{Individual, Origin};
use crate::{formula, Error, Metrics, Result, Settings, Strategy};

/// Name and version of the backtester of this build.
pub const ENGINE: &str = "fvbe-engine 0.1.0";

const DAY_MS: i64 = 86_400_000;

/// What the search has tried: the more tests, the more a good result can be luck.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counters {
    /// Strategies sent to the evaluator.
    pub tested: u64,
    /// Different ids.
    pub distinct: u64,
    /// Different ids that passed the training filter, also those that the archive did not keep.
    pub passed: u64,
    /// `tested` times the number of training periods.
    pub backtests: u64,
    /// `distinct` and `passed` are estimates: after 10 million different strategies their ids are
    /// not kept. The standard error is 0.8 %; a `passed` below 100,000 can be 3 % wrong.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub estimated: bool,
}

/// The result of a run. The same input gives the same JSON bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Databank {
    pub engine: String,
    pub settings: Settings,
    pub seed: u64,
    /// SHA-256 of the training and validation candles.
    pub data_hash: String,
    /// The dates of each part, the final test included.
    pub split: Split,
    pub counters: Counters,
    /// Best training score first.
    pub strategies: Vec<Record>,
    /// Strategies left out because they behave like a better one: the correlation of their equity
    /// changes over all the training periods is above `settings.databank.max_correlation`. The
    /// changes are summed for each UTC day first, so for intraday data it is the correlation of
    /// the daily changes.
    pub skipped_similar: usize,
    /// Strategies of the archive after the databank was full.
    pub not_examined: usize,
    pub failed_validation: Vec<Rejected>,
    /// For each kind of validation limit, how many strategies did not reach it.
    pub failures_by_reason: BTreeMap<String, usize>,
}

/// A strategy of the databank.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// 1 is the best.
    pub rank: usize,
    pub id: String,
    pub strategy: Strategy,
    pub formula: String,
    /// Number of comparisons in the rules.
    pub conditions: usize,
    /// Training score. It gives the rank; validation does not change it.
    pub score: f64,
    pub origin: Origin,
    pub warnings: Vec<String>,
    /// One per training period.
    pub training: Vec<PeriodResult>,
    pub validation: PeriodResult,
}

/// What a strategy did in one period.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeriodResult {
    /// First and last candle, and the number of candles.
    pub dates: Part,
    pub metrics: Metrics,
    pub long: SideResult,
    pub short: SideResult,
    pub buy_and_hold: Metrics,
}

/// A strategy that did not pass validation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rejected {
    pub id: String,
    /// One text for each limit that it did not reach.
    pub reasons: Vec<String>,
}

fn period_result(dates: Part, detail: &Detail, buy_and_hold: Metrics) -> PeriodResult {
    let (long, short) = by_side(detail);
    PeriodResult {
        dates,
        metrics: detail.metrics,
        long,
        short,
        buy_and_hold,
    }
}

/// The equity changes of all the training windows, one after the other, summed for each UTC day:
/// one value per candle would need tens of GB for a large archive of 1-minute results.
#[derive(Default)]
struct DailyChanges {
    day: Option<i64>,
    sums: Vec<f64>,
}

impl DailyChanges {
    /// `time` and `equity` are those of one window.
    fn add(&mut self, time: &[i64], equity: &[f64], initial_capital: f64) {
        // Each window starts again from the initial capital.
        let mut previous = initial_capital;
        for (&time, &equity) in time.iter().zip(equity) {
            let day = time.div_euclid(DAY_MS);
            if self.day != Some(day) {
                self.day = Some(day);
                self.sums.push(0.0);
            }
            if let Some(sum) = self.sums.last_mut() {
                *sum += equity - previous;
            }
            previous = equity;
        }
    }

    /// Mean 0 and length 1, so that the dot product of two of these is their Pearson
    /// correlation. `None` without variance: such a series is correlated with nothing.
    fn normalized(self) -> Option<Vec<f64>> {
        let mut values = self.sums;
        // Not by the variance: the rounding of the mean can leave a little of it.
        if values.windows(2).all(|w| w[0] == w[1]) {
            return None;
        }
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        values.iter_mut().for_each(|v| *v -= mean);
        let length = values.iter().map(|v| v * v).sum::<f64>().sqrt();
        values.iter_mut().for_each(|v| *v /= length);
        Some(values)
    }
}

/// Of two normalized series. The limits keep rounding from giving more than 1.
fn correlation(a: &[f64], b: &[f64]) -> f64 {
    let dot: f64 = a.iter().zip(b).map(|(a, b)| a * b).sum();
    dot.clamp(-1.0, 1.0)
}

/// From [`DailyChanges::normalized`].
pub(crate) type Series = Option<Vec<f64>>;

/// The similarity rule of the archive and of the databank.
fn similar(a: &Series, b: &Series, max_correlation: f64) -> bool {
    matches!((a, b), (Some(a), Some(b)) if correlation(a, b) > max_correlation)
}

/// [`similar`] of `series` with each one of `list`, in their order.
///
/// An archive has hundreds of series with thousands of days, and this was the longest work on
/// one thread. So the threads share the list.
pub(crate) fn similar_each(list: &[Series], series: &Series, max_correlation: f64) -> Vec<bool> {
    list.par_chunks(16)
        .flat_map_iter(|part| similar_by_four(part, series, max_correlation))
        .collect()
}

/// One loop does four series at the same time. Each sum still adds the days in the order of
/// [`correlation`], so its bits are the same.
fn similar_by_four(list: &[Series], series: &Series, max_correlation: f64) -> Vec<bool> {
    let mut similar_ones = Vec::with_capacity(list.len());
    for four in list.chunks(4) {
        match (series, four) {
            (Some(x), [Some(a), Some(b), Some(c), Some(d)]) => {
                let mut dots = [0.0; 4];
                let days = x.iter().zip(a).zip(b).zip(c).zip(d);
                for ((((x, a), b), c), d) in days {
                    dots[0] += a * x;
                    dots[1] += b * x;
                    dots[2] += c * x;
                    dots[3] += d * x;
                }
                similar_ones.extend(dots.map(|d| d.clamp(-1.0, 1.0) > max_correlation));
            }
            // The end of the list, and series without variance.
            _ => similar_ones.extend(four.iter().map(|s| similar(s, series, max_correlation))),
        }
    }
    similar_ones
}

/// The training periods of strategies again, with the equity: what `keep` makes of the details
/// and of the daily series of each one, in the order of `individuals`.
pub(crate) fn training_details<T: Send + Sync>(
    individuals: &[&Individual],
    training: &Training,
    evaluator: &dyn Evaluator,
    initial_capital: f64,
    keep: impl Fn(Vec<Detail>, Series) -> T + Sync,
) -> Result<Vec<T>> {
    if individuals.is_empty() {
        return Ok(Vec::new());
    }
    let strategies: Vec<_> = individuals.iter().map(|i| i.strategy.clone()).collect();
    let made: Vec<OnceLock<Result<T>>> = individuals.iter().map(|_| OnceLock::new()).collect();
    evaluator.details(
        &training.candles,
        &strategies,
        &training.windows,
        &|i, details| {
            let series = daily_series(individuals[i], training, &details, initial_capital);
            let _ = made[i].set(series.map(|s| keep(details, s)));
        },
    )?;
    made.into_iter()
        .map(|m| {
            m.into_inner()
                .expect("the evaluator gives all the strategies")
        })
        .collect()
}

fn daily_series(
    individual: &Individual,
    training: &Training,
    details: &[Detail],
    initial_capital: f64,
) -> Result<Series> {
    let id = &individual.id;
    if individual.periods.len() != training.windows.len() {
        return Err(Error::new(format!(
            "strategy {id}: it has {} training results for {} periods",
            individual.periods.len(),
            training.windows.len()
        )));
    }
    let mut changes = DailyChanges::default();
    for (i, (window, detail)) in training.windows.iter().zip(details).enumerate() {
        // The score and the rank come from the stored results.
        if detail.metrics != individual.periods[i] {
            return Err(Error::new(format!(
                "strategy {id}: training period {} gives another result than in evolution. \
                 Was the backtest engine changed?",
                i + 1
            )));
        }
        let time = &training.candles.time()[window.clone()];
        changes.add(time, &detail.equity, initial_capital);
    }
    Ok(changes.normalized())
}

/// Takes the strategies of the archive from the best training score down, until the databank has
/// `settings.databank.size` of them. Similarity and rank use only training; validation only
/// removes. `archive` must hold the training results of this dataset and evaluator.
pub fn build(
    archive: &[Individual],
    counters: Counters,
    dataset: &Dataset,
    evaluator: &dyn Evaluator,
    settings: &Settings,
) -> Result<Databank> {
    let training = &dataset.training;
    let validation = &dataset.validation;
    let training_hold = buy_and_hold(evaluator, &training.candles, &training.windows)?;
    let validation_hold = buy_and_hold(
        evaluator,
        &validation.candles,
        std::slice::from_ref(&validation.window),
    )?;
    let validation_hold = *validation_hold
        .first()
        .ok_or_else(|| Error::new("no buy and hold result for validation"))?;

    let mut ordered: Vec<&Individual> = archive.iter().collect();
    ordered.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.id.cmp(&b.id)));

    let mut databank = Databank {
        engine: ENGINE.into(),
        settings: settings.clone(),
        seed: settings.seed,
        data_hash: dataset.hash.clone(),
        split: dataset.split.clone(),
        counters,
        strategies: Vec::new(),
        skipped_similar: 0,
        not_examined: 0,
        failed_validation: Vec::new(),
        failures_by_reason: BTreeMap::new(),
    };
    // The series of the strategies that later ones are compared with.
    let mut compared: Vec<Series> = Vec::new();

    for (position, individual) in ordered.iter().enumerate() {
        if databank.strategies.len() >= settings.databank.size {
            databank.not_examined = ordered.len() - position;
            break;
        }
        let id = &individual.id;
        let capital = settings.account.initial_capital;
        let (details, series) =
            training_details(&[individual], training, evaluator, capital, |d, s| (d, s))?.remove(0);
        // The archive has the same rule, so this finds nothing in an archive of evolution.
        let max = settings.databank.max_correlation;
        if similar_each(&compared, &series, max).contains(&true) {
            databank.skipped_similar += 1;
            continue;
        }
        // Before validation, so a strategy that fails there still blocks the ones like it. If
        // not, each variant of the same behavior would be tried on validation until one passes
        // by luck: validation would choose, but it may only remove.
        compared.push(series);

        let detail = evaluator.detail(
            &validation.candles,
            &individual.strategy,
            validation.window.clone(),
        )?;
        let reasons = validation_failures(&detail.metrics, &settings.validation_filter);
        if !reasons.is_empty() {
            for reason in &reasons {
                // The text before the colon names the limit.
                let kind = reason.split_once(':').map_or(&reason[..], |r| r.0);
                *databank.failures_by_reason.entry(kind.into()).or_default() += 1;
            }
            databank.failed_validation.push(Rejected {
                id: id.clone(),
                reasons,
            });
            continue;
        }

        databank.strategies.push(Record {
            rank: databank.strategies.len() + 1,
            id: id.clone(),
            strategy: individual.strategy.clone(),
            formula: formula::formula(&individual.strategy),
            conditions: formula::conditions(&individual.strategy),
            score: individual.score,
            origin: individual.origin.clone(),
            warnings: warnings(&individual.periods, Some(&detail.metrics), settings),
            training: details
                .iter()
                .enumerate()
                .map(|(i, d)| period_result(dataset.split.periods[i], d, training_hold[i]))
                .collect(),
            validation: period_result(dataset.split.validation, &detail, validation_hold),
        });
    }
    Ok(databank)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::ops::Range;

    use fvbe_engine::{Indicator, Level, Op, Operand, PriceField, Rule, SideRules};

    use super::*;
    use crate::data::prepare;
    use crate::evaluator::Fvbe;
    use crate::rng::Rng;
    use crate::types::Method;
    use crate::Candles;

    const HOUR_MS: i64 = 3_600_000;

    /// 200 days of hourly candles: 4 training periods.
    fn dataset(settings: &Settings) -> Dataset {
        prepare(fvbe_engine::data::synthetic(4800, 5), settings).unwrap()
    }

    fn settings() -> Settings {
        let mut s = Settings {
            seed: 17,
            ..Settings::default()
        };
        s.split.period_months = 1;
        s
    }

    fn close_against_sma(op: Op, period: u32) -> SideRules {
        SideRules {
            entry: Rule::Is(
                Operand::Price(PriceField::Close),
                op,
                Operand::Indicator(Indicator::Sma { period }),
            ),
            exit: None,
            stop: Some(Level::Percent { value: 1.0 }),
            target: Some(Level::Percent { value: 2.0 }),
        }
    }

    fn strategy(name: &str, period: u32) -> Strategy {
        Strategy {
            name: name.into(),
            long: Some(close_against_sma(Op::CrossesAbove, period)),
            short: Some(close_against_sma(Op::CrossesBelow, period)),
        }
    }

    fn individual(strategy: Strategy, periods: Vec<Metrics>, score: f64) -> Individual {
        Individual {
            id: strategy.name.clone(),
            strategy,
            periods,
            score,
            origin: Origin {
                method: Method::Random,
                parents: Vec::new(),
                restart: 0,
                island: 1,
                generation: 2,
            },
        }
    }

    fn metrics_with(net_profit: f64, trades: u32) -> Metrics {
        Metrics {
            net_profit,
            max_drawdown: 0.0,
            max_drawdown_pct: 0.0,
            sharpe: None,
            profit_factor: None,
            win_rate: None,
            trades,
        }
    }

    /// The equity change of a fake strategy at the candle with this time, the first one of a
    /// window or not.
    type Change = fn(i64, bool) -> f64;

    /// Strategies with chosen equity curves. The validation result has `trades` trades and a
    /// profit of `profit`.
    struct Fake {
        training_candles: usize,
        strategies: BTreeMap<&'static str, (Change, f64, u32)>,
        validated: RefCell<Vec<String>>,
    }

    impl Fake {
        fn new(dataset: &Dataset, list: &[(&'static str, Change, f64, u32)]) -> Self {
            Self {
                training_candles: dataset.training.candles.len(),
                strategies: list.iter().map(|&(n, c, p, t)| (n, (c, p, t))).collect(),
                validated: RefCell::default(),
            }
        }

        fn run(&self, candles: &Candles, name: &str, window: Range<usize>) -> Detail {
            let (change, profit, trades) = self.strategies[name];
            let mut equity = 10_000.0;
            let curve: Vec<f64> = window
                .clone()
                .map(|i| {
                    equity += change(candles.time()[i], i == window.start);
                    equity
                })
                .collect();
            let metrics = if candles.len() == self.training_candles {
                metrics_with(equity - 10_000.0, 50)
            } else {
                metrics_with(profit, trades)
            };
            Detail {
                metrics,
                trades: Vec::new(),
                equity: curve,
            }
        }

        /// The archive in this order of score, the first is the best.
        fn archive(&self, dataset: &Dataset, names: &[&str]) -> Vec<Individual> {
            let training = &dataset.training;
            names
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let periods = training
                        .windows
                        .iter()
                        .map(|w| self.run(&training.candles, name, w.clone()).metrics)
                        .collect();
                    individual(strategy(name, 20), periods, -(i as f64))
                })
                .collect()
        }
    }

    impl Evaluator for Fake {
        fn metrics(
            &self,
            candles: &Candles,
            strategies: &[Strategy],
            windows: &[Range<usize>],
        ) -> Result<Vec<Vec<Metrics>>> {
            // Only buy and hold asks for this. The result tells the candles and the window.
            assert_eq!(strategies.len(), 1);
            Ok(vec![windows
                .iter()
                .map(|w| metrics_with(candles.len() as f64, w.start as u32))
                .collect()])
        }

        fn detail(
            &self,
            candles: &Candles,
            strategy: &Strategy,
            window: Range<usize>,
        ) -> Result<Detail> {
            if candles.len() != self.training_candles {
                self.validated.borrow_mut().push(strategy.name.clone());
            }
            Ok(self.run(candles, &strategy.name, window))
        }
    }

    fn day(time: i64) -> i64 {
        time.div_euclid(DAY_MS)
    }

    fn hour(time: i64) -> i64 {
        time.div_euclid(HOUR_MS).rem_euclid(24)
    }

    // Each moves only one hour of some days, so most changes are 0.
    fn every_third_day(time: i64, _: bool) -> f64 {
        if day(time) % 3 == 0 && hour(time) == 2 {
            10.0 + (day(time) % 7) as f64
        } else {
            0.0
        }
    }

    /// The same days at another hour and another size.
    fn every_third_day_later(time: i64, first: bool) -> f64 {
        3.0 * every_third_day(time - 3 * HOUR_MS, first)
    }

    fn other_days(time: i64, _: bool) -> f64 {
        if day(time) % 5 == 1 && hour(time) == 2 {
            8.0
        } else {
            0.0
        }
    }

    fn never(_: i64, _: bool) -> f64 {
        0.0
    }

    /// The only move of each window is on its first candle.
    fn at_the_start(_: i64, first: bool) -> f64 {
        if first {
            100.0
        } else {
            0.0
        }
    }

    fn ids(databank: &Databank) -> Vec<&str> {
        databank.strategies.iter().map(|r| &r.id[..]).collect()
    }

    fn run_fake(fake: &Fake, names: &[&str], settings: &Settings) -> Databank {
        let data = dataset(settings);
        let archive = fake.archive(&data, names);
        build(&archive, Counters::default(), &data, fake, settings).unwrap()
    }

    #[test]
    fn similar_means_the_same_daily_changes() {
        let settings = settings();
        let fake = Fake::new(
            &dataset(&settings),
            &[
                ("a", every_third_day, 1.0, 20),
                // Never in the same candle as `a`, but always on the same day.
                ("b", every_third_day_later, 1.0, 20),
                ("c", other_days, 1.0, 20),
                // Without variance there is no correlation, also with itself.
                ("d", never, 1.0, 20),
                ("e", never, 1.0, 20),
            ],
        );
        let databank = run_fake(&fake, &["a", "b", "c", "d", "e"], &settings);
        assert_eq!(ids(&databank), ["a", "c", "d", "e"]);
        assert_eq!(databank.skipped_similar, 1);
        assert_eq!(databank.not_examined, 0);
        assert_eq!(*fake.validated.borrow(), ["a", "c", "d", "e"]);
    }

    #[test]
    fn the_first_change_of_a_window_is_from_the_initial_capital() {
        let settings = settings();
        let fake = Fake::new(
            &dataset(&settings),
            &[("a", at_the_start, 1.0, 20), ("b", at_the_start, 1.0, 20)],
        );
        let databank = run_fake(&fake, &["a", "b"], &settings);
        assert_eq!(ids(&databank), ["a"]);

        // Two days across two windows: the day of the border has one value.
        let mut changes = DailyChanges::default();
        changes.add(&[0, HOUR_MS, DAY_MS], &[101.0, 103.0, 102.0], 100.0);
        changes.add(&[DAY_MS + HOUR_MS, 2 * DAY_MS], &[99.0, 104.0], 100.0);
        assert_eq!(changes.sums, [3.0, -2.0, 5.0]);
    }

    #[test]
    fn correlation_is_the_one_of_pearson() {
        let series = |sums: &[f64]| DailyChanges {
            day: None,
            sums: sums.to_vec(),
        };
        let of = |a: &[f64], b: &[f64]| {
            correlation(
                &series(a).normalized().unwrap(),
                &series(b).normalized().unwrap(),
            )
        };
        // By hand: means 2 and 3; (-1*-1 + 0*1 + 1*0) / sqrt(2 * 2) = 0.5.
        assert!((of(&[1.0, 2.0, 3.0], &[2.0, 4.0, 3.0]) - 0.5).abs() < 1e-12);
        assert!((of(&[1.0, 2.0, 3.0], &[30.0, 20.0, 10.0]) + 1.0).abs() < 1e-12);
        // Mostly 0, trades on different days: the mean counts.
        assert!((of(&[4.0, 0.0, 0.0, 0.0], &[0.0, 4.0, 0.0, 0.0]) + 1.0 / 3.0).abs() < 1e-12);
        // The same value on each day: no variance, though the mean is rounded.
        assert_eq!(series(&[0.1; 7]).normalized(), None);
        assert_eq!(series(&[5.0]).normalized(), None);
        assert_eq!(series(&[]).normalized(), None);
    }

    #[test]
    fn many_series_at_a_time_give_the_same_as_one_by_one() {
        let mut rng = Rng::stream(1, &[]);
        let mut series = |flat: bool| {
            let sums = (0..301).map(|_| if flat { 1.0 } else { rng.f64() - 0.5 });
            let sums = sums.collect();
            DailyChanges { day: None, sums }.normalized()
        };
        let one = series(false);
        // More than one part for the threads, an end of fewer than four, and series without
        // variance.
        let list: Vec<Series> = (0..39).map(|i| series(i % 11 == 6)).collect();
        for other in list.iter().flatten() {
            // The limit exactly at one correlation: another order of a sum would show.
            let exact = correlation(other, one.as_ref().unwrap());
            for max in [exact, exact.next_down()] {
                let expected: Vec<bool> = list.iter().map(|s| similar(s, &one, max)).collect();
                assert_eq!(similar_each(&list, &one, max), expected);
            }
        }
        assert_eq!(similar_each(&list, &None, -1.0), [false; 39]);
    }

    #[test]
    fn a_strategy_that_fails_validation_still_blocks_the_ones_like_it() {
        let mut settings = settings();
        settings.validation_filter.min_trades = 10;
        let fake = Fake::new(
            &dataset(&settings),
            &[
                // Too few trades and a loss.
                ("a", every_third_day, -5.0, 3),
                // It would pass, but it is the same as `a`.
                ("b", every_third_day_later, 500.0, 40),
                ("c", other_days, -1.0, 40),
                ("d", never, 1.0, 40),
            ],
        );
        let databank = run_fake(&fake, &["a", "b", "c", "d"], &settings);
        assert_eq!(ids(&databank), ["d"]);
        assert_eq!(databank.strategies[0].rank, 1);
        assert_eq!(databank.skipped_similar, 1);
        assert_eq!(*fake.validated.borrow(), ["a", "c", "d"]);
        let rejected: Vec<(&str, usize)> = databank
            .failed_validation
            .iter()
            .map(|r| (&r.id[..], r.reasons.len()))
            .collect();
        assert_eq!(rejected, [("a", 2), ("c", 1)]);
        assert_eq!(
            databank.failures_by_reason,
            BTreeMap::from([
                ("Net profit in validation".into(), 2),
                ("Trades in validation".into(), 1),
            ])
        );
        assert!(databank.failed_validation[0].reasons[0].starts_with("Trades in validation: 3,"));
    }

    #[test]
    fn it_stops_at_the_size_and_takes_the_best_score_first() {
        let mut settings = settings();
        settings.databank.size = 2;
        let data = dataset(&settings);
        let fake = Fake::new(
            &data,
            &[
                ("a", never, -5.0, 20),
                ("b", never, 1.0, 20),
                ("c", never, 1000.0, 20),
                ("d", never, 1.0, 20),
                ("e", never, 1.0, 20),
            ],
        );
        let mut archive = fake.archive(&data, &["a", "b", "c", "d", "e"]);
        // Not the order of the scores, and `d` ties with `c`.
        for (individual, score) in archive.iter_mut().zip([0.9, 0.8, 0.5, 0.5, 0.7]) {
            individual.score = score;
        }
        archive.reverse();
        let databank = build(&archive, Counters::default(), &data, &fake, &settings).unwrap();
        // `c` has the best validation profit and does not move up.
        assert_eq!(ids(&databank), ["b", "e"]);
        assert_eq!(databank.strategies[1].rank, 2);
        assert_eq!(databank.failed_validation.len(), 1);
        assert_eq!(databank.not_examined, 2);
        assert_eq!(*fake.validated.borrow(), ["a", "b", "e"]);

        settings.databank.size = 3;
        let databank = build(&archive, Counters::default(), &data, &fake, &settings).unwrap();
        assert_eq!(ids(&databank), ["b", "e", "c"]);
        assert_eq!(databank.not_examined, 1);

        // Buy and hold of each period is from the candles and the window of that period.
        let record = &databank.strategies[0];
        for (period, window) in record.training.iter().zip(&data.training.windows) {
            assert_eq!(
                period.buy_and_hold,
                metrics_with(data.training.candles.len() as f64, window.start as u32)
            );
        }
        assert_eq!(
            record.validation.buy_and_hold,
            metrics_with(
                data.validation.candles.len() as f64,
                data.validation.window.start as u32
            )
        );
        assert_eq!(record.validation.dates, data.split.validation);
    }

    /// An archive with real results. The score falls with the position.
    fn real_archive(data: &Dataset, engine: &Fvbe, strategies: &[Strategy]) -> Vec<Individual> {
        let training = &data.training;
        engine
            .metrics(&training.candles, strategies, &training.windows)
            .unwrap()
            .into_iter()
            .zip(strategies)
            .enumerate()
            .map(|(i, (periods, s))| individual(s.clone(), periods, -(i as f64)))
            .collect()
    }

    fn lenient() -> Settings {
        let mut s = settings();
        s.validation_filter.min_trades = 0;
        s.validation_filter.max_drawdown_percent = 1000.0;
        s.validation_filter.min_net_profit = -1e12;
        s.validation_filter.min_profit_factor = 0.0;
        s
    }

    #[test]
    fn a_record_has_the_results_of_the_engine() {
        let settings = lenient();
        let data = dataset(&settings);
        let engine = Fvbe::new(&settings.costs, &settings.account).unwrap();
        let strategies = [
            strategy("first", 20),
            // The same rules under another id.
            strategy("copy", 20),
            strategy("slow", 150),
        ];
        let archive = real_archive(&data, &engine, &strategies);
        let counters = Counters {
            tested: 30,
            distinct: 20,
            passed: 9,
            backtests: 120,
            estimated: false,
        };
        let databank = build(&archive, counters, &data, &engine, &settings).unwrap();

        assert_eq!(ids(&databank), ["first", "slow"]);
        assert_eq!(databank.skipped_similar, 1);
        assert_eq!(databank.engine, "fvbe-engine 0.1.0");
        assert_eq!(databank.settings, settings);
        assert_eq!(databank.seed, 17);
        assert_eq!(databank.data_hash, data.hash);
        assert_eq!(databank.split, data.split);
        assert_eq!(databank.counters, counters);

        let record = &databank.strategies[1];
        let original = &archive[2];
        assert_eq!(record.rank, 2);
        assert_eq!(record.strategy, original.strategy);
        assert_eq!(record.formula, formula::formula(&original.strategy));
        assert_eq!(record.conditions, 2);
        assert_eq!(record.score, original.score);
        assert_eq!(record.origin, original.origin);
        assert_eq!(record.training.len(), 4);
        let hold = buy_and_hold(&engine, &data.training.candles, &data.training.windows).unwrap();
        for (i, period) in record.training.iter().enumerate() {
            let window = data.training.windows[i].clone();
            let detail = engine
                .detail(&data.training.candles, &original.strategy, window)
                .unwrap();
            assert_eq!(period.dates, data.split.periods[i]);
            assert_eq!(period.metrics, original.periods[i]);
            assert_eq!((period.long, period.short), by_side(&detail));
            assert!(period.long.trades > 0 && period.short.trades > 0);
            assert_eq!(period.buy_and_hold, hold[i]);
        }
        let validation = &data.validation;
        let window = std::slice::from_ref(&validation.window);
        let direct = engine
            .metrics(&validation.candles, &strategies[2..], window)
            .unwrap();
        assert_eq!(record.validation.metrics, direct[0][0]);
        assert_eq!(
            record.validation.buy_and_hold,
            buy_and_hold(&engine, &validation.candles, window).unwrap()[0]
        );
        assert_eq!(
            record.warnings,
            warnings(&original.periods, Some(&direct[0][0]), &settings)
        );
        assert!(!record.warnings.is_empty());

        // The same bytes again, also from another order of the archive, and they read back.
        let json = serde_json::to_string(&databank).unwrap();
        let reversed: Vec<Individual> = archive.iter().rev().cloned().collect();
        let again = build(&reversed, counters, &data, &engine, &settings).unwrap();
        assert_eq!(serde_json::to_string(&again).unwrap(), json);
        assert_eq!(serde_json::from_str::<Databank>(&json).unwrap(), databank);
    }

    #[test]
    fn stored_results_that_differ_are_an_error() {
        let settings = lenient();
        let data = dataset(&settings);
        let engine = Fvbe::new(&settings.costs, &settings.account).unwrap();
        let archive = real_archive(&data, &engine, &[strategy("s", 20)]);
        let error = |archive: &[Individual]| {
            build(archive, Counters::default(), &data, &engine, &settings)
                .unwrap_err()
                .0
        };

        let mut changed = archive.clone();
        changed[0].periods[2].net_profit += 0.01;
        let text = error(&changed);
        assert!(text.contains("strategy s: training period 3"), "{text}");

        let mut short = archive;
        short[0].periods.pop();
        let text = error(&short);
        assert!(text.contains("3 training results for 4 periods"), "{text}");
    }
}
