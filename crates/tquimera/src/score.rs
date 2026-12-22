//! The score of a strategy and the limits that it must pass (SPEC section 6).
use crate::settings::{Filter, ScoreSettings, Settings, ValidationFilter};
use crate::Metrics;

/// From -1 to 1. An infinite ratio gives the end of the scale, never NaN.
fn scale(x: f64) -> f64 {
    let y = x / (1.0 + x.abs());
    if y.is_finite() {
        y
    } else if x > 0.0 {
        1.0
    } else {
        -1.0
    }
}

/// Below the score of any period that has trades.
fn no_trades(settings: &ScoreSettings) -> f64 {
    -1.0 - settings.few_trades_penalty
}

/// The score of one training period.
pub fn period(metrics: &Metrics, settings: &ScoreSettings) -> f64 {
    // First: without trades the `None` values below have another meaning.
    if metrics.trades == 0 {
        return no_trades(settings);
    }
    let return_drawdown = if metrics.max_drawdown > 0.0 {
        scale(metrics.net_profit / metrics.max_drawdown)
    } else if metrics.net_profit > 0.0 {
        1.0
    } else {
        0.0
    };
    // `None`: the equity never changes.
    let sharpe = metrics.sharpe.map_or(0.0, scale);
    // `None` with trades: no losing trade.
    let profit_factor = metrics.profit_factor.map_or(1.0, |pf| {
        // Below 1 the mirror, so a factor of 0.5 counts as much as a factor of 2.
        scale(if pf >= 1.0 { pf - 1.0 } else { 1.0 - 1.0 / pf })
    });
    // `Settings::validate` makes sure that one weight is more than 0.
    let mean = (settings.return_drawdown * return_drawdown
        + settings.sharpe * sharpe
        + settings.profit_factor * profit_factor)
        / (settings.return_drawdown + settings.sharpe + settings.profit_factor);
    let min = settings.min_trades_per_period;
    if metrics.trades < min {
        let missing = 1.0 - f64::from(metrics.trades) / f64::from(min);
        mean - settings.few_trades_penalty * missing
    } else {
        mean
    }
}

/// Linear interpolation between the two nearest values. `sorted` is not empty.
fn quantile(sorted: &[f64], q: f64) -> f64 {
    let at = q * (sorted.len() - 1) as f64;
    let (low, high) = (sorted[at.floor() as usize], sorted[at.ceil() as usize]);
    low + (high - low) * at.fract()
}

/// The score of a strategy: its typical period and its weak periods, not its best.
pub fn total(periods: &[Metrics], conditions: usize, settings: &ScoreSettings) -> f64 {
    let mut scores: Vec<f64> = periods.iter().map(|m| period(m, settings)).collect();
    if scores.is_empty() {
        scores.push(no_trades(settings));
    }
    scores.sort_by(f64::total_cmp);
    (1.0 - settings.consistency) * quantile(&scores, 0.5)
        + settings.consistency * quantile(&scores, 0.25)
        - settings.complexity_penalty * conditions as f64
}

/// One text for each limit that the training results do not reach. Empty: they pass.
pub fn training_failures(periods: &[Metrics], filter: &Filter) -> Vec<String> {
    let mut failures = Vec::new();

    let trades: u64 = periods.iter().map(|m| u64::from(m.trades)).sum();
    if trades < u64::from(filter.min_trades) {
        failures.push(format!(
            "Trades in training: {trades}, at least {} are necessary.",
            filter.min_trades
        ));
    }

    let worst = periods
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.max_drawdown_pct.total_cmp(&b.1.max_drawdown_pct));
    if let Some((i, m)) = worst {
        let drawdown = 100.0 * m.max_drawdown_pct;
        if drawdown > filter.max_drawdown_percent {
            failures.push(format!(
                "Drawdown in training period {}: {drawdown:.2} %, the limit is {} %.",
                i + 1,
                filter.max_drawdown_percent
            ));
        }
    }

    let profitable = periods.iter().filter(|m| m.net_profit > 0.0).count();
    let share = 100.0 * profitable as f64 / periods.len().max(1) as f64;
    if share < filter.min_profitable_periods_percent {
        failures.push(format!(
            "Training periods with a profit: {profitable} of {} ({share:.1} %), at least {} % are necessary.",
            periods.len(),
            filter.min_profitable_periods_percent
        ));
    }

    let net_profit: f64 = periods.iter().map(|m| m.net_profit).sum();
    if net_profit <= filter.min_net_profit {
        failures.push(format!(
            "Net profit in training: {net_profit:.2}, it must be more than {}.",
            filter.min_net_profit
        ));
    }
    failures
}

