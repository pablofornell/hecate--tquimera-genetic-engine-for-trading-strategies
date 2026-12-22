//! The only door to the backtester (SPEC section 5).
use std::borrow::Cow;
use std::ops::Range;

use chrono::Weekday;
use fvbe_engine::{Config, Control, Detail, Level, Op, Operand, PriceField, Rule, Side, SideRules};
use serde::{Deserialize, Serialize};

use crate::data::{swap_nights, triple_swap_day};
use crate::settings::{Account, Costs};
use crate::{Candles, Error, Metrics, Result, Strategy};

pub trait Evaluator {
    /// `result[strategy][window]`, in the order of the input.
    fn metrics(
        &self,
        candles: &Candles,
        strategies: &[Strategy],
        windows: &[Range<usize>],
    ) -> Result<Vec<Vec<Metrics>>>;

    /// One strategy in one window, with its trades and its equity.
    fn detail(
        &self,
        candles: &Candles,
        strategy: &Strategy,
        window: Range<usize>,
    ) -> Result<Detail>;

    /// [`Self::detail`] of many strategies. `each` gets the index of a strategy and its details,
    /// one for each window. The calls can be parallel and in any order. The details are large,
    /// so `each` keeps only what it needs.
    fn details(
        &self,
        candles: &Candles,
        strategies: &[Strategy],
        windows: &[Range<usize>],
        each: &(dyn Fn(usize, Vec<Detail>) + Sync),
    ) -> Result<()> {
        for (i, strategy) in strategies.iter().enumerate() {
            let details = windows
                .iter()
                .map(|w| self.detail(candles, strategy, w.clone()));
            each(i, details.collect::<Result<_>>()?);
        }
        Ok(())
    }
}

/// The evaluator that uses `fvbe-engine`.
#[derive(Debug, Clone, Copy)]
pub struct Fvbe {
    config: Config,
    triple_day: Weekday,
}

impl Fvbe {
    pub fn new(costs: &Costs, account: &Account) -> Result<Self> {
        // The engine counts in units, the broker in lots. An infinite lot would remove the costs
        // without a word, a negative one would turn the swaps around.
        let lot = costs.lot_size;
        if !(lot > 0.0 && lot.is_finite()) {
            return Err(Error::new(format!(
                "costs.lot_size = {lot}: it must be more than 0"
            )));
        }
        // All the fields: the default costs of the engine are not 0.
        let config = Config {
            initial_capital: account.initial_capital,
            trade_value: account.trade_value,
            fee_bps: costs.commission_bps,
            slippage_bps: costs.slippage_bps,
            spread: costs.spread,
            commission_per_unit: costs.commission_per_lot / lot,
            swap_long: costs.swap_long_per_lot / lot,
            swap_short: costs.swap_short_per_lot / lot,
        };
        config.validate()?;
        Ok(Self {
            config,
            triple_day: triple_swap_day(&costs.triple_swap_day)?,
        })
    }

    /// `data::prepare` puts the swap nights on the candles. Made-up prices (the engine check of
    /// a run and the experiments) come without them: they get them here, by the same rule.
    fn with_nights<'a>(&self, candles: &'a Candles) -> Result<Cow<'a, Candles>> {
        let swaps = self.config.swap_long != 0.0 || self.config.swap_short != 0.0;
        if !swaps || candles.nights().is_some() {
            return Ok(Cow::Borrowed(candles));
        }
        let nights = swap_nights(candles.time(), self.triple_day)?;
        Ok(Cow::Owned(candles.clone().with_nights(nights)?))
    }
}

impl Evaluator for Fvbe {
    fn metrics(
        &self,
        candles: &Candles,
        strategies: &[Strategy],
        windows: &[Range<usize>],
    ) -> Result<Vec<Vec<Metrics>>> {
        Ok(fvbe_engine::run_batch_windows(
            &*self.with_nights(candles)?,
            strategies,
            windows,
            &self.config,
            &Control::default(),
        )?)
    }

