//! The proof experiments. The rules are in `docs/EXPERIMENTS.md`; the code only runs them.
//!
//! One JSON file per experiment and seed goes to a folder, so several processes can share the
//! seeds, and a finished seed is not made again. All the files of a folder are from the same
//! code, settings and data.
use std::fs;
use std::ops::RangeInclusive;
use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::blocks::Catalogue;
use crate::data::{load, Dataset, Split};
use crate::databank::{self, Counters};
use crate::evaluator::{Evaluator, Fvbe};
use crate::evolution::{step, State};
use crate::formula::formula;
use crate::operators::random;
use crate::rng::Rng;
use crate::run::{at, hash, read, write};
use crate::score::{period, total, training_failures, validation_failures};
use crate::settings::ValidationFilter;
use crate::{formula, Error, Metrics, Result, Settings, Strategy};

pub mod prices;
mod report;

pub use report::report;

/// The seeds of the rules.
pub const SEEDS: RangeInclusive<u64> = 1..=10;
/// The prices with nothing to find can have more: section D of the rules.
const NULL_SEEDS: RangeInclusive<u64> = 1..=99;
/// The strategies of one run that are compared with the other method.
const TOP: usize = 20;

/// The code that can change a result. The report is not here: it only reads results.
const SOURCES: [&str; 14] = [
    include_str!("blocks.rs"),
    include_str!("data.rs"),
    include_str!("databank.rs"),
    include_str!("evaluator.rs"),
    include_str!("evolution.rs"),
    include_str!("experiment.rs"),
    include_str!("experiment/prices.rs"),
    include_str!("formula.rs"),
    include_str!("operators.rs"),
    include_str!("rng.rs"),
    include_str!("score.rs"),
    include_str!("seen.rs"),
    include_str!("settings.rs"),
    include_str!("types.rs"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Experiment {
    /// Evolution against random generation, on the real data.
    Versus,
    /// The same on prices with a planted effect.
    Planted,
    /// Evolution on random walks.
    Walk,
    /// Evolution on shuffles of the real candles.
    Shuffle,
}

impl Experiment {
    fn file(self, seed: u64) -> String {
        let name = match self {
            Self::Versus => "versus",
            Self::Planted => "planted",
            Self::Walk => "null-walk",
            Self::Shuffle => "null-shuffle",
        };
        format!("{name}-{seed:02}.json")
    }
}

/// Everything that must be equal in all the results of a folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Setup {
    /// SHA-256 of [`SOURCES`].
    pub(crate) code: String,
    engine: String,
    /// SHA-256 of some results of the backtester: its version does not change with its code.
    pub(crate) engine_check: String,
    /// From [`common`].
    settings: Settings,
    /// SHA-256 of the training and validation candles of the data file.
    data_hash: String,
    split: Split,
}

/// A result file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct SeedResult {
    /// SHA-256 of the JSON of `setup`.
    hash: String,
    setup: Setup,
    experiment: Experiment,
    seed: u64,
    /// SHA-256 of the candles that this run used.
    prices: String,
    evolution: Search,
    /// Only against evolution.
    random: Option<Search>,
    /// Only for the planted effect.
    planted_rule: Option<RuleResult>,
}

/// The result of one search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Search {
    counters: Counters,
    /// Strategies in the archive. All of them are validated.
    archive: usize,
    /// Best training score of the archive.
    best: Option<f64>,
    /// How many of the archive pass the validation filter of the settings. The size of the
    /// databank is no limit here.
    passed_validation: usize,
    /// The best strategies by training score after the similarity rule. Validation removes none.
    top: Vec<TopStrategy>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct TopStrategy {
    id: String,
    formula: String,
    /// Total score.
    training: f64,
    /// Period score.
    validation: f64,
    passes_validation: bool,
    validation_metrics: Metrics,
}

/// The planted rule alone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct RuleResult {
    formula: String,
    training: Vec<Metrics>,
    validation: Metrics,
    training_score: f64,
    validation_score: f64,
    /// Limits of the filters that it does not reach.
    failures: Vec<String>,
}