/// One text for each limit that the validation result does not reach. Empty: it passes.
pub fn validation_failures(metrics: &Metrics, filter: &ValidationFilter) -> Vec<String> {
    let mut failures = Vec::new();

    if metrics.trades < filter.min_trades {
        failures.push(format!(
            "Trades in validation: {}, at least {} are necessary.",
            metrics.trades, filter.min_trades
        ));
    }

    let drawdown = 100.0 * metrics.max_drawdown_pct;
    if drawdown > filter.max_drawdown_percent {
        failures.push(format!(
            "Drawdown in validation: {drawdown:.2} %, the limit is {} %.",
            filter.max_drawdown_percent
        ));
    }

    // Above the limit, as in training.
    if metrics.net_profit <= filter.min_net_profit {
        failures.push(format!(
            "Net profit in validation: {:.2}, it must be more than {}.",
            metrics.net_profit, filter.min_net_profit
        ));
    }

    let min = filter.min_profit_factor;
    match metrics.profit_factor {
        Some(pf) if pf < min => failures.push(format!(
            "Profit factor in validation: {pf:.2}, at least {min} is necessary."
        )),
        // With trades, `None` is no losing trade: it passes.
        None if metrics.trades == 0 && min > 0.0 => failures.push(format!(
            "Profit factor in validation: none without trades, at least {min} is necessary."
        )),
        _ => {}
    }
    failures
}