    fn detail(
        &self,
        candles: &Candles,
        strategy: &Strategy,
        window: Range<usize>,
    ) -> Result<Detail> {
        Ok(fvbe_engine::run_detail_window(
            &*self.with_nights(candles)?,
            strategy,
            window,
            &self.config,
        )?)
    }

    /// Calculates each indicator one time for all the strategies and windows.
    fn details(
        &self,
        candles: &Candles,
        strategies: &[Strategy],
        windows: &[Range<usize>],
        each: &(dyn Fn(usize, Vec<Detail>) + Sync),
    ) -> Result<()> {
        fvbe_engine::run_batch_details(
            &*self.with_nights(candles)?,
            strategies,
            windows,
            &self.config,
            &Control::default(),
            each,
        )?;
        Ok(())
    }
}

/// The trades of one side of a detail.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SideResult {
    pub trades: u32,
    pub net_profit: f64,
    /// `None` when there are no trades.
    pub win_rate: Option<f64>,
    /// `None` when there is no losing trade.
    pub profit_factor: Option<f64>,
}

/// Long and short results. The definitions are the ones of the engine metrics.
pub fn by_side(detail: &Detail) -> (SideResult, SideResult) {
    let result = |side| {
        let (mut trades, mut wins) = (0u32, 0u32);
        let (mut net_profit, mut won, mut lost) = (0.0, 0.0, 0.0);
        for trade in detail.trades.iter().filter(|t| t.side == side) {
            trades += 1;
            net_profit += trade.profit;
            if trade.profit > 0.0 {
                wins += 1;
                won += trade.profit;
            } else {
                lost -= trade.profit;
            }
        }
        SideResult {
            trades,
            net_profit,
            win_rate: (trades > 0).then(|| f64::from(wins) / f64::from(trades)),
            profit_factor: (lost > 0.0).then(|| won / lost),
        }
    };
    (result(Side::Long), result(Side::Short))
}

/// Long from the first signal to the end of the window. It is a strategy, so it
/// has the same entry, costs and metrics as the strategies that it is compared with.
fn holder() -> Strategy {
    Strategy {
        name: "buy and hold".into(),
        long: Some(SideRules {
            // Always true: all prices are more than 0.
            entry: Rule::Is(
                Operand::Price(PriceField::Close),
                Op::Above,
                Operand::Value(0.0),
            ),
            exit: None,
            stop: None,
            // The engine needs a way out on each side. No price reaches this one.
            target: Some(Level::Percent { value: f64::MAX }),
        }),
        short: None,
    }
}

