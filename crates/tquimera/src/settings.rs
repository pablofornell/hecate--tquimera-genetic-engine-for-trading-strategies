//! All the settings of a run. The file is TOML; every value has a default.
use crate::{Error, Result};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub seed: u64,
    pub split: SplitSettings,
    pub costs: Costs,
    pub account: Account,
    pub blocks: BlockSettings,
    pub score: ScoreSettings,
    pub training_filter: Filter,
    pub validation_filter: ValidationFilter,
    pub evolution: EvolutionSettings,
    pub databank: DatabankSettings,
}

/// Percentages, or exact dates. Dates win: both dates or none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SplitSettings {
    pub training_percent: f64,
    pub validation_percent: f64,
    pub test_percent: f64,
    /// First day of validation, `YYYY-MM-DD`, UTC.
    pub validation_from: Option<String>,
    /// First day of the final test, `YYYY-MM-DD`, UTC.
    pub test_from: Option<String>,
    /// Length of a training period in months.
    pub period_months: u32,
}

impl Default for SplitSettings {
    fn default() -> Self {
        Self {
            training_percent: 60.0,
            validation_percent: 20.0,
            test_percent: 20.0,
            validation_from: None,
            test_from: None,
            period_months: 12,
        }
    }
}

/// Costs of the broker. All are 0 by default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Costs {
    /// Full spread, in price units (0.30 is 0.30 USD for gold).
    pub spread: f64,
    /// Commission of each fill, in basis points of its value.
    pub commission_bps: f64,
    /// Commission of each fill (one side), in cash for one lot.
    pub commission_per_lot: f64,
    /// Units in one lot: 100 ounces for gold.
    pub lot_size: f64,
    /// Slippage of each fill, in basis points.
    pub slippage_bps: f64,
    /// Overnight result in cash for one lot and one night. Negative is a cost.
    pub swap_long_per_lot: f64,
    pub swap_short_per_lot: f64,
    /// The day with three nights, `monday` to `friday`.
    pub triple_swap_day: String,
}