/// Weak points of a result that can still pass the filters.
pub fn warnings(
    periods: &[Metrics],
    validation: Option<&Metrics>,
    settings: &Settings,
) -> Vec<String> {
    let mut warnings = Vec::new();

    let min = settings.score.min_trades_per_period;
    let few: Vec<String> = periods
        .iter()
        .enumerate()
        .filter(|(_, m)| m.trades < min)
        .map(|(i, m)| format!("period {} has {}", i + 1, m.trades))
        .collect();
    if !few.is_empty() {
        warnings.push(format!(
            "Fewer than {min} trades in training: {}.",
            few.join(", ")
        ));
    }

    let warn = settings.validation_filter.warn_trades;
    if let Some(m) = validation.filter(|m| m.trades < warn) {
        warnings.push(format!(
            "Fewer than {warn} trades in validation: {}.",
            m.trades
        ));
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reasonable period: all three parts are more than 0.
    fn good() -> Metrics {
        Metrics {
            net_profit: 100.0,
            max_drawdown: 100.0,
            max_drawdown_pct: 0.01,
            sharpe: Some(1.0),
            profit_factor: Some(1.5),
            win_rate: Some(0.5),
            trades: 50,
        }
    }

    fn bad() -> Metrics {
        Metrics {
            net_profit: -100.0,
            max_drawdown: 200.0,
            sharpe: Some(-1.0),
            profit_factor: Some(0.6),
            ..good()
        }
    }

    fn excellent() -> Metrics {
        Metrics {
            net_profit: 1e9,
            max_drawdown: 0.0,
            sharpe: Some(100.0),
            profit_factor: None,
            ..good()
        }
    }

    fn idle() -> Metrics {
        Metrics {
            net_profit: 0.0,
            max_drawdown: 0.0,
            max_drawdown_pct: 0.0,
            sharpe: None,
            profit_factor: None,
            win_rate: None,
            trades: 0,
        }
    }

    /// Only the profit factor counts, so the score of a period is a known number.
    fn factor_only() -> ScoreSettings {
        ScoreSettings {
            return_drawdown: 0.0,
            sharpe: 0.0,
            profit_factor: 1.0,
            complexity_penalty: 0.0,
            min_trades_per_period: 0,
            ..ScoreSettings::default()
        }
    }

    fn with_factor(profit_factor: Option<f64>) -> Metrics {
        Metrics {
            profit_factor,
            ..good()
        }
    }

    fn close_to(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-12, "{a} is not {b}");
    }

    #[test]
    fn the_score_is_always_finite() {
        let settings = ScoreSettings::default();
        let cash = [-1e300, -1.0, 0.0, 5e-324, 1.0, 1e300, f64::INFINITY];
        let ratios = [
            None,
            Some(0.0),
            Some(5e-324),
            Some(1.0),
            Some(1e308),
            Some(f64::INFINITY),
        ];
        for net_profit in cash {
            for max_drawdown in [0.0, 5e-324, 1.0, 1e300] {
                for ratio in ratios {
                    for trades in [0, 1, 29, 30, u32::MAX] {
                        let m = Metrics {
                            net_profit,
                            max_drawdown,
                            sharpe: ratio.map(|r| if net_profit < 0.0 { -r } else { r }),
                            profit_factor: ratio,
                            trades,
                            ..good()
                        };
                        let score = period(&m, &settings);
                        assert!((-1.5..=1.0).contains(&score), "{m:?}: {score}");
                        assert!(total(&[m, idle(), m], 8, &settings).is_finite());
                    }
                }
            }
        }
        assert!(total(&[], 1, &settings).is_finite());
    }

    #[test]
    fn the_parts_of_a_period_have_the_values_of_a_hand_calculation() {
        let settings = ScoreSettings::default();
        let m = Metrics {
            net_profit: 300.0,
            max_drawdown: 100.0,
            sharpe: Some(-1.0),
            profit_factor: Some(4.0),
            ..good()
        };
        // 3 / 4, -1 / 2 and 3 / 4.
        close_to(period(&m, &settings), 1.0 / 3.0);
        let weighted = ScoreSettings {
            return_drawdown: 2.0,
            ..settings.clone()
        };
        close_to(period(&m, &weighted), (1.5 - 0.5 + 0.75) / 4.0);
        // No drawdown with a profit, no losing trade.
        let flawless = Metrics {
            sharpe: Some(1.0),
            ..excellent()
        };
        close_to(period(&flawless, &settings), (1.0 + 0.5 + 1.0) / 3.0);
        // 15 of 30 trades: half of the penalty.
        let few = Metrics { trades: 15, ..m };
        close_to(period(&few, &settings), 1.0 / 3.0 - 0.25);
    }

    #[test]
    fn profit_factors_2_and_a_half_are_symmetric() {
        let score = |pf| period(&with_factor(pf), &factor_only());
        close_to(score(Some(2.0)), 0.5);
        close_to(score(Some(0.5)), -0.5);
        close_to(score(Some(1.0)), 0.0);
        close_to(score(Some(0.0)), -1.0);
        close_to(score(None), 1.0);
    }

    #[test]
    fn more_trades_never_lower_the_score() {
        let settings = ScoreSettings::default();
        for base in [good(), bad(), excellent()] {
            let mut last = period(&idle(), &settings);
            for trades in 1..100 {
                let score = period(&Metrics { trades, ..base }, &settings);
                assert!(score >= last, "{trades} trades: {score} < {last}");
                last = score;
            }
        }
    }

    #[test]
    fn a_period_without_trades_is_worse_than_any_traded_one() {
        let worst = Metrics {
            net_profit: -1e15,
            max_drawdown: 1e15,
            sharpe: Some(-1e300),
            profit_factor: Some(0.0),
            trades: 1,
            ..good()
        };
        for settings in [ScoreSettings::default(), {
            let only_factor = factor_only();
            ScoreSettings {
                min_trades_per_period: 1000,
                ..only_factor
            }
        }] {
            assert!(period(&idle(), &settings) < period(&worst, &settings));
        }
    }

    #[test]
    fn one_excellent_period_does_not_lift_a_bad_strategy() {
        let settings = ScoreSettings::default();
        let lucky = [excellent(), bad(), bad(), bad(), bad()];
        let steady = [good(); 5];
        assert!(total(&lucky, 2, &settings) < total(&steady, 2, &settings));
    }

    #[test]
    fn more_conditions_give_a_lower_score() {
        let settings = ScoreSettings::default();
        let periods = [good(), bad(), good()];
        let one = total(&periods, 1, &settings);
        close_to(total(&periods, 4, &settings), one - 0.03);
    }

    #[test]
    fn weight_0_removes_a_metric() {
        type Change = fn(&mut Metrics);
        type Off = fn(&mut ScoreSettings);
        let cases: [(Change, Off); 3] = [
            (|m| m.max_drawdown = 10.0, |s| s.return_drawdown = 0.0),
            (|m| m.sharpe = Some(3.0), |s| s.sharpe = 0.0),
            (|m| m.profit_factor = Some(9.0), |s| s.profit_factor = 0.0),
        ];
        for (change, off) in cases {
            let mut other = good();
            change(&mut other);
            let mut settings = ScoreSettings::default();
            assert!(period(&other, &settings) > period(&good(), &settings));
            off(&mut settings);
            close_to(period(&other, &settings), period(&good(), &settings));
        }
    }

    #[test]
    fn median_and_lower_quartile_are_interpolated() {
        // Profit factors for the period scores -0.75, -0.5, 0, 0.5, 0.75 and 1.
        let p = |score: usize| {
            let factors = [Some(0.25), Some(0.5), Some(1.0), Some(2.0), Some(4.0), None];
            with_factor(factors[score])
        };
        // Input order, median, lower quartile.
        let cases: [(Vec<Metrics>, f64, f64); 4] = [
            (vec![p(3)], 0.5, 0.5),
            // -0.5 and 0.5: a quarter of the way is -0.25.
            (vec![p(3), p(1)], 0.0, -0.25),
            // -0.75, -0.5, 0, 0.5, 1.
            (vec![p(5), p(0), p(3), p(1), p(2)], 0.0, -0.5),
            // -0.75, -0.5, 0, 0.5, 0.75, 1: places 2.5 and 1.25.
            (vec![p(4), p(5), p(0), p(3), p(1), p(2)], 0.25, -0.375),
        ];
        for (periods, median, quartile) in cases {
            for consistency in [0.0, 0.5, 1.0] {
                let settings = ScoreSettings {
                    consistency,
                    ..factor_only()
                };
                let expected = (1.0 - consistency) * median + consistency * quartile;
                close_to(total(&periods, 3, &settings), expected);
            }
        }
    }

    #[test]
    fn training_limits() {
        let filter = Filter::default();
        assert!(training_failures(&[good(), good()], &filter).is_empty());

        let deep = Metrics {
            max_drawdown_pct: 0.305,
            net_profit: -250.0,
            trades: 7,
            ..good()
        };
        let small = Metrics {
            net_profit: 50.0,
            trades: 3,
            ..good()
        };
        assert_eq!(
            training_failures(&[small, deep, idle()], &filter),
            [
                "Trades in training: 10, at least 100 are necessary.",
                "Drawdown in training period 2: 30.50 %, the limit is 25 %.",
                "Training periods with a profit: 1 of 3 (33.3 %), at least 60 % are necessary.",
                "Net profit in training: -200.00, it must be more than 0.",
            ]
        );

        // Exactly at the limits: only the net profit must be above its limit.
        let edge = Filter {
            min_trades: 250,
            max_drawdown_percent: 25.0,
            min_profitable_periods_percent: 60.0,
            min_net_profit: 300.0,
        };
        let limit = Metrics {
            max_drawdown_pct: 0.25,
            ..good()
        };
        let zero = Metrics {
            net_profit: 0.0,
            ..good()
        };
        assert_eq!(
            training_failures(&[limit, good(), good(), zero, zero], &edge),
            ["Net profit in training: 300.00, it must be more than 300."]
        );
    }

    #[test]
    fn validation_limits() {
        let filter = ValidationFilter::default();
        assert!(validation_failures(&good(), &filter).is_empty());
        // No losing trade passes the profit factor.
        assert!(validation_failures(&excellent(), &filter).is_empty());

        let weak = Metrics {
            net_profit: -12.5,
            max_drawdown_pct: 0.4,
            profit_factor: Some(0.8),
            trades: 4,
            ..good()
        };
        assert_eq!(
            validation_failures(&weak, &filter),
            [
                "Trades in validation: 4, at least 10 are necessary.",
                "Drawdown in validation: 40.00 %, the limit is 25 %.",
                "Net profit in validation: -12.50, it must be more than 0.",
                "Profit factor in validation: 0.80, at least 1 is necessary.",
            ]
        );
        assert_eq!(
            validation_failures(&idle(), &filter),
            [
                "Trades in validation: 0, at least 10 are necessary.",
                "Net profit in validation: 0.00, it must be more than 0.",
                "Profit factor in validation: none without trades, at least 1 is necessary.",
            ]
        );
        let edge = Metrics {
            max_drawdown_pct: 0.25,
            profit_factor: Some(1.0),
            trades: 10,
            ..good()
        };
        assert!(validation_failures(&edge, &filter).is_empty());
    }

    #[test]
    fn warnings_name_the_periods_with_few_trades() {
        let settings = Settings::default();
        let trades = |trades| Metrics { trades, ..good() };
        assert!(warnings(&[trades(30)], Some(&trades(30)), &settings).is_empty());
        assert!(warnings(&[trades(30)], None, &settings).is_empty());
        assert_eq!(
            warnings(
                &[trades(12), trades(80), trades(0)],
                Some(&trades(29)),
                &settings
            ),
            [
                "Fewer than 30 trades in training: period 1 has 12, period 3 has 0.",
                "Fewer than 30 trades in validation: 29.",
            ]
        );
    }
}