/// Runs one experiment with some of the seeds, and writes a result file for each. `log` gets
/// the progress.
///
/// The seed, `evolution.random_only` and `evolution.generations` of `settings` are not used.
pub fn run(
    experiment: Experiment,
    data: &Path,
    settings: &Settings,
    seeds: RangeInclusive<u64>,
    out: &Path,
    log: &mut dyn FnMut(&str),
) -> Result<()> {
    let possible = match experiment {
        Experiment::Versus | Experiment::Planted => SEEDS,
        Experiment::Walk | Experiment::Shuffle => NULL_SEEDS,
    };
    if seeds.is_empty() || !possible.contains(seeds.start()) || !possible.contains(seeds.end()) {
        return Err(Error::new(format!(
            "the seeds of this experiment are {} to {}",
            possible.start(),
            possible.end()
        )));
    }
    let settings = common(settings.clone());
    settings.validate()?;
    if settings.evolution.max_tested == 0 {
        return Err(Error::new(
            "setting evolution.max_tested: an experiment needs it, 0 is no limit",
        ));
    }

    let source = load(data, &settings)?;
    let bench = Bench {
        catalogue: Catalogue::new(&settings.blocks, source.has_volume)?,
        evaluator: Fvbe::new(&settings.costs, &settings.account)?,
        settings,
    };
    let setup = bench.setup(&source)?;
    let hash = hash(&json(&setup)?);
    fs::create_dir_all(out).map_err(|e| at(out, e))?;
    let finished = read_results(out)?;
    if let Some(other) = finished.iter().find(|r| r.hash != hash) {
        return Err(at(
            &out.join(other.experiment.file(other.seed)),
            "this result has another code, other settings or other data: use an empty folder",
        ));
    }

    for seed in seeds {
        let file = experiment.file(seed);
        if finished
            .iter()
            .any(|r| (r.experiment, r.seed) == (experiment, seed))
        {
            log(&format!("{file}: finished before"));
            continue;
        }
        let made = match experiment {
            Experiment::Versus => None,
            Experiment::Planted => Some(prices::planted(&source)?),
            Experiment::Walk => Some(prices::walk(&source, seed)?),
            Experiment::Shuffle => Some(prices::shuffle(&source, seed)?),
        };
        let dataset = made.as_ref().unwrap_or(&source);
        let mut search = |random_only: bool| {
            let start = Instant::now();
            let result = bench.search(dataset, seed, random_only)?;
            log(&format!(
                "{file}: {}, {} strategies tested in {:.0} s",
                if random_only { "random" } else { "evolution" },
                result.counters.tested,
                start.elapsed().as_secs_f64()
            ));
            Ok::<_, Error>(result)
        };
        let evolution = search(false)?;
        let random = match experiment {
            Experiment::Versus | Experiment::Planted => Some(search(true)?),
            Experiment::Walk | Experiment::Shuffle => None,
        };
        let planted_rule = match experiment {
            Experiment::Planted => Some(bench.rule(dataset, prices::planted_rule())?),
            _ => None,
        };
        let result = SeedResult {
            hash: hash.clone(),
            setup: setup.clone(),
            experiment,
            seed,
            prices: dataset.hash.clone(),
            evolution,
            random,
            planted_rule,
        };
        write(&out.join(file), &json(&result)?)?;
    }
    Ok(())
}

/// Without the settings that belong to one search, and without a limit of the generations: only
/// `evolution.max_tested` may end a search here.
fn common(mut settings: Settings) -> Settings {
    settings.seed = 0;
    settings.evolution.random_only = false;
    settings.evolution.generations = u32::MAX;
    settings
}

/// What all the searches of one process share.
pub(crate) struct Bench {
    pub(crate) settings: Settings,
    pub(crate) catalogue: Catalogue,
    pub(crate) evaluator: Fvbe,
}

impl Bench {
    pub(crate) fn setup(&self, source: &Dataset) -> Result<Setup> {
        let strategies: Vec<Strategy> = (0..200)
            .map(|i| random(&self.catalogue, &mut Rng::stream(1, &[i])))
            .collect();
        let candles = fvbe_engine::data::synthetic(4_000, 1);
        let windows = [0..2_000, 2_000..4_000];
        let check = self.evaluator.metrics(&candles, &strategies, &windows)?;
        Ok(Setup {
            code: hash(SOURCES.concat().as_bytes()),
            engine: databank::ENGINE.into(),
            engine_check: hash(&json(&check)?),
            settings: self.settings.clone(),
            data_hash: source.hash.clone(),
            split: source.split.clone(),
        })
    }

    fn search(&self, dataset: &Dataset, seed: u64, random_only: bool) -> Result<Search> {
        let mut settings = self.settings.clone();
        settings.seed = seed;
        settings.evolution.random_only = random_only;
        let mut state = State::new(&[]);
        while !state.is_over(&settings.evolution) {
            let before = state.counters().tested;
            step(
                &mut state,
                &dataset.training,
                &self.evaluator,
                &self.catalogue,
                &settings,
            )?;
            // The two methods must test the same number.
            if state.counters().tested == before {
                return Err(Error::new(format!(
                    "the search space has too few strategies: {before} tested, \
                     evolution.max_tested is {}",
                    settings.evolution.max_tested
                )));
            }
        }
        self.examine(&state, dataset, &settings)
    }