/// One result per window.
pub fn buy_and_hold(
    evaluator: &dyn Evaluator,
    candles: &Candles,
    windows: &[Range<usize>],
) -> Result<Vec<Metrics>> {
    let rows = evaluator.metrics(candles, &[holder()], windows)?;
    Ok(rows.into_iter().flatten().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fvbe_engine::{ExitReason, Indicator, Trade};

    const HOUR: i64 = 3_600_000;

    /// The price goes up from 100 to more than 5000, with falls on the way.
    /// Open and close are different, so a wrong price gives a wrong result.
    fn rising() -> Candles {
        let open: Vec<f64> = (0..200)
            .map(|i| 100.0 * 1.02f64.powi(i) * if i % 17 == 9 { 0.5 } else { 1.0 })
            .collect();
        let close: Vec<f64> = open.iter().map(|o| o * 1.01).collect();
        Candles::new(
            (0..200).map(|i| i * HOUR).collect(),
            open.clone(),
            close.iter().map(|c| c * 1.005).collect(),
            open.iter().map(|o| o * 0.995).collect(),
            close,
            vec![0.0; 200],
        )
        .expect("candles")
    }

    fn fvbe(commission_bps: f64, slippage_bps: f64) -> Fvbe {
        let costs = Costs {
            commission_bps,
            slippage_bps,
            ..Costs::default()
        };
        Fvbe::new(&costs, &Account::default()).expect("evaluator")
    }

    fn broker() -> Costs {
        Costs {
            spread: 0.25,
            commission_per_lot: 3.5,
            slippage_bps: 0.5,
            swap_long_per_lot: -30.0,
            swap_short_per_lot: 8.0,
            ..Costs::default()
        }
    }

    #[test]
    fn the_engine_gets_the_costs_and_the_account_of_the_settings() {
        let zero = Fvbe::new(&Costs::default(), &Account::default()).expect("evaluator");
        assert_eq!(
            zero.config,
            Config {
                initial_capital: 10_000.0,
                trade_value: 10_000.0,
                fee_bps: 0.0,
                slippage_bps: 0.0,
                spread: 0.0,
                commission_per_unit: 0.0,
                swap_long: 0.0,
                swap_short: 0.0,
            }
        );
        let account = Account {
            initial_capital: 500.0,
            trade_value: 200.0,
        };
        let costs = Costs {
            commission_bps: 3.0,
            lot_size: 10.0,
            ..broker()
        };
        assert_eq!(
            Fvbe::new(&costs, &account).expect("evaluator").config,
            Config {
                initial_capital: 500.0,
                trade_value: 200.0,
                fee_bps: 3.0,
                slippage_bps: 0.5,
                spread: 0.25,
                commission_per_unit: 0.35,
                swap_long: -3.0,
                swap_short: 0.8,
            }
        );
    }

    #[test]
    fn costs_that_cannot_be_used_are_errors() {
        type Set = fn(&mut Costs);
        let cases: [Set; 6] = [
            |c| c.lot_size = 0.0,
            |c| c.lot_size = -100.0,
            |c| c.lot_size = f64::INFINITY,
            |c| c.spread = -0.25,
            |c| c.swap_long_per_lot = f64::NAN,
            |c| c.triple_swap_day = "sunday".into(),
        ];
        for (i, set) in cases.into_iter().enumerate() {
            let mut costs = broker();
            set(&mut costs);
            assert!(Fvbe::new(&costs, &Account::default()).is_err(), "case {i}");
        }
    }

    #[test]
    fn the_settings_file_of_the_proof_runs_is_accepted() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../experiments/xauusd.toml");
        let text = std::fs::read_to_string(path).expect("xauusd.toml");
        let settings = crate::Settings::from_toml(&text).expect("settings");
        settings.validate().expect("limits");
        let engine = Fvbe::new(&settings.costs, &settings.account).expect("evaluator");
        // USD for one ounce.
        let c = engine.config;
        assert_eq!(
            [c.spread, c.commission_per_unit, c.swap_long, c.swap_short],
            [0.25, 0.035, -0.30, 0.08]
        );
        assert_eq!(engine.triple_day, Weekday::Wed);
    }

    /// Hourly candles of two Wednesdays, 6 and 13 January 2021, when the roll is at 22:00 UTC.
    /// Each line: open, close. The first is at 19:00, so the roll is at the open of candle 3
    /// and of candle 8. There is a week between candle 4 and candle 5.
    fn two_wednesdays() -> Candles {
        const WEEK: i64 = 7 * 24 * HOUR;
        // 6 January 2021, 19:00 UTC.
        const FROM: i64 = 1_609_959_600_000;
        let prices: [(f64, f64); 10] = [
            (100.0, 100.0),
            (100.0, 106.0),
            (106.0, 107.0),
            (107.0, 111.0),
            (111.0, 109.0),
            (100.0, 100.0),
            (100.0, 90.0),
            (90.0, 88.0),
            (88.0, 84.0),
            (83.0, 85.0),
        ];
        let time = (0..10).map(|i| FROM + i / 5 * WEEK + i % 5 * HOUR);
        Candles::new(
            time.collect(),
            prices.iter().map(|p| p.0).collect(),
            prices.iter().map(|p| p.0.max(p.1) + 1.0).collect(),
            prices.iter().map(|p| p.0.min(p.1) - 1.0).collect(),
            prices.iter().map(|p| p.1).collect(),
            vec![0.0; 10],
        )
        .expect("candles")
    }

    /// Long above 105 until above 110; short below 95 until below 85.
    fn one_trade_each_side() -> Strategy {
        let side = |entry: (Op, f64), exit: (Op, f64)| {
            let is = |(op, value)| {
                let close = Operand::Price(PriceField::Close);
                Rule::Is(close, op, Operand::Value(value))
            };
            Some(SideRules {
                entry: is(entry),
                exit: Some(is(exit)),
                stop: None,
                target: None,
            })
        };
        Strategy {
            name: "one each".into(),
            long: side((Op::CrossesAbove, 105.0), (Op::CrossesAbove, 110.0)),
            short: side((Op::CrossesBelow, 95.0), (Op::CrossesBelow, 85.0)),
        }
    }

    fn close_to(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    }

    /// From the settings and the candles to the profit: a broker statement in USD for one lot.
    #[test]
    fn all_the_costs_of_a_long_and_a_short_trade_over_a_wednesday_night() {
        let mut settings = crate::Settings {
            costs: broker(),
            ..Default::default()
        };
        settings.split.validation_from = Some("2021-01-13".into());
        settings.split.test_from = Some("2021-01-14".into());
        // Two candles of the final test, which the data set drops.
        let c = two_wednesdays();
        let next_day = c.time()[9] + HOUR;
        let with_test = |column: &[f64]| [column, &column[8..]].concat();
        let all = Candles::new(
            [c.time(), &[next_day, next_day + HOUR]].concat(),
            with_test(c.open()),
            with_test(c.high()),
            with_test(c.low()),
            with_test(c.close()),
            with_test(c.volume()),
        )
        .expect("candles");
        let data = crate::data::prepare(all, &settings).expect("data set");
        let candles = &data.validation.candles;
        assert_eq!(candles.len(), 10);
        // Thursday, Friday, Monday and Tuesday are in the week between the trades.
        assert_eq!(candles.nights(), Some(&[0, 0, 0, 3, 0, 4, 0, 0, 3, 0][..]));

        let engine = Fvbe::new(&settings.costs, &settings.account).expect("evaluator");
        let detail = engine
            .detail(candles, &one_trade_each_side(), 0..10)
            .expect("detail");
        let [long, short] = detail.trades[..] else {
            panic!("{} trades", detail.trades.len());
        };
        assert_eq!(
            (long.side, long.entry_index, long.exit_index),
            (Side::Long, 2, 4)
        );
        assert_eq!(
            (short.side, short.entry_index, short.exit_index),
            (Side::Short, 7, 9)
        );

        // Buy at 106 + half a basis point + half the spread, sell at 111 minus them.
        // (110.86945 - 106.1303) x 100 ounces - 7 commission - 3 nights x 30.
        let long_lots = 10_000.0 / 106.1303 / 100.0;
        close_to(long.entry_price, 106.1303);
        close_to(long.exit_price, 110.86945);
        close_to(long.fees, 7.0 * long_lots);
        close_to(long.swap, -90.0 * long_lots);
        close_to(long.profit, (473.915 - 7.0 - 90.0) * long_lots);
        // Sell at 90, buy back at 83: (89.8705 - 83.12915) x 100 - 7 + 3 nights x 8.
        let short_lots = 10_000.0 / 89.8705 / 100.0;
        close_to(short.entry_price, 89.8705);
        close_to(short.exit_price, 83.12915);
        close_to(short.fees, 7.0 * short_lots);
        close_to(short.swap, 24.0 * short_lots);
        close_to(short.profit, (674.135 - 7.0 + 24.0) * short_lots);
        close_to(detail.metrics.net_profit, long.profit + short.profit);

        // Buy and hold pays the same: in at the open of the second candle of the window, out at
        // the close of its last one.
        let held = |window| {
            buy_and_hold(&engine, candles, std::slice::from_ref(&window)).expect("buy and hold")[0]
                .net_profit
        };
        // From candle 1, 100, to the close of 85, 10 nights: (84.87075 - 100.130) x 100 - 7 - 300.
        let lots = 10_000.0 / 100.13 / 100.0;
        close_to(held(0..10), (-1525.925 - 7.0 - 300.0) * lots);
        // The validation window starts at candle 5: from candle 6, also 100, 3 nights.
        close_to(
            held(data.validation.window),
            (-1525.925 - 7.0 - 90.0) * lots,
        );
    }

    #[test]
    fn candles_without_nights_get_them_from_the_settings() {
        let bare = two_wednesdays();
        let strategy = one_trade_each_side();
        let engine = Fvbe::new(&broker(), &Account::default()).expect("evaluator");
        let with = bare
            .clone()
            .with_nights(vec![0, 0, 0, 3, 0, 4, 0, 0, 3, 0])
            .expect("nights");
        let expected = engine.detail(&with, &strategy, 0..10).expect("detail");
        assert_eq!(
            engine.detail(&bare, &strategy, 0..10).expect("detail"),
            expected
        );
        let batch = engine
            .metrics(
                &bare,
                std::slice::from_ref(&strategy),
                std::slice::from_ref(&(0..10)),
            )
            .expect("metrics");
        assert_eq!(batch, vec![vec![expected.metrics]]);

        // Another triple day, another swap.
        let costs = Costs {
            triple_swap_day: "thursday".into(),
            ..broker()
        };
        let other = Fvbe::new(&costs, &Account::default()).expect("evaluator");
        let detail = other.detail(&bare, &strategy, 0..10).expect("detail");
        close_to(detail.trades[0].swap, expected.trades[0].swap / 3.0);
    }

    #[test]
    fn without_costs_the_nights_change_nothing() {
        let bare = two_wednesdays();
        let with = bare
            .clone()
            .with_nights(vec![0, 0, 0, 3, 0, 4, 0, 0, 3, 0])
            .expect("nights");
        let engine = fvbe(0.0, 0.0);
        let detail = |c| engine.detail(c, &one_trade_each_side(), 0..10);
        let result = detail(&with).expect("detail");
        assert_eq!(result, detail(&bare).expect("detail"));
        // The prices alone: 10,000 USD at 106 and at 90.
        close_to(
            result.metrics.net_profit,
            10_000.0 / 106.0 * 5.0 + 10_000.0 / 90.0 * 7.0,
        );
    }

    #[test]
    fn the_details_of_many_are_the_details_of_each_one() {
        // With swaps, and candles without nights: both ways must add them.
        let engine = Fvbe::new(&broker(), &Account::default()).expect("evaluator");
        let candles = two_wednesdays();
        let strategies = [one_trade_each_side(), holder()];
        let windows = [0..10, 2..9];
        let slots = std::sync::Mutex::new(vec![Vec::new(); 2]);
        let each = |i: usize, details| slots.lock().expect("lock")[i] = details;
        engine
            .details(&candles, &strategies, &windows, &each)
            .expect("details");
        for (strategy, details) in strategies.iter().zip(slots.into_inner().expect("lock")) {
            let alone = windows.iter().map(|w| {
                engine
                    .detail(&candles, strategy, w.clone())
                    .expect("detail")
            });
            assert_eq!(details, alone.collect::<Vec<_>>());
            assert!(!details[0].trades.is_empty());
        }
    }

    #[test]
    fn buy_and_hold_holds_to_the_last_candle_of_each_window() {
        let candles = rising();
        assert!(candles.close()[199] > 50.0 * candles.open()[1]);
        let windows = [0..200, 30..90, 90..200, 7..9];
        for (commission_bps, slippage_bps) in [(0.0, 0.0), (10.0, 20.0)] {
            let engine = fvbe(commission_bps, slippage_bps);
            let results = buy_and_hold(&engine, &candles, &windows).expect("buy and hold");
            assert_eq!(results.len(), windows.len());
            for (window, metrics) in windows.iter().zip(&results) {
                let detail = engine
                    .detail(&candles, &holder(), window.clone())
                    .expect("detail");
                assert_eq!(&detail.metrics, metrics);
                let [trade] = detail.trades[..] else {
                    panic!("{window:?}: {} trades", detail.trades.len());
                };
                assert_eq!(trade.exit_reason, ExitReason::EndOfData);
                assert_eq!(trade.entry_index, window.start + 1);
                assert_eq!(trade.exit_index, window.end - 1);

                let (fee, slip) = (commission_bps / 10_000.0, slippage_bps / 10_000.0);
                let buy = candles.open()[window.start + 1] * (1.0 + slip);
                let sell = candles.close()[window.end - 1] * (1.0 - slip);
                let units = 10_000.0 / buy;
                let expected = units * (sell - buy - fee * (buy + sell));
                assert!(
                    (metrics.net_profit - expected).abs() <= 1e-9 * expected.abs(),
                    "{window:?}: {} is not {expected}",
                    metrics.net_profit
                );
            }
        }
    }

    fn crossing(op: Op) -> SideRules {
        SideRules {
            entry: Rule::Is(
                Operand::Price(PriceField::Close),
                op,
                Operand::Indicator(Indicator::Sma { period: 20 }),
            ),
            exit: None,
            stop: Some(Level::Percent { value: 1.0 }),
            target: Some(Level::Percent { value: 1.5 }),
        }
    }

    #[test]
    fn the_two_sides_add_up_to_the_whole() {
        let candles = fvbe_engine::data::synthetic(5000, 3);
        let strategy = Strategy {
            name: "both".into(),
            long: Some(crossing(Op::CrossesAbove)),
            short: Some(crossing(Op::CrossesBelow)),
        };
        let engine = fvbe(2.0, 1.0);
        let window = 100..4900;
        let detail = engine
            .detail(&candles, &strategy, window.clone())
            .expect("detail");
        let batch = engine
            .metrics(&candles, std::slice::from_ref(&strategy), &[window])
            .expect("metrics");
        assert_eq!(batch, vec![vec![detail.metrics]]);

        let whole = detail.metrics;
        let (long, short) = by_side(&detail);
        assert!(long.trades > 0 && short.trades > 0);
        assert_eq!(long.trades + short.trades, whole.trades);
        assert!((long.net_profit + short.net_profit - whole.net_profit).abs() < 1e-6);
        let wins = |s: SideResult| s.win_rate.expect("trades") * f64::from(s.trades);
        let all_wins = whole.win_rate.expect("trades") * f64::from(whole.trades);
        assert!((wins(long) + wins(short) - all_wins).abs() < 1e-6);
        // Profit factor = won / lost, and net profit = won - lost.
        let parts = |s: SideResult| {
            let pf = s.profit_factor.expect("a losing trade");
            let lost = s.net_profit / (pf - 1.0);
            (pf * lost, lost)
        };
        let ((won_long, lost_long), (won_short, lost_short)) = (parts(long), parts(short));
        let pf = (won_long + won_short) / (lost_long + lost_short);
        assert!((pf - whole.profit_factor.expect("a losing trade")).abs() < 1e-9);
    }

    #[test]
    fn side_results_of_known_trades() {
        let trade = |side, profit| Trade {
            side,
            entry_index: 0,
            exit_index: 1,
            entry_price: 1.0,
            exit_price: 1.0,
            units: 1.0,
            fees: 0.0,
            swap: 0.0,
            profit,
            exit_reason: ExitReason::Signal,
        };
        let mut detail = fvbe(0.0, 0.0)
            .detail(&rising(), &holder(), 0..2)
            .expect("detail");
        detail.trades = vec![
            trade(Side::Long, 10.0),
            trade(Side::Short, 4.0),
            trade(Side::Long, -5.0),
            trade(Side::Long, 0.0),
        ];
        let (long, short) = by_side(&detail);
        assert_eq!(
            long,
            SideResult {
                trades: 3,
                net_profit: 5.0,
                win_rate: Some(1.0 / 3.0),
                profit_factor: Some(2.0),
            }
        );
        assert_eq!(
            short,
            SideResult {
                trades: 1,
                net_profit: 4.0,
                win_rate: Some(1.0),
                profit_factor: None,
            }
        );

        detail.trades.clear();
        let none = SideResult {
            trades: 0,
            net_profit: 0.0,
            win_rate: None,
            profit_factor: None,
        };
        assert_eq!(by_side(&detail), (none, none));
    }
}