impl Default for Costs {
    fn default() -> Self {
        Self {
            spread: 0.0,
            commission_bps: 0.0,
            commission_per_lot: 0.0,
            lot_size: 100.0,
            slippage_bps: 0.0,
            swap_long_per_lot: 0.0,
            swap_short_per_lot: 0.0,
            triple_swap_day: "wednesday".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Account {
    pub initial_capital: f64,
    /// Cash value of each trade. No compounding.
    pub trade_value: f64,
}

impl Default for Account {
    fn default() -> Self {
        Self {
            initial_capital: 10_000.0,
            trade_value: 10_000.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Long,
    Short,
    /// Long and short, each with its own rules.
    Both,
}

/// The search space. An empty list switches the block off.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BlockSettings {
    pub direction: Direction,
    pub max_entry_conditions: usize,
    /// 0: no exit rules, only stop and target.
    pub max_exit_conditions: usize,
    /// Price fields: `open`, `high`, `low`, `close`.
    pub prices: Vec<String>,
    pub sma_periods: Vec<u32>,
    pub ema_periods: Vec<u32>,
    pub bollinger_periods: Vec<u32>,
    pub bollinger_mults: Vec<f64>,
    pub donchian_periods: Vec<u32>,
    pub rsi_periods: Vec<u32>,
    pub rsi_levels: Vec<f64>,
    pub stoch_periods: Vec<u32>,
    pub stoch_levels: Vec<f64>,
    pub roc_periods: Vec<u32>,
    pub roc_levels: Vec<f64>,
    /// `[fast, slow]`.
    pub macd_periods: Vec<[u32; 2]>,
    pub macd_signals: Vec<u32>,
    /// ATR as a condition. ATR stops and targets have their own list.
    pub atr_periods: Vec<u32>,
    /// `volume` against its average. Off by itself if the data has no volume.
    pub volume_periods: Vec<u32>,
    pub level_atr_periods: Vec<u32>,
    pub stop_percents: Vec<f64>,
    pub stop_atr_mults: Vec<f64>,
    pub target_percents: Vec<f64>,
    pub target_atr_mults: Vec<f64>,
}

impl Default for BlockSettings {
    fn default() -> Self {
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect();
        Self {
            direction: Direction::Both,
            max_entry_conditions: 3,
            max_exit_conditions: 1,
            prices: words(&["open", "high", "low", "close"]),
            sma_periods: vec![5, 10, 20, 30, 50, 100, 200],
            ema_periods: vec![5, 10, 20, 30, 50, 100, 200],
            bollinger_periods: vec![10, 20, 30, 50],
            bollinger_mults: vec![1.5, 2.0, 2.5],
            donchian_periods: vec![10, 20, 30, 50, 100, 200],
            rsi_periods: vec![5, 7, 9, 14, 21, 28],
            rsi_levels: (2..=16).map(|i| i as f64 * 5.0).collect(),
            stoch_periods: vec![5, 9, 14, 21],
            stoch_levels: (2..=18).map(|i| i as f64 * 5.0).collect(),
            roc_periods: vec![3, 5, 10, 20, 50],
            roc_levels: vec![-5.0, -3.0, -2.0, -1.0, -0.5, 0.0, 0.5, 1.0, 2.0, 3.0, 5.0],
            macd_periods: vec![[5, 35], [8, 21], [12, 26], [19, 39]],
            macd_signals: vec![5, 9],
            atr_periods: vec![7, 14, 30, 50, 100],
            volume_periods: vec![10, 20, 50, 100],
            level_atr_periods: vec![7, 14, 20, 30],
            stop_percents: vec![0.5, 1.0, 1.5, 2.0, 3.0, 5.0],
            stop_atr_mults: vec![1.0, 1.5, 2.0, 3.0, 4.0],
            target_percents: vec![0.5, 1.0, 1.5, 2.0, 3.0, 5.0, 8.0],
            target_atr_mults: vec![1.0, 1.5, 2.0, 3.0, 4.0, 6.0],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScoreSettings {
    /// Weights. 0 removes a metric; at least one must be more than 0.
    pub return_drawdown: f64,
    pub sharpe: f64,
    pub profit_factor: f64,
    /// From 0 to 1: 0 uses only the median period, 1 only the lower quartile.
    pub consistency: f64,
    /// Subtracted for each comparison in the rules.
    pub complexity_penalty: f64,
    /// Fewer trades than this in a training period: penalty and warning.
    pub min_trades_per_period: u32,
    /// Subtracted from the score of a period with no trades; in proportion between.
    pub few_trades_penalty: f64,
}

impl Default for ScoreSettings {
    fn default() -> Self {
        Self {
            return_drawdown: 1.0,
            sharpe: 1.0,
            profit_factor: 1.0,
            consistency: 0.5,
            complexity_penalty: 0.01,
            min_trades_per_period: 30,
            few_trades_penalty: 0.5,
        }
    }
}

/// What a strategy must reach in training to enter the archive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Filter {
    /// In all the periods together.
    pub min_trades: u32,
    /// Worst period, in percent.
    pub max_drawdown_percent: f64,
    /// Share of the periods with a profit, in percent.
    pub min_profitable_periods_percent: f64,
    /// All the periods together, in cash. The strategy must be above it.
    pub min_net_profit: f64,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            min_trades: 100,
            max_drawdown_percent: 25.0,
            min_profitable_periods_percent: 60.0,
            min_net_profit: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ValidationFilter {
    /// A strategy below it fails.
    pub min_trades: u32,
    /// Fewer trades than this: a warning.
    pub warn_trades: u32,
    pub max_drawdown_percent: f64,
    pub min_net_profit: f64,
    pub min_profit_factor: f64,
}

impl Default for ValidationFilter {
    fn default() -> Self {
        Self {
            min_trades: 10,
            warn_trades: 30,
            max_drawdown_percent: 25.0,
            min_net_profit: 0.0,
            min_profit_factor: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EvolutionSettings {
    pub islands: usize,
    /// Strategies in each island.
    pub population: usize,
    /// Generations of the whole run, restarts included.
    pub generations: u32,
    /// Evolution ends when exactly this number of strategies was tested, or after `generations`.
    /// 0: no limit.
    pub max_tested: u64,
    /// Best strategies of an island that pass to the next generation unchanged.
    pub elite: usize,
    pub tournament: usize,
    /// Chance that a child has two parents. Otherwise it is a mutation.
    pub crossover_rate: f64,
    /// Chance that a child of two parents also mutates.
    pub mutation_rate: f64,
    /// New random strategies in each generation, in percent of the island.
    pub immigrants_percent: f64,
    /// Generations between two exchanges. 0: never.
    pub migration_interval: u32,
    /// Best strategies that each island sends to the next one.
    pub migrants: usize,
    /// Generations without a better score before a restart. 0: never.
    pub restart_after: u32,
    /// Largest number of strategies in the archive.
    pub archive: usize,
    /// Best new strategies of each island that can enter the archive after a generation. More
    /// gives a better archive and takes more time (SPEC section 7 has the numbers).
    pub archive_candidates: usize,
    /// Only random strategies, no evolution: the control of the experiments.
    pub random_only: bool,
}

impl Default for EvolutionSettings {
    fn default() -> Self {
        Self {
            islands: 4,
            population: 250,
            generations: 100,
            max_tested: 0,
            elite: 10,
            tournament: 4,
            crossover_rate: 0.6,
            mutation_rate: 0.3,
            immigrants_percent: 5.0,
            migration_interval: 10,
            migrants: 5,
            restart_after: 15,
            archive: 500,
            archive_candidates: 50,
            random_only: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DatabankSettings {
    pub size: usize,
    /// Two strategies with a higher correlation of their equity changes in
    /// training behave the same: only the better one stays, in the archive and in the databank.
    pub max_correlation: f64,
}

impl Default for DatabankSettings {
    fn default() -> Self {
        Self {
            size: 50,
            max_correlation: 0.9,
        }
    }
}

/// `Ok` if the rule holds, else an error that names the setting. NaN fails every range.
fn check(ok: bool, name: &str, rule: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::new(format!("setting {name}: {rule}")))
    }
}

/// Start of a `YYYY-MM-DD` day, UTC, in Unix milliseconds.
fn day_start(name: &str, text: &str) -> Result<i64> {
    // chrono also takes `2020-1-5`: only the exact form is a date here.
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .filter(|d| d.format("%Y-%m-%d").to_string() == text)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|t| t.and_utc().timestamp_millis())
        .ok_or_else(|| {
            Error::new(format!(
                "setting {name}: \"{text}\" is not a date, use YYYY-MM-DD"
            ))
        })
}

impl SplitSettings {
    /// The checks of the split, also used to split the data. With exact dates, gives the starts
    /// of validation and of the final test; with percentages, `None`.
    pub(crate) fn check(&self) -> Result<Option<(i64, i64)>> {
        let percents = [
            ("split.training_percent", self.training_percent),
            ("split.validation_percent", self.validation_percent),
            ("split.test_percent", self.test_percent),
        ];
        for (name, p) in percents {
            check(p > 0.0 && p < 100.0, name, "must be between 0 and 100")?;
        }
        check(
            (1..=1200).contains(&self.period_months),
            "split.period_months",
            "must be from 1 to 1200",
        )?;
        match (&self.validation_from, &self.test_from) {
            (None, None) => {
                let sum: f64 = percents.iter().map(|p| p.1).sum();
                check(
                    (sum - 100.0).abs() < 1e-6,
                    "split.training_percent",
                    &format!("training, validation and test percent add up to {sum}, not 100"),
                )?;
                Ok(None)
            }
            (Some(validation), Some(test)) => {
                let validation = day_start("split.validation_from", validation)?;
                let test = day_start("split.test_from", test)?;
                check(
                    validation < test,
                    "split.test_from",
                    "must be after split.validation_from",
                )?;
                Ok(Some((validation, test)))
            }
            (Some(_), None) => Err(Error::new(
                "setting split.test_from: it is necessary with split.validation_from",
            )),
            (None, Some(_)) => Err(Error::new(
                "setting split.validation_from: it is necessary with split.test_from",
            )),
        }
    }
}

impl Settings {
    /// Reads the TOML text. A value that is not there has its default; an unknown name is an
    /// error. The limits of the numbers are checked by [`Settings::validate`].
    pub fn from_toml(text: &str) -> Result<Self> {
        toml::from_str(text).map_err(|e| Error::new(format!("settings: {e}")))
    }

    pub fn to_toml(&self) -> Result<String> {
        toml::to_string(self).map_err(|e| Error::new(format!("settings: {e}")))
    }

    /// Each number must be in its sensible limits. The first problem is the error.
    /// The rules of the block catalogue are not here: [`crate::blocks`] has them.
    pub fn validate(&self) -> Result<()> {
        // TOML has no larger integer, so the run could not save its settings.
        check(
            i64::try_from(self.seed).is_ok(),
            "seed",
            "must be at most 9223372036854775807",
        )?;
        self.split.check()?;
        self.validate_money()?;
        self.validate_blocks()?;
        self.validate_scores()?;
        self.validate_search()
    }

    fn validate_money(&self) -> Result<()> {
        let c = &self.costs;
        for (name, v) in [
            ("costs.spread", c.spread),
            ("costs.commission_per_lot", c.commission_per_lot),
        ] {
            check((0.0..=1e15).contains(&v), name, "must be from 0 to 1e15")?;
        }
        // The limits of the engine.
        for (name, v) in [
            ("costs.commission_bps", c.commission_bps),
            ("costs.slippage_bps", c.slippage_bps),
        ] {
            check((0.0..=1000.0).contains(&v), name, "must be from 0 to 1000")?;
        }
        for (name, v) in [
            ("costs.swap_long_per_lot", c.swap_long_per_lot),
            ("costs.swap_short_per_lot", c.swap_short_per_lot),
        ] {
            check(
                (-1e15..=1e15).contains(&v),
                name,
                "must be from -1e15 to 1e15",
            )?;
        }
        for (name, v) in [
            ("costs.lot_size", c.lot_size),
            ("account.initial_capital", self.account.initial_capital),
            ("account.trade_value", self.account.trade_value),
        ] {
            check(
                (1e-6..=1e15).contains(&v),
                name,
                "must be from 0.000001 to 1e15",
            )?;
        }
        check(
            ["monday", "tuesday", "wednesday", "thursday", "friday"]
                .contains(&c.triple_swap_day.as_str()),
            "costs.triple_swap_day",
            "must be monday, tuesday, wednesday, thursday or friday",
        )
    }

    fn validate_blocks(&self) -> Result<()> {
        let b = &self.blocks;
        check(
            (1..=20).contains(&b.max_entry_conditions),
            "blocks.max_entry_conditions",
            "must be from 1 to 20",
        )?;
        check(
            b.max_exit_conditions <= 20,
            "blocks.max_exit_conditions",
            "must be from 0 to 20",
        )?;
        check(
            b.prices
                .iter()
                .all(|p| ["open", "high", "low", "close"].contains(&p.as_str())),
            "blocks.prices",
            "can have only open, high, low and close",
        )?;
        // 10000 is the longest period of the engine.
        let period = |p: &u32| (1..=10_000).contains(p);
        for (name, list) in [
            ("blocks.sma_periods", &b.sma_periods),
            ("blocks.ema_periods", &b.ema_periods),
            ("blocks.bollinger_periods", &b.bollinger_periods),
            ("blocks.donchian_periods", &b.donchian_periods),
            ("blocks.rsi_periods", &b.rsi_periods),
            ("blocks.stoch_periods", &b.stoch_periods),
            ("blocks.roc_periods", &b.roc_periods),
            ("blocks.macd_signals", &b.macd_signals),
            ("blocks.atr_periods", &b.atr_periods),
            ("blocks.volume_periods", &b.volume_periods),
            ("blocks.level_atr_periods", &b.level_atr_periods),
        ] {
            check(
                list.iter().all(period),
                name,
                "periods must be from 1 to 10000",
            )?;
        }
        check(
            b.macd_periods.iter().flatten().all(period),
            "blocks.macd_periods",
            "periods must be from 1 to 10000",
        )?;
        for (name, list) in [
            ("blocks.bollinger_mults", &b.bollinger_mults),
            ("blocks.stop_atr_mults", &b.stop_atr_mults),
            ("blocks.target_atr_mults", &b.target_atr_mults),
        ] {
            check(
                list.iter().all(|&m| m > 0.0 && m <= 1000.0),
                name,
                "values must be more than 0 and at most 1000",
            )?;
        }
        for (name, list) in [
            ("blocks.rsi_levels", &b.rsi_levels),
            ("blocks.stoch_levels", &b.stoch_levels),
        ] {
            check(
                list.iter().all(|v| (0.0..=100.0).contains(v)),
                name,
                "values must be from 0 to 100",
            )?;
        }
        check(
            b.roc_levels.iter().all(|v| v.is_finite()),
            "blocks.roc_levels",
            "values must be finite numbers",
        )?;
        // A level 100 % or more under the entry is a price of 0 or less: a long stop and a
        // short target are under the entry.
        for (name, list, below) in [
            (
                "blocks.stop_percents",
                &b.stop_percents,
                b.direction != Direction::Short,
            ),
            (
                "blocks.target_percents",
                &b.target_percents,
                b.direction != Direction::Long,
            ),
        ] {
            check(
                list.iter()
                    .all(|&v| v > 0.0 && v <= 10_000.0 && !(below && v >= 100.0)),
                name,
                "values must be more than 0, and less than 100 where the level is under the entry",
            )?;
        }
        Ok(())
    }

    fn validate_scores(&self) -> Result<()> {
        let s = &self.score;
        let weights = [
            ("score.return_drawdown", s.return_drawdown),
            ("score.sharpe", s.sharpe),
            ("score.profit_factor", s.profit_factor),
        ];
        for (name, v) in weights.into_iter().chain([
            ("score.complexity_penalty", s.complexity_penalty),
            ("score.few_trades_penalty", s.few_trades_penalty),
        ]) {
            check((0.0..=1e6).contains(&v), name, "must be from 0 to 1000000")?;
        }
        check(
            weights.iter().any(|w| w.1 > 0.0),
            "score.return_drawdown",
            "return_drawdown, sharpe and profit_factor cannot all be 0",
        )?;
        check(
            (0.0..=1.0).contains(&s.consistency),
            "score.consistency",
            "must be from 0 to 1",
        )?;

        let (t, v) = (&self.training_filter, &self.validation_filter);
        for (name, p) in [
            (
                "training_filter.max_drawdown_percent",
                t.max_drawdown_percent,
            ),
            (
                "validation_filter.max_drawdown_percent",
                v.max_drawdown_percent,
            ),
        ] {
            check(
                p > 0.0 && p <= 100.0,
                name,
                "must be more than 0 and at most 100",
            )?;
        }
        check(
            (0.0..=100.0).contains(&t.min_profitable_periods_percent),
            "training_filter.min_profitable_periods_percent",
            "must be from 0 to 100",
        )?;
        for (name, p) in [
            ("training_filter.min_net_profit", t.min_net_profit),
            ("validation_filter.min_net_profit", v.min_net_profit),
        ] {
            check(p.is_finite(), name, "must be a finite number")?;
        }
        check(
            (0.0..=1e6).contains(&v.min_profit_factor),
            "validation_filter.min_profit_factor",
            "must be from 0 to 1000000",
        )
    }

    fn validate_search(&self) -> Result<()> {
        let e = &self.evolution;
        check(
            (1..=1000).contains(&e.islands),
            "evolution.islands",
            "must be from 1 to 1000",
        )?;
        check(
            (2..=1_000_000).contains(&e.population),
            "evolution.population",
            "must be from 2 to 1000000",
        )?;
        check(
            e.generations >= 1,
            "evolution.generations",
            "must be at least 1",
        )?;
        // As for the seed: TOML has no larger integer.
        check(
            i64::try_from(e.max_tested).is_ok(),
            "evolution.max_tested",
            "must be at most 9223372036854775807",
        )?;
        check(
            (1..=e.population).contains(&e.tournament),
            "evolution.tournament",
            "must be from 1 to the population",
        )?;
        for (name, v) in [
            ("evolution.crossover_rate", e.crossover_rate),
            ("evolution.mutation_rate", e.mutation_rate),
        ] {
            check((0.0..=1.0).contains(&v), name, "must be from 0 to 1")?;
        }
        check(
            (0.0..=100.0).contains(&e.immigrants_percent),
            "evolution.immigrants_percent",
            "must be from 0 to 100",
        )?;
        // Rounded up, so that no way of rounding the immigrants can overfill an island.
        let immigrants = (e.population as f64 * e.immigrants_percent / 100.0).ceil() as usize;
        check(
            e.elite
                .saturating_add(immigrants)
                .saturating_add(e.migrants)
                <= e.population,
            "evolution.population",
            "elite, immigrants and migrants together are more than the population",
        )?;
        // Else nothing new is tested after generation 0.
        check(
            e.elite < e.population,
            "evolution.elite",
            "must be less than the population",
        )?;
        check(
            (1..=1_000_000).contains(&e.archive),
            "evolution.archive",
            "must be from 1 to 1000000",
        )?;
        check(
            (1..=1_000_000).contains(&e.archive_candidates),
            "evolution.archive_candidates",
            "must be from 1 to 1000000",
        )?;
        check(
            (1..=100_000).contains(&self.databank.size),
            "databank.size",
            "must be from 1 to 100000",
        )?;
        check(
            (0.0..=1.0).contains(&self.databank.max_correlation),
            "databank.max_correlation",
            "must be from 0 to 1",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(settings: &Settings) -> String {
        settings.validate().unwrap_err().to_string()
    }

    #[test]
    fn empty_text_is_the_defaults_and_they_round_trip() {
        let empty = Settings::from_toml("").unwrap();
        assert_eq!(empty, Settings::default());
        empty.validate().unwrap();
        let mut other = Settings {
            seed: i64::MAX as u64,
            ..Settings::default()
        };
        other.split.validation_from = Some("2020-01-01".into());
        other.split.test_from = Some("2021-01-01".into());
        other.blocks.direction = Direction::Short;
        other.blocks.sma_periods.clear();
        other.costs.swap_long_per_lot = -0.1 - 0.2;
        other.validate().unwrap();
        for settings in [empty, other] {
            let text = settings.to_toml().unwrap();
            assert_eq!(Settings::from_toml(&text).unwrap(), settings, "{text}");
        }
        // A whole number is good for a decimal setting.
        let s = Settings::from_toml("[split]\ntraining_percent = 60").unwrap();
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn an_unknown_name_is_named() {
        for (text, name) in [
            ("sead = 1", "sead"),
            ("[split]\ntrain_percent = 60", "train_percent"),
            ("[evolutions]\nislands = 2", "evolutions"),
        ] {
            let m = Settings::from_toml(text).unwrap_err().to_string();
            assert!(m.contains("unknown") && m.contains(name), "{m}");
        }
    }

    /// Every number of the default settings, so a new setting cannot be forgotten here.
    #[test]
    fn every_number_refuses_nan_or_a_negative() {
        let base: toml::Table = Settings::default().to_toml().unwrap().parse().unwrap();
        let mut tried = 0;
        for (section, value) in &base {
            let Some(fields) = value.as_table() else {
                continue;
            };
            for (key, value) in fields {
                let name = format!("{section}.{key}");
                let first = value.as_array().and_then(|a| a.first()).unwrap_or(value);
                let bad = match first {
                    toml::Value::Float(_) => toml::Value::Float(f64::NAN),
                    toml::Value::Integer(_) | toml::Value::Array(_) => toml::Value::Integer(-1),
                    _ => continue,
                };
                let bad = match (value, first) {
                    (toml::Value::Array(_), toml::Value::Array(_)) => {
                        toml::Value::Array(vec![toml::Value::Array(vec![bad.clone(), bad])])
                    }
                    (toml::Value::Array(_), _) => toml::Value::Array(vec![bad]),
                    _ => bad,
                };
                let mut table = base.clone();
                table[section].as_table_mut().unwrap()[key] = bad;
                let text = toml::to_string(&table).unwrap();
                let (m, expected) = match Settings::from_toml(&text) {
                    // An unsigned integer refuses -1 at once; the error shows the line.
                    Err(e) => (e.to_string(), key),
                    Ok(s) => (message(&s), &name),
                };
                assert!(m.contains(expected.as_str()), "{name}: {m}");
                tried += 1;
            }
        }
        assert!(tried > 60, "{tried}");
    }

    #[test]
    fn impossible_values_name_the_setting() {
        type Change = fn(&mut Settings);
        let cases: &[(&str, Change)] = &[
            ("seed", |s| s.seed = 1 << 63),
            ("split.training_percent", |s| s.split.training_percent = 0.0),
            ("split.test_percent", |s| s.split.test_percent = -20.0),
            ("add up", |s| s.split.test_percent = 19.0),
            ("split.period_months", |s| s.split.period_months = 0),
            ("split.test_from", |s| {
                s.split.validation_from = Some("2020-01-01".into())
            }),
            ("split.validation_from", |s| {
                s.split.test_from = Some("2020-01-01".into())
            }),
            ("split.validation_from", |s| {
                s.split.validation_from = Some("2020-1-01".into());
                s.split.test_from = Some("2021-01-01".into());
            }),
            ("split.test_from", |s| {
                s.split.validation_from = Some("2020-01-01".into());
                s.split.test_from = Some("2021-02-29".into());
            }),
            ("split.test_from", |s| {
                s.split.validation_from = Some("2021-01-01".into());
                s.split.test_from = Some("2021-01-01".into());
            }),
            ("costs.spread", |s| s.costs.spread = -0.1),
            ("costs.commission_bps", |s| s.costs.commission_bps = 1001.0),
            ("costs.lot_size", |s| s.costs.lot_size = 0.0),
            ("costs.swap_short_per_lot", |s| {
                s.costs.swap_short_per_lot = f64::NEG_INFINITY
            }),
            ("costs.triple_swap_day", |s| {
                s.costs.triple_swap_day = "sunday".into()
            }),
            ("account.initial_capital", |s| {
                s.account.initial_capital = 0.0
            }),
            ("account.trade_value", |s| s.account.trade_value = 0.0),
            ("blocks.max_entry_conditions", |s| {
                s.blocks.max_entry_conditions = 0
            }),
            ("blocks.max_exit_conditions", |s| {
                s.blocks.max_exit_conditions = 21
            }),
            ("blocks.prices", |s| s.blocks.prices = vec!["volume".into()]),
            ("blocks.sma_periods", |s| s.blocks.sma_periods = vec![5, 0]),
            ("blocks.macd_periods", |s| {
                s.blocks.macd_periods = vec![[12, 0]]
            }),
            ("blocks.bollinger_mults", |s| {
                s.blocks.bollinger_mults = vec![0.0]
            }),
            ("blocks.rsi_levels", |s| s.blocks.rsi_levels = vec![101.0]),
            ("blocks.stoch_levels", |s| {
                s.blocks.stoch_levels = vec![-5.0]
            }),
            ("blocks.roc_levels", |s| {
                s.blocks.roc_levels = vec![f64::INFINITY]
            }),
            ("blocks.stop_percents", |s| {
                s.blocks.stop_percents = vec![100.0]
            }),
            ("blocks.target_percents", |s| {
                s.blocks.target_percents = vec![0.0]
            }),
            ("blocks.target_atr_mults", |s| {
                s.blocks.target_atr_mults = vec![-1.0]
            }),
            ("score.return_drawdown", |s| {
                s.score.return_drawdown = 0.0;
                s.score.sharpe = 0.0;
                s.score.profit_factor = 0.0;
            }),
            ("score.sharpe", |s| s.score.sharpe = -1.0),
            ("score.consistency", |s| s.score.consistency = 1.1),
            ("score.complexity_penalty", |s| {
                s.score.complexity_penalty = -0.01
            }),
            ("score.few_trades_penalty", |s| {
                s.score.few_trades_penalty = f64::INFINITY
            }),
            ("training_filter.max_drawdown_percent", |s| {
                s.training_filter.max_drawdown_percent = 0.0
            }),
            ("training_filter.min_profitable_periods_percent", |s| {
                s.training_filter.min_profitable_periods_percent = 101.0
            }),
            ("validation_filter.max_drawdown_percent", |s| {
                s.validation_filter.max_drawdown_percent = -1.0
            }),
            ("validation_filter.min_profit_factor", |s| {
                s.validation_filter.min_profit_factor = -1.0
            }),
            ("evolution.islands", |s| s.evolution.islands = 0),
            ("evolution.population", |s| s.evolution.population = 0),
            ("evolution.generations", |s| s.evolution.generations = 0),
            ("evolution.max_tested", |s| s.evolution.max_tested = 1 << 63),
            ("evolution.tournament", |s| s.evolution.tournament = 0),
            ("evolution.tournament", |s| s.evolution.tournament = 251),
            ("evolution.crossover_rate", |s| {
                s.evolution.crossover_rate = 1.5
            }),
            ("evolution.mutation_rate", |s| {
                s.evolution.mutation_rate = -0.5
            }),
            ("evolution.immigrants_percent", |s| {
                s.evolution.immigrants_percent = 101.0
            }),
            // 250 - 13 immigrants - 5 migrants leave room for 232 elites.
            ("evolution.population", |s| s.evolution.elite = 233),
            ("evolution.population", |s| s.evolution.migrants = 228),
            ("evolution.population", |s| s.evolution.elite = usize::MAX),
            ("evolution.elite", |s| {
                s.evolution.elite = 250;
                s.evolution.immigrants_percent = 0.0;
                s.evolution.migrants = 0;
            }),
            ("evolution.archive", |s| s.evolution.archive = 0),
            ("evolution.archive_candidates", |s| {
                s.evolution.archive_candidates = 0
            }),
            ("databank.size", |s| s.databank.size = 0),
            ("databank.max_correlation", |s| {
                s.databank.max_correlation = 1.01
            }),
            ("databank.max_correlation", |s| {
                s.databank.max_correlation = -0.1
            }),
        ];
        for (name, change) in cases {
            let mut settings = Settings::default();
            change(&mut settings);
            let m = message(&settings);
            assert!(m.contains(name), "{name}: {m}");
        }
    }

    #[test]
    fn limits_that_are_permitted() {
        let mut s = Settings::default();
        s.evolution.elite = 232;
        s.databank.max_correlation = 1.0;
        s.score.sharpe = 0.0;
        s.blocks.max_exit_conditions = 0;
        s.validate().unwrap();
        // Only long: a target far above the entry is possible.
        s.blocks.direction = Direction::Long;
        s.blocks.target_percents = vec![150.0];
        s.validate().unwrap();
        // With dates the percentages are not used, so their sum is free.
        s.split.training_percent = 90.0;
        s.split.validation_from = Some("2020-01-01".into());
        s.split.test_from = Some("2021-01-01".into());
        s.validate().unwrap();
    }
}