    fn examine(&self, state: &State, dataset: &Dataset, settings: &Settings) -> Result<Search> {
        // The complete archive, for the top and for the number that passes.
        let mut open = settings.clone();
        open.validation_filter = everything_passes();
        open.databank.size = state.archive().len().max(1);
        let list = databank::build(
            state.archive(),
            state.counters(),
            dataset,
            &self.evaluator,
            &open,
        )?;
        if list.strategies.len() != state.archive().len() {
            return Err(Error::new(format!(
                "{} of the {} strategies of the archive were validated, all are necessary",
                list.strategies.len(),
                state.archive().len()
            )));
        }
        let passes = |m: &Metrics| validation_failures(m, &settings.validation_filter).is_empty();
        let passed = list
            .strategies
            .iter()
            .filter(|r| passes(&r.validation.metrics));
        let passed_validation = passed.count();
        let top = list.strategies.iter().take(TOP).map(|r| TopStrategy {
            id: r.id.clone(),
            formula: r.formula.clone(),
            training: r.score,
            validation: period(&r.validation.metrics, &settings.score),
            passes_validation: passes(&r.validation.metrics),
            validation_metrics: r.validation.metrics,
        });
        Ok(Search {
            counters: state.counters(),
            archive: state.archive().len(),
            best: state.archive().first().map(|i| i.score),
            passed_validation,
            top: top.collect(),
        })
    }

    /// One strategy alone, with the costs of the settings.
    fn rule(&self, dataset: &Dataset, strategy: Strategy) -> Result<RuleResult> {
        let settings = &self.settings;
        let one = std::slice::from_ref(&strategy);
        let first = |rows: Vec<Vec<Metrics>>| rows.into_iter().flatten().collect::<Vec<_>>();
        let (training, validation) = (&dataset.training, &dataset.validation);
        let training = first(
            self.evaluator
                .metrics(&training.candles, one, &training.windows)?,
        );
        let window = validation.window.clone();
        let validation = self
            .evaluator
            .detail(&validation.candles, &strategy, window)?
            .metrics;
        let mut failures = training_failures(&training, &settings.training_filter);
        failures.extend(validation_failures(
            &validation,
            &settings.validation_filter,
        ));
        Ok(RuleResult {
            formula: formula(&strategy),
            training_score: total(&training, formula::conditions(&strategy), &settings.score),
            validation_score: period(&validation, &settings.score),
            training,
            validation,
            failures,
        })
    }
}

/// Also without trades, and with any loss. `Settings::validate` refuses these limits, so no user
/// can have this filter by accident.
fn everything_passes() -> ValidationFilter {
    ValidationFilter {
        min_trades: 0,
        max_drawdown_percent: f64::INFINITY,
        // A result must be above it, and minus infinity is not above itself. No number is at or
        // below NaN.
        min_net_profit: f64::NAN,
        min_profit_factor: 0.0,
        ..ValidationFilter::default()
    }
}

fn json(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec_pretty(value).map_err(|e| Error::new(format!("experiment: {e}")))
}

/// All the result files of a folder, in the order of their names.
fn read_results(dir: &Path) -> Result<Vec<SeedResult>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| at(dir, e))? {
        let path = entry.map_err(|e| at(dir, e))?.path();
        if path.extension().is_some_and(|e| e == "json") {
            paths.push(path);
        }
    }
    paths.sort();
    paths
        .iter()
        .map(|path| {
            let result: SeedResult =
                serde_json::from_slice(&read(path)?).map_err(|e| at(path, e))?;
            // A copied or edited file would count as another seed.
            let name = result.experiment.file(result.seed);
            if path.file_name().is_none_or(|n| n != name.as_str())
                || hash(&json(&result.setup)?) != result.hash
            {
                return Err(at(path, "the file is not as the experiment wrote it"));
            }
            Ok(result)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_open_filter_lets_everything_pass() {
        let worst = Metrics {
            net_profit: f64::NEG_INFINITY,
            max_drawdown: f64::INFINITY,
            max_drawdown_pct: f64::INFINITY,
            sharpe: Some(-1e9),
            profit_factor: Some(0.0),
            win_rate: Some(0.0),
            trades: 1,
        };
        let idle = Metrics {
            net_profit: 0.0,
            max_drawdown: 0.0,
            max_drawdown_pct: 0.0,
            sharpe: None,
            profit_factor: None,
            win_rate: None,
            trades: 0,
        };
        let large = Metrics {
            net_profit: -1e300,
            max_drawdown_pct: 1e300,
            ..worst
        };
        for metrics in [worst, idle, large] {
            let failures = validation_failures(&metrics, &everything_passes());
            assert_eq!(failures, Vec::<String>::new());
            assert!(!validation_failures(&metrics, &ValidationFilter::default()).is_empty());
        }
    }
}
