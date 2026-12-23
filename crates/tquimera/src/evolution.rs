//! One generation after the other (SPEC section 7). Nothing here can see a validation result.
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::blocks::Catalogue;
use crate::data::Training;
use crate::databank::{similar_each, training_details, Counters, Series};
use crate::evaluator::Evaluator;
use crate::formula::{canonical, conditions, formula, named};
use crate::operators::{crossover, mutate, random};
use crate::rng::Rng;
use crate::score::{total, training_failures};
use crate::seen::{count, Ids, Sketches};
use crate::settings::EvolutionSettings;
use crate::types::{Individual, Method, Origin, Parent};
use crate::{Error, Result, Settings, Strategy};

/// Tries to find a random strategy that is not in the island. Only a search space with few
/// strategies needs more than a few; then the island stays smaller.
const TRIES: usize = 20;

/// The first number of each random stream, so that two uses never share one.
#[derive(Clone, Copy)]
enum Purpose {
    /// Generation 0, restarts and immigrants.
    Random = 1,
    Child = 2,
    /// In the place of a child that is already in the island.
    Copy = 3,
    /// In the place of a strategy that behaves like a better one.
    Similar = 4,
}

/// Everything that the next generation needs, except the ids of [`State::load_ids`]. What is not
/// in the JSON and not loaded is calculated again.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct State {
    /// Generations made. Also the number of the next one, because the first is 0.
    generation: u32,
    /// Restarts made.
    restart: u32,
    /// Best score since the last restart.
    best: Option<f64>,
    /// Generations since `best` changed.
    stale: u32,
    counters: Counters,
    /// The strategies of the user, for generation 0. Empty after it.
    waiting: Vec<Strategy>,
    /// Their results. Empty before generation 0.
    provided: Vec<ProvidedResult>,
    /// The last generation, each island with its best strategy first.
    islands: Vec<Vec<Individual>>,
    /// Best first. No two are similar.
    archive: Vec<Individual>,
    /// The daily series of each strategy of the archive. Empty after a resume.
    #[serde(skip)]
    series: Vec<Series>,
    /// The ids of the tested strategies, until there are too many. Not in the JSON: they have
    /// their own file.
    #[serde(skip)]
    ids: Ids,
    /// They count the different strategies when the ids are too many. Older folders do not have
    /// them: such a run cannot continue, but it can be shown.
    #[serde(default)]
    sketches: Sketches,
}

/// What a strategy of the user did in training.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProvidedResult {
    pub id: String,
    pub formula: String,
    pub score: f64,
    /// The limits of the training filter that it does not reach. Empty: it passes.
    pub failures: Vec<String>,
}

/// The run after a generation.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Progress {
    /// Generations made, from 1.
    pub generation: u32,
    /// Generations of the whole run.
    pub generations: u32,
    pub restarts: u32,
    /// Best training score since the last restart.
    pub best: f64,
    /// Generations since `best` changed.
    pub stale: u32,
    /// Strategies in the archive, and the score of the best one.
    pub archive: usize,
    pub archive_best: Option<f64>,
    pub counters: Counters,
}

impl State {
    /// The provided strategies must pass [`Catalogue::check`]. Two with the same id count as one.
    pub fn new(provided: &[Strategy]) -> Self {
        let mut ids = HashSet::new();
        Self {
            waiting: provided
                .iter()
                .map(|s| named(canonical(s)))
                .filter(|s| ids.insert(s.name.clone()))
                .collect(),
            ..Self::default()
        }
    }

    /// Generations made.
    pub fn generation(&self) -> u32 {
        self.generation
    }

    pub fn counters(&self) -> Counters {
        self.counters
    }

    /// The results of the provided strategies, in the order of the user. Two with the same id are
    /// one. Empty before the first generation.
    pub fn provided(&self) -> &[ProvidedResult] {
        &self.provided
    }

    /// Number of provided strategies that generation 0 will test.
    pub(crate) fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// All the generations are made, or `max_tested` strategies are tested.
    pub fn is_over(&self, settings: &EvolutionSettings) -> bool {
        self.generation >= settings.generations || self.tests_left(settings) == 0
    }

    fn tests_left(&self, settings: &EvolutionSettings) -> usize {
        match settings.max_tested {
            0 => usize::MAX,
            max => usize::try_from(max.saturating_sub(self.counters.tested)).unwrap_or(usize::MAX),
        }
    }

    /// The best strategies that pass the training filter and behave differently, best first.
    pub fn archive(&self) -> &[Individual] {
        &self.archive
    }

    /// The last generation, each island with its best strategy first.
    pub fn islands(&self) -> &[Vec<Individual>] {
        &self.islands
    }

    /// The tested ids that [`State::ids_saved`] has not confirmed, in the order of the tests.
    pub(crate) fn unsaved_ids(&self) -> &[u64] {
        self.ids.unsaved()
    }

    pub(crate) fn ids_saved(&mut self) {
        self.ids.saved();
    }

    /// Number of ids that the file must have for this state, with the unsaved ones. `None`: the
    /// different strategies are only estimated now, and the file has no use.
    pub(crate) fn ids_in_file(&self) -> Option<u64> {
        (!self.counters.estimated).then_some(self.counters.distinct)
    }

    /// Completes a state from a checkpoint: all the ids tested before it, if it needs them.
    pub(crate) fn load_ids(&mut self, ids: impl Iterator<Item = u64>) -> Result<()> {
        let Some(expected) = self.ids_in_file() else {
            return Ok(());
        };
        let found = self.ids.load(ids);
        if found != expected {
            return Err(Error::new(format!(
                "{found} different ids for {expected} tested strategies"
            )));
        }
        Ok(())
    }

    /// The strategies of a generation that can enter the archive, by rank. `passing` are the
    /// tested ones that pass the training filter.
    fn candidates<'t>(
        &self,
        mut passing: Vec<&'t Individual>,
        settings: &EvolutionSettings,
    ) -> Vec<&'t Individual> {
        let full = self.archive.len() >= settings.archive;
        let worst = self.archive.last().filter(|_| full).map(|i| i.score);
        let mut places = vec![settings.archive_candidates; settings.islands];
        // The best score of each behavior.
        let mut behaviors = HashMap::new();
        for i in &self.archive {
            behaviors.entry(behavior(i)).or_insert(i.score);
        }
        passing.sort_by(|a, b| rank(a, b));
        passing.retain(|i| {
            let place = &mut places[i.origin.island as usize];
            if *place == 0 || worst.is_some_and(|w| i.score <= w) {
                return false;
            }
            // A copy that is not better must not take a place: the archive would refuse it. A
            // better one has simpler rules, and takes the place of the archived one.
            let behavior = behavior(i);
            if behaviors.get(&behavior).is_some_and(|&s| s >= i.score) {
                return false;
            }
            behaviors.insert(behavior, i.score);
            *place -= 1;
            true
        });
        passing
    }

    /// Puts a candidate in the archive if no better one is similar. The similar ones that are
    /// worse go out.
    fn admit(&mut self, candidate: &Individual, series: Series, settings: &Settings) {
        let max = settings.databank.max_correlation;
        let better = |a: &Individual| a.score.total_cmp(&candidate.score).is_ge();
        let border = self.archive.partition_point(better);
        if similar_each(&self.series[..border], &series, max).contains(&true) {
            return;
        }
        let out = similar_each(&self.series[border..], &series, max);
        for (i, out) in (border..self.archive.len()).zip(out).rev() {
            if out {
                self.archive.remove(i);
                self.series.remove(i);
            }
        }
        let place = self.archive.partition_point(|a| rank(a, candidate).is_lt());
        self.archive.insert(place, candidate.clone());
        self.series.insert(place, series);
        self.archive.truncate(settings.evolution.archive);
        self.series.truncate(settings.evolution.archive);
    }
}

/// Makes one generation. After an error the state is the same as before.
pub fn step(
    state: &mut State,
    training: &Training,
    evaluator: &(dyn Evaluator + Sync),
    catalogue: &Catalogue,
    settings: &Settings,
) -> Result<Progress> {
    let e = &settings.evolution;
    let left = state.tests_left(e);
    if left == 0 {
        return Err(Error::new(
            "evolution is over: evolution.max_tested strategies are tested",
        ));
    }
    let restarted = e.restart_after > 0 && state.stale >= e.restart_after;
    let generation = state.generation;
    let restart = state.restart + u32::from(restarted);

    let mut islands = if generation == 0 || restarted {
        vec![Vec::new(); e.islands]
    } else {
        let mut islands = state.islands.clone();
        if e.migration_interval > 0 && generation.is_multiple_of(e.migration_interval) {
            migrate(&mut islands, e.migrants);
        }
        islands
    };

    // The islands at the same time: each one has its own random streams and ids.
    let waiting = &state.waiting;
    let (mut makers, new): (Vec<_>, Vec<_>) = islands
        .par_iter_mut()
        .enumerate()
        .map(|(index, island)| {
            let mut maker = Maker {
                catalogue,
                settings,
                generation,
                restart,
                island: index,
                ids: HashSet::new(),
            };
            let provided = waiting.iter().skip(index).step_by(e.islands);
            let new = maker.generation(island, provided);
            // Only the elite stays; the new strategies come after their tests.
            island.truncate(e.elite);
            (maker, new)
        })
        .unzip();
    let mut candidates: Vec<Candidate> = new.into_iter().flatten().collect();
    cut(&mut candidates, left);
    let mut tested = evaluate(candidates, training, evaluator, settings)?;
    share_out(&tested, &mut islands);

    // One time only: the new strategies can again behave like others.
    let mut candidates: Vec<Candidate> = islands
        .par_iter_mut()
        .zip(&mut makers)
        .flat_map_iter(|(island, maker)| {
            let before = island.len();
            keep_unique(island);
            let replaced = before - island.len();
            (0..replaced).filter_map(move |i| maker.random(Purpose::Similar, i))
        })
        .collect();
    cut(&mut candidates, left - tested.len());
    let replacements = evaluate(candidates, training, evaluator, settings)?;
    share_out(&replacements, &mut islands);
    islands.iter_mut().for_each(|i| i.sort_by(rank));
    tested.extend(replacements);

    let provided = state
        .waiting
        .iter()
        .filter_map(|s| tested.iter().find(|i| i.id == s.name))
        .map(|i| ProvidedResult {
            id: i.id.clone(),
            formula: formula(&i.strategy),
            score: i.score,
            failures: training_failures(&i.periods, &settings.training_filter),
        })
        .collect();
    let passes =
        |i: &Individual| training_failures(&i.periods, &settings.training_filter).is_empty();
    let passing: Vec<&Individual> = tested.iter().filter(|i| passes(i)).collect();
    let passing_ids: HashSet<&str> = passing.iter().map(|i| &i.id[..]).collect();
    if state.series.len() != state.archive.len() {
        let archive: Vec<_> = state.archive.iter().collect();
        state.series = all_series(&archive, training, evaluator, settings)?;
    }
    let candidates = state.candidates(passing, e);
    let series = all_series(&candidates, training, evaluator, settings)?;

    // Nothing below can fail.
    // In the thread pool: `admit` shares its work, and to send it from outside each time costs
    // more time than it saves.
    rayon::scope(|_| {
        for (candidate, series) in candidates.into_iter().zip(series) {
            state.admit(candidate, series, settings);
        }
    });
    let new = tested.len() as u64;
    state.counters.tested += new;
    state.counters.backtests += new * training.windows.len() as u64;
    let results = tested.iter().map(|i| {
        let id = u64::from_str_radix(&i.id, 16).expect("an id is 16 hex digits");
        (id, passing_ids.contains(&i.id[..]))
    });
    count(
        &mut state.counters,
        &mut state.ids,
        &mut state.sketches,
        results,
    );

    let best = islands
        .iter()
        .filter_map(|i| i.first())
        .map(|i| i.score)
        .max_by(f64::total_cmp)
        .ok_or_else(|| Error::new("a generation without strategies"))?;
    let record = state.best.filter(|_| !restarted);
    if record.is_none_or(|r| best > r) {
        state.best = Some(best);
        state.stale = 0;
    } else {
        state.stale += 1;
    }
    state.generation += 1;
    state.restart = restart;
    if !state.waiting.is_empty() {
        state.provided = provided;
        state.waiting.clear();
    }
    state.islands = islands;

    Ok(Progress {
        generation: state.generation,
        generations: e.generations,
        restarts: state.restart,
        best: state.best.unwrap_or(best),
        stale: state.stale,
        archive: state.archive.len(),
        archive_best: state.archive.first().map(|i| i.score),
        counters: state.counters,
    })
}

struct Candidate {
    /// Its name is its id.
    strategy: Strategy,
    origin: Origin,
}

/// Makes the new strategies of one island in one generation.
struct Maker<'a> {
    catalogue: &'a Catalogue,
    settings: &'a Settings,
    generation: u32,
    restart: u32,
    island: usize,
    /// Of the island, also of the strategies that it replaced.
    ids: HashSet<String>,
}

impl Maker<'_> {
    /// All the strategies to test. `parents` is the last generation of the island; it is empty
    /// in generation 0 and after a restart.
    fn generation<'s>(
        &mut self,
        parents: &[Individual],
        provided: impl Iterator<Item = &'s Strategy>,
    ) -> Vec<Candidate> {
        let e = &self.settings.evolution;
        let elite = parents.len().min(e.elite);
        self.ids
            .extend(parents[..elite].iter().map(|i| i.id.clone()));
        // More provided strategies than places: generation 0 is larger. None is lost.
        let mut new: Vec<Candidate> = provided
            .map(|s| self.candidate(s.clone(), Method::Provided, &[]))
            .collect();
        self.ids.extend(new.iter().map(|c| c.strategy.name.clone()));

        let children = if parents.is_empty() || e.random_only {
            0
        } else {
            let immigrants = e.population as f64 * e.immigrants_percent / 100.0;
            (e.population - elite).saturating_sub(immigrants.round() as usize)
        };
        for slot in new.len()..e.population - elite {
            new.extend(if slot < children {
                self.child(parents, slot)
            } else {
                self.random(Purpose::Random, slot)
            });
        }
        new
    }

    fn rng(&self, purpose: Purpose, index: usize) -> Rng {
        let path = [
            purpose as u64,
            u64::from(self.generation),
            self.island as u64,
            index as u64,
        ];
        Rng::stream(self.settings.seed, &path)
    }

    fn candidate(&self, strategy: Strategy, method: Method, parents: &[&Individual]) -> Candidate {
        let parents = parents.iter().map(|p| Parent {
            id: p.id.clone(),
            formula: formula(&p.strategy),
        });
        Candidate {
            strategy,
            origin: Origin {
                method,
                parents: parents.collect(),
                restart: self.restart,
                island: self.island as u32,
                generation: self.generation,
            },
        }
    }

    /// A random strategy that is not in the island. `None` if the search space has no more.
    fn random(&mut self, purpose: Purpose, index: usize) -> Option<Candidate> {
        let mut rng = self.rng(purpose, index);
        let strategy = (0..TRIES)
            .map(|_| random(self.catalogue, &mut rng))
            .find(|s| !self.ids.contains(&s.name))?;
        self.ids.insert(strategy.name.clone());
        Some(self.candidate(strategy, Method::Random, &[]))
    }

    /// A child of the last generation, or a random strategy if the child is in the island.
    fn child(&mut self, parents: &[Individual], slot: usize) -> Option<Candidate> {
        let e = &self.settings.evolution;
        let mut rng = self.rng(Purpose::Child, slot);
        let a = tournament(parents.len(), e.tournament, &mut rng);
        let crossed = (parents.len() > 1 && rng.chance(e.crossover_rate))
            .then(|| {
                // From the others: a strategy has no child with itself.
                let b = tournament(parents.len() - 1, e.tournament, &mut rng);
                let b = &parents[if b < a { b } else { b + 1 }];
                let child = crossover(self.catalogue, &parents[a].strategy, &b.strategy, &mut rng);
                (child, b)
            })
            // Crossover gives `a` back if it finds nothing new.
            .filter(|(child, _)| child.name != parents[a].id);
        let a = &parents[a];
        let child = match crossed {
            None => {
                let child = mutate(self.catalogue, &a.strategy, &mut rng);
                self.candidate(child, Method::Mutation, &[a])
            }
            Some((child, b)) if rng.chance(e.mutation_rate) => {
                let child = mutate(self.catalogue, &child, &mut rng);
                self.candidate(child, Method::CrossoverMutation, &[a, b])
            }
            Some((child, b)) => self.candidate(child, Method::Crossover, &[a, b]),
        };
        if self.ids.insert(child.strategy.name.clone()) {
            Some(child)
        } else {
            self.random(Purpose::Copy, slot)
        }
    }
}

/// The best of `size` draws from `n` strategies in order of rank: the lowest index.
fn tournament(n: usize, size: usize, rng: &mut Rng) -> usize {
    (0..size).map(|_| rng.below(n)).min().unwrap_or(0)
}

/// Keeps `count` candidates: as many from each island, and the first ones of each. The provided
/// strategies are the first ones.
fn cut(candidates: &mut Vec<Candidate>, count: usize) {
    if candidates.len() <= count {
        return;
    }
    let (mut island, mut position) = (None, 0);
    // They come island by island.
    let mut placed: Vec<(usize, Candidate)> = candidates
        .drain(..)
        .map(|c| {
            let of = Some(c.origin.island);
            position = if of == island { position + 1 } else { 0 };
            island = of;
            (position, c)
        })
        .collect();
    placed.sort_by_key(|p| p.0);
    candidates.extend(placed.into_iter().take(count).map(|p| p.1));
}

/// Tests the strategies of all the islands in one batch.
fn evaluate(
    candidates: Vec<Candidate>,
    training: &Training,
    evaluator: &dyn Evaluator,
    settings: &Settings,
) -> Result<Vec<Individual>> {
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let (strategies, origins): (Vec<_>, Vec<_>) = candidates
        .into_iter()
        .map(|c| (c.strategy, c.origin))
        .unzip();
    let results = evaluator.metrics(&training.candles, &strategies, &training.windows)?;
    let individuals = strategies.into_iter().zip(origins).zip(results);
    Ok(individuals
        .map(|((strategy, origin), periods)| Individual {
            id: strategy.name.clone(),
            score: total(&periods, conditions(&strategy), &settings.score),
            strategy,
            periods,
            origin,
        })
        .collect())
}

/// The daily series of each strategy, in the same order for any number of threads.
fn all_series(
    individuals: &[&Individual],
    training: &Training,
    evaluator: &(dyn Evaluator + Sync),
    settings: &Settings,
) -> Result<Vec<Series>> {
    let capital = settings.account.initial_capital;
    training_details(individuals, training, evaluator, capital, |_, series| {
        series
    })
}

/// Each tested strategy goes to the island that made it.
fn share_out(tested: &[Individual], islands: &mut [Vec<Individual>]) {
    for individual in tested {
        islands[individual.origin.island as usize].push(individual.clone());
    }
}

/// Best score first, then the id.
fn rank(a: &Individual, b: &Individual) -> Ordering {
    b.score.total_cmp(&a.score).then_with(|| a.id.cmp(&b.id))
}

/// The trades and the net profit of each period. Rounded, because the same trades in another
/// order of calculation can give another last digit.
fn behavior(individual: &Individual) -> Vec<(u32, String)> {
    let periods = individual.periods.iter();
    // Plus 0.0: -0.0 is the same profit as 0.0.
    periods
        .map(|m| (m.trades, format!("{:.5e}", m.net_profit + 0.0)))
        .collect()
}

/// Sorts by rank, then keeps only the best one of each id and of each behavior.
fn keep_unique(list: &mut Vec<Individual>) {
    list.sort_by(rank);
    let (mut ids, mut behaviors) = (HashSet::new(), HashSet::new());
    list.retain(|i| ids.insert(i.id.clone()) && behaviors.insert(behavior(i)));
}

/// The best `count` strategies of each island replace the worst ones of the next island, the
/// last island sends to the first. All leave at the same time. A strategy that the next island
/// has already, by id or by behavior, does not go.
fn migrate(islands: &mut [Vec<Individual>], count: usize) {
    if islands.len() < 2 {
        return;
    }
    let groups: Vec<Vec<Individual>> = islands
        .iter()
        .map(|i| i.iter().take(count).cloned().collect())
        .collect();
    for (from, mut migrants) in groups.into_iter().enumerate() {
        let to = (from + 1) % islands.len();
        let island = &mut islands[to];
        let ids: HashSet<_> = island.iter().map(|i| i.id.clone()).collect();
        let mut behaviors: HashSet<_> = island.iter().map(behavior).collect();
        migrants.retain(|m| !ids.contains(&m.id) && behaviors.insert(behavior(m)));
        island.truncate(island.len().saturating_sub(migrants.len()));
        island.append(&mut migrants);
        island.sort_by(rank);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ops::Range;
    use std::sync::Mutex;

    use super::*;
    use crate::{Candles, Metrics};

    type Call = Vec<(Strategy, Vec<Metrics>)>;

    /// Results from the id only, and a record of everything that was tested.
    #[derive(Default)]
    struct Fake {
        /// Number of different behaviors. 0: each id has its own.
        behaviors: u64,
        /// Number of different equity curves. 0: one for each behavior.
        ideas: u64,
        /// The profit goes down with each call, so no later generation is better.
        falling: bool,
        /// The method that gives an error.
        broken: &'static str,
        calls: Mutex<Vec<Call>>,
        /// The last results of each id.
        results: Mutex<HashMap<String, Vec<Metrics>>>,
        /// The ids that `detail` got, one time for each window.
        details: Mutex<Vec<String>>,
    }

    /// The remainder of the id, or the id if `count` is 0.
    fn class(id: &str, count: u64) -> u64 {
        let id = u64::from_str_radix(id, 16).unwrap();
        id.checked_rem(count).unwrap_or(id)
    }

    impl Fake {
        fn new(behaviors: u64) -> Self {
            Self {
                behaviors,
                ..Self::default()
            }
        }

        /// The tests since the last time.
        fn take(&self) -> Vec<Call> {
            std::mem::take(&mut self.calls.lock().unwrap())
        }

        /// Two ids have similar daily series if this is equal.
        fn idea(&self, id: &str) -> u64 {
            let count = if self.ideas > 0 {
                self.ideas
            } else {
                self.behaviors
            };
            class(id, count)
        }
    }

    impl Evaluator for Fake {
        fn metrics(
            &self,
            _: &Candles,
            strategies: &[Strategy],
            windows: &[Range<usize>],
        ) -> Result<Vec<Vec<Metrics>>> {
            if self.broken == "metrics" {
                return Err(Error::new("broken"));
            }
            let mut calls = self.calls.lock().unwrap();
            let results: Vec<Vec<Metrics>> = strategies
                .iter()
                .map(|s| {
                    let mut rng = Rng::stream(class(&s.name, self.behaviors), &[]);
                    windows
                        .iter()
                        .map(|_| {
                            let mut profit = 1000.0 * rng.f64() - 300.0;
                            if self.falling {
                                profit = 500.0 - 10.0 * calls.len() as f64 - rng.f64();
                            }
                            metrics(profit)
                        })
                        .collect()
                })
                .collect();
            let ids = strategies.iter().map(|s| s.name.clone());
            let known = ids.zip(results.iter().cloned());
            self.results.lock().unwrap().extend(known);
            calls.push(strategies.iter().cloned().zip(results.clone()).collect());
            Ok(results)
        }

        /// A random walk of the idea, another one in each window.
        fn detail(
            &self,
            _: &Candles,
            strategy: &Strategy,
            window: Range<usize>,
        ) -> Result<fvbe_engine::Detail> {
            if self.broken == "detail" {
                return Err(Error::new("broken"));
            }
            let id = &strategy.name;
            self.details.lock().unwrap().push(id.clone());
            let index = window.start / window.len();
            let mut rng = Rng::stream(self.idea(id), &[index as u64]);
            let mut equity = 10_000.0;
            Ok(fvbe_engine::Detail {
                metrics: self.results.lock().unwrap()[id][index],
                trades: Vec::new(),
                equity: window
                    .map(|_| {
                        equity += rng.f64() - 0.5;
                        equity
                    })
                    .collect(),
            })
        }
    }

    fn metrics(net_profit: f64) -> Metrics {
        Metrics {
            net_profit,
            max_drawdown: 100.0,
            max_drawdown_pct: 0.01,
            sharpe: Some(net_profit / 500.0),
            profit_factor: Some(1.0),
            win_rate: Some(0.5),
            trades: 60,
        }
    }

    fn training() -> Training {
        Training {
            // 100 days: two random walks are never similar by chance.
            candles: fvbe_engine::data::synthetic(2400, 1),
            windows: vec![0..1200, 1200..2400],
        }
    }

    /// 3 islands of 12, elite 2, 1 immigrant, no migration and no restart.
    fn settings() -> Settings {
        let mut s = Settings::default();
        s.evolution = crate::settings::EvolutionSettings {
            islands: 3,
            population: 12,
            elite: 2,
            tournament: 3,
            immigrants_percent: 10.0,
            migration_interval: 0,
            migrants: 2,
            restart_after: 0,
            archive: 20,
            ..s.evolution
        };
        s.validate().unwrap();
        s
    }

    fn catalogue(settings: &Settings) -> Catalogue {
        Catalogue::new(&settings.blocks, true).unwrap()
    }

    fn some_strategies(count: u64) -> Vec<Strategy> {
        let catalogue = catalogue(&settings());
        (0..count)
            .map(|i| random(&catalogue, &mut Rng::stream(99, &[i])))
            .collect()
    }

    fn individual(id: &str, score: f64, profit: f64) -> Individual {
        Individual {
            id: id.into(),
            strategy: some_strategies(1).remove(0),
            periods: vec![metrics(profit)],
            score,
            origin: Origin {
                method: Method::Random,
                parents: Vec::new(),
                restart: 0,
                island: 0,
                generation: 0,
            },
        }
    }

    fn ids(list: &[Individual]) -> Vec<&str> {
        list.iter().map(|i| &i.id[..]).collect()
    }

    fn check_islands(state: &State) {
        for island in state.islands() {
            let unique: HashSet<_> = island.iter().map(|i| &i.id).collect();
            assert_eq!(unique.len(), island.len());
            assert!(island.is_sorted_by(|a, b| rank(a, b).is_lt()));
        }
    }

    #[test]
    fn the_ring_moves_the_best_to_the_next_island() {
        let mut islands = vec![
            vec![
                individual("a1", 9.0, 1.0),
                individual("a2", 8.0, 2.0),
                individual("a3", 7.0, 3.0),
                individual("a4", 6.0, 4.0),
            ],
            vec![
                individual("b1", 5.0, 5.0),
                individual("b2", 4.0, 6.0),
                individual("b3", 3.0, 7.0),
                individual("b4", 2.0, 8.0),
            ],
            vec![
                individual("c1", 1.0, 9.0),
                individual("c2", 0.9, 10.0),
                // The same id as a migrant of b, then the same behavior as one.
                individual("b1", 0.8, 5.0),
                individual("c4", 0.7, 6.000001),
            ],
        ];
        let one = vec![islands[0].clone()];
        let mut same = one.clone();
        migrate(&mut same, 2);
        assert_eq!(same, one, "one island has no neighbour");

        migrate(&mut islands, 2);
        // c1 and c2 are the worst of the first island, but migrants always enter.
        assert_eq!(ids(&islands[0]), ["a1", "a2", "c1", "c2"]);
        assert_eq!(ids(&islands[1]), ["a1", "a2", "b1", "b2"]);
        assert_eq!(ids(&islands[2]), ["c1", "c2", "b1", "c4"]);
    }

    #[test]
    fn behavior_has_six_digits_of_all_the_periods() {
        let with = |profits: &[f64], trades: u32| {
            let mut i = individual("x", 0.0, 0.0);
            i.periods = profits.iter().map(|&p| metrics(p)).collect();
            i.periods[0].trades = trades;
            behavior(&i)
        };
        let base = with(&[1234.56, -0.0], 5);
        assert_eq!(base, with(&[1234.561, 0.0], 5));
        assert_ne!(base, with(&[1234.57, 0.0], 5));
        assert_ne!(base, with(&[1234.56, 0.01], 5));
        assert_ne!(base, with(&[1234.56, 0.0], 6));
    }

    #[test]
    fn a_better_strategy_takes_the_place_of_one_with_its_behavior() {
        let mut island = vec![
            individual("a", 3.0, 1.0),
            individual("b", 2.0, 2.0),
            individual("d", 1.0, 3.0),
            individual("e", 2.5, 2.0),
            individual("c", 1.0, 4.0),
        ];
        keep_unique(&mut island);
        assert_eq!(ids(&island), ["a", "e", "c", "d"]);
    }

    /// Runs `generations` steps and checks what must be true after each one.
    fn run(settings: &Settings, provided: &[Strategy], generations: u32, fake: &Fake) -> State {
        let (training, catalogue) = (training(), catalogue(settings));
        let e = &settings.evolution;
        let mut state = State::new(provided);
        // The rule of the archive once more, without places and without series: (score, id).
        assert!(e.archive_candidates >= e.population);
        let mut archive: Vec<(f64, String)> = Vec::new();
        let (mut tested, mut different, mut passed) = (0, HashSet::new(), HashSet::new());
        for generation in 0..generations {
            let before = state.clone();
            let progress = step(&mut state, &training, fake, &catalogue, settings).unwrap();
            check_islands(&state);
            assert_eq!(progress.generation, generation + 1);
            assert_eq!(progress.counters, state.counters());

            let restarted = state.restart > before.restart;
            let calls = fake.take();
            assert!(calls.len() <= 2);
            let elite = if restarted || generation == 0 {
                0
            } else {
                e.elite
            };
            for (i, island) in state.islands().iter().enumerate() {
                let share = (i..provided.len()).step_by(e.islands).len();
                let size = if generation == 0 {
                    e.population.max(share)
                } else {
                    e.population
                };
                assert_eq!(island.len(), size);
            }
            if generation > 0 {
                assert_eq!(calls[0].len(), e.islands * (e.population - elite));
            }
            // Of two equal ids the first one counts.
            let mut new = BTreeMap::new();
            for (strategy, periods) in calls.into_iter().flatten() {
                catalogue.check(&strategy).unwrap();
                tested += 1;
                different.insert(strategy.name.clone());
                if training_failures(&periods, &settings.training_filter).is_empty() {
                    let score = total(&periods, conditions(&strategy), &settings.score);
                    passed.insert(strategy.name.clone());
                    new.insert(strategy.name, score);
                }
            }
            let counters = state.counters();
            assert_eq!(counters.tested, tested);
            assert_eq!(counters.distinct, different.len() as u64);
            assert_eq!(counters.passed, passed.len() as u64);
            assert_eq!(counters.backtests, 2 * tested);

            let mut new: Vec<(f64, String)> = new.into_iter().map(|(id, s)| (s, id)).collect();
            let order = |a: &(f64, String), b: &(f64, String)| {
                b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1))
            };
            new.sort_by(order);
            let worst = archive.get(e.archive - 1).map(|a| a.0);
            new.retain(|n| worst.is_none_or(|w| n.0 > w));
            // A copy of an archived or of a chosen one, by the metrics.
            let known = archive.clone();
            let copy = |a: &(f64, String), n: &(f64, String)| {
                a.0 >= n.0 && class(&a.1, fake.behaviors) == class(&n.1, fake.behaviors)
            };
            let sorted = new.clone();
            let mut position = 0;
            new.retain(|n| {
                position += 1;
                let mut before = known.iter().chain(&sorted[..position - 1]);
                !before.any(|a| copy(a, n))
            });
            for (score, id) in new {
                let same = |a: &(f64, String)| fake.idea(&a.1) == fake.idea(&id);
                if archive.iter().any(|a| same(a) && a.0 >= score) {
                    continue;
                }
                archive.retain(|a| !same(a));
                archive.push((score, id));
                archive.sort_by(order);
                archive.truncate(e.archive);
            }
            let expected: Vec<&str> = archive.iter().map(|a| &a.1[..]).collect();
            assert_eq!(ids(state.archive()), expected);
        }
        state
    }

    #[test]
    fn islands_counters_and_archive_with_many_settings() {
        type Set = fn(&mut Settings);
        let cases: [(&str, Set, u64); 9] = [
            ("base", |_| (), 0),
            ("few behaviors", |_| (), 40),
            ("migration", |s| s.evolution.migration_interval = 2, 0),
            ("no elite", |s| s.evolution.elite = 0, 0),
            ("one island", |s| s.evolution.islands = 1, 0),
            (
                "small population",
                |s| {
                    s.evolution.population = 4;
                    s.evolution.elite = 1;
                    s.evolution.migrants = 1;
                    s.evolution.immigrants_percent = 25.0;
                    s.evolution.migration_interval = 1;
                },
                0,
            ),
            (
                "restart and migration together",
                |s| {
                    s.evolution.restart_after = 2;
                    s.evolution.migration_interval = 1;
                },
                30,
            ),
            ("random only", |s| s.evolution.random_only = true, 0),
            (
                "only immigrants",
                |s| {
                    s.evolution.elite = 0;
                    s.evolution.migrants = 0;
                    s.evolution.immigrants_percent = 100.0;
                },
                0,
            ),
        ];
        for (name, set, behaviors) in cases {
            println!("{name}");
            let mut settings = settings();
            set(&mut settings);
            settings.evolution.archive_candidates = 100;
            settings.validate().unwrap();
            for ideas in [0, 10, 25] {
                let mut fake = Fake::new(behaviors);
                fake.ideas = ideas;
                let state = run(&settings, &some_strategies(5), 12, &fake);
                assert!(!state.archive().is_empty());
            }
        }
    }

    #[test]
    fn all_the_provided_strategies_are_tested_one_time() {
        // 3 islands of 12 have 36 places. One strategy is there twice, the second time in
        // another form and with another name.
        let mut provided = some_strategies(50);
        let mut copy = provided[7].clone();
        copy.name = "again".into();
        provided.push(copy);
        let fake = Fake::new(0);
        let (settings, training) = (settings(), training());
        let catalogue = catalogue(&settings);
        let mut state = State::new(&provided);
        step(&mut state, &training, &fake, &catalogue, &settings).unwrap();
        let calls = fake.take();
        assert_eq!(calls.len(), 1);
        let sent: Vec<_> = calls[0].iter().map(|c| c.0.name.clone()).collect();
        let mut expected: Vec<_> = provided[..50].iter().map(|s| s.name.clone()).collect();
        let mut sorted = sent.clone();
        sorted.sort();
        expected.sort();
        assert_eq!(sorted, expected);
        assert_eq!(
            state.islands().iter().map(Vec::len).collect::<Vec<_>>(),
            [17, 17, 16]
        );
        let methods = state.islands().iter().flatten().map(|i| i.origin.method);
        assert!(methods.into_iter().all(|m| m == Method::Provided));
        // The user gets the result of each one, in his order.
        let results = state.provided().to_vec();
        assert_eq!(results.len(), 50);
        for (result, strategy) in results.iter().zip(&provided) {
            let mut all = state.islands().iter().flatten();
            let i = all.find(|i| i.id == strategy.name).unwrap();
            assert_eq!((&result.id, result.score), (&i.id, i.score));
            assert_eq!(result.formula, formula(strategy));
            let failures = training_failures(&i.periods, &settings.training_filter);
            assert_eq!(result.failures, failures);
        }
        let failed = results.iter().filter(|r| !r.failures.is_empty()).count();
        assert!(failed > 0 && failed < 50, "{failed}");
        // The next generation has the normal size, and does not test them again.
        step(&mut state, &training, &fake, &catalogue, &settings).unwrap();
        assert!(state.islands().iter().all(|i| i.len() == 12));
        assert_eq!(fake.take()[0].len(), 30);
        assert_eq!(state.provided(), results);
    }

    #[test]
    fn a_strategy_that_behaves_like_a_better_one_is_replaced_one_time() {
        let settings = settings();
        let fake = Fake::new(1);
        let mut state = State::new(&[]);
        let (training, catalogue) = (training(), catalogue(&settings));
        step(&mut state, &training, &fake, &catalogue, &settings).unwrap();
        let calls = fake.take();
        // One stays in each island; the 11 new ones behave the same again and stay.
        assert_eq!(calls.iter().map(Vec::len).collect::<Vec<_>>(), [36, 33]);
        assert_eq!(state.counters().tested, 69);
        assert!(state.islands().iter().all(|i| i.len() == 12));
        check_islands(&state);
        // 36 different ids, one behavior.
        assert_eq!(state.archive().len(), 1);
    }

    #[test]
    fn a_restart_is_random_and_keeps_the_archive() {
        let mut settings = settings();
        settings.evolution.restart_after = 2;
        // At the restart there is also a migration: the restart wins.
        settings.evolution.migration_interval = 3;
        // A simple strategy must not be better than an early one.
        settings.score.complexity_penalty = 0.0;
        let mut fake = Fake::new(0);
        fake.falling = true;
        let (training, catalogue) = (training(), catalogue(&settings));
        let provided = some_strategies(5);
        let mut state = State::new(&provided);
        let mut archive = Vec::new();
        for generation in 0..8 {
            let progress = step(&mut state, &training, &fake, &catalogue, &settings).unwrap();
            // The best one is of generation 0, then 3, then 6.
            let restarts = generation / 3;
            assert_eq!(progress.restarts, restarts, "generation {generation}");
            assert_eq!(progress.stale, generation % 3);
            let all = state.islands().iter().flatten();
            if generation % 3 == 0 && generation > 0 {
                for i in all {
                    assert_eq!(i.origin.method, Method::Random);
                    assert_eq!(i.origin.restart, restarts);
                    assert_eq!(i.origin.generation, generation);
                }
            } else if generation > 0 {
                assert!(all.into_iter().any(|i| i.origin.method == Method::Mutation));
            }
            // Later strategies are worse and the archive is full: nothing changes.
            if generation == 0 {
                archive = state.archive().to_vec();
                assert_eq!(archive.len(), 20);
            }
            assert_eq!(state.archive(), archive);
        }
    }

    #[test]
    fn random_only_makes_only_random_strategies_and_tests_as_many() {
        let mut settings = settings();
        settings.evolution.archive_candidates = 100;
        let count = |settings: &Settings| {
            let state = run(settings, &[], 6, &Fake::new(0));
            let all = state.islands().iter().flatten().chain(state.archive());
            let random = all
                .into_iter()
                .all(|i| i.origin.method == Method::Random && i.origin.parents.is_empty());
            (state.counters().tested, random)
        };
        assert_eq!(count(&settings), (36 + 5 * 30, false));
        settings.evolution.random_only = true;
        assert_eq!(count(&settings), (36 + 5 * 30, true));
    }

    #[test]
    fn evolution_ends_after_exactly_max_tested_strategies() {
        let mut settings = settings();
        settings.evolution.migration_interval = 2;
        let (training, catalogue) = (training(), catalogue(&settings));
        let provided = some_strategies(5);
        // Few behaviors, so that each generation has replacements.
        let steps = |settings: &Settings| {
            let fake = Fake::new(30);
            let mut states = vec![State::new(&provided)];
            while !states[states.len() - 1].is_over(&settings.evolution) {
                let mut state = states[states.len() - 1].clone();
                step(&mut state, &training, &fake, &catalogue, settings).unwrap();
                states.push(state);
            }
            (states, fake.take())
        };
        let json = |s: &State| serde_json::to_string(s).unwrap();
        settings.evolution.generations = 4;
        let (free, calls) = steps(&settings);
        // The limits below fall into both batches of a generation and on their borders.
        assert_eq!(calls.len(), 8);
        let all = free[4].counters().tested;
        assert!(all > 36 + 3 * 30, "{all}");
        for random_only in [false, true] {
            settings.evolution.random_only = random_only;
            settings.evolution.max_tested = 0;
            let (free, _) = steps(&settings);
            for max in 1..=free[4].counters().tested {
                settings.evolution.max_tested = max;
                let (states, calls) = steps(&settings);
                let last = &states[states.len() - 1];
                let sent: usize = calls.iter().map(Vec::len).sum();
                assert_eq!((last.counters().tested, sent as u64), (max, max));
                // Only the last generation is another one.
                for (a, b) in states[..states.len() - 1].iter().zip(&free) {
                    assert_eq!(json(a), json(b));
                }
                let mut again = last.clone();
                let error = step(&mut again, &training, &Fake::new(30), &catalogue, &settings);
                assert!(error.unwrap_err().0.contains("max_tested"));
                assert_eq!(json(&again), json(last));
                // The provided strategies go first, from all the islands.
                let first: HashSet<_> = calls[0].iter().map(|c| &c.0.name).collect();
                let tested = provided.iter().filter(|p| first.contains(&p.name)).count();
                assert_eq!(tested as u64, max.min(5));
            }
        }
        // The other limit still holds.
        settings.evolution.max_tested = 1_000_000;
        assert_eq!(steps(&settings).0.len(), 5);
    }

    #[test]
    fn a_search_space_with_few_strategies_ends() {
        let mut settings = settings();
        settings.blocks = toml::from_str(
            "direction = \"long\"\nmax_entry_conditions = 1\nmax_exit_conditions = 0\n\
             prices = [\"close\"]\nsma_periods = [10]\nema_periods = []\nbollinger_periods = []\n\
             donchian_periods = []\nrsi_periods = []\nstoch_periods = []\nroc_periods = []\n\
             macd_periods = []\natr_periods = []\nvolume_periods = []\nstop_percents = [1.0]\n\
             stop_atr_mults = []\ntarget_percents = []\ntarget_atr_mults = []",
        )
        .unwrap();
        let (training, catalogue) = (training(), catalogue(&settings));
        let mut state = State::new(&[]);
        for _ in 0..5 {
            step(&mut state, &training, &Fake::new(0), &catalogue, &settings).unwrap();
            check_islands(&state);
        }
        // One pair with four operators.
        assert_eq!(state.counters().distinct, 4);
        assert!(state.islands().iter().all(|i| i.len() <= 4));
    }

    #[test]
    fn each_island_has_its_places_in_the_archive() {
        let mut settings = settings();
        settings.evolution.archive_candidates = 2;
        let (training, catalogue) = (training(), catalogue(&settings));
        let fake = Fake::new(0);
        let mut state = State::new(&[]);
        step(&mut state, &training, &fake, &catalogue, &settings).unwrap();
        // All are new and all are different.
        let mut expected: Vec<Individual> = state
            .islands()
            .iter()
            .flat_map(|island| {
                let passing = island.iter().filter(|i| {
                    training_failures(&i.periods, &settings.training_filter).is_empty()
                });
                passing.take(2).cloned()
            })
            .collect();
        expected.sort_by(rank);
        assert_eq!(expected.len(), 6);
        assert_eq!(state.archive(), expected);

        // A full archive: only what is better than its worst one is calculated.
        settings.evolution.archive = 6;
        fake.details.lock().unwrap().clear();
        let worst = expected[5].score;
        let known: HashSet<String> = expected.iter().map(|i| i.id.clone()).collect();
        step(&mut state, &training, &fake, &catalogue, &settings).unwrap();
        let details: HashSet<String> = fake.details.lock().unwrap().iter().cloned().collect();
        assert!(!details.is_empty() && details.len() <= 6);
        assert!(details.is_disjoint(&known), "their series are there");
        let mut found = 0;
        for i in state.islands().iter().flatten() {
            if details.contains(&i.id) {
                assert!(i.score > worst);
                found += 1;
            }
        }
        assert_eq!(found, details.len());
        assert_eq!(state.archive().len(), 6);
    }

    #[test]
    fn a_copy_does_not_take_a_place() {
        let mut settings = settings().evolution;
        settings.archive_candidates = 2;
        let mut state = State {
            archive: vec![individual("a", 9.0, 1.0), individual("b", 5.0, 2.0)],
            ..State::default()
        };
        // `profit` is the behavior.
        let new = [
            individual("a1", 8.0, 1.0),
            individual("b1", 7.0, 2.0),
            individual("b2", 6.0, 2.0),
            individual("b", 5.0, 2.0),
            individual("c1", 4.0, 3.0),
            individual("c2", 3.0, 3.0),
            individual("d1", 2.0, 4.0),
        ];
        let chosen = |state: &State, settings: &EvolutionSettings| {
            let list = state.candidates(new.iter().collect(), settings);
            list.iter().map(|i| &i.id[..]).collect::<Vec<_>>().join(" ")
        };
        // b1 is better than the archived b, so it can replace it.
        assert_eq!(chosen(&state, &settings), "b1 c1");
        settings.archive_candidates = 10;
        assert_eq!(chosen(&state, &settings), "b1 c1 d1");
        // Full: only what is better than b.
        settings.archive = 2;
        assert_eq!(chosen(&state, &settings), "b1");
        state.archive.clear();
        assert_eq!(chosen(&state, &settings), "a1 b1 c1 d1");
    }

    #[test]
    fn the_elite_of_each_island_goes_on_unchanged() {
        let settings = settings();
        let (training, catalogue, fake) = (training(), catalogue(&settings), Fake::new(0));
        let mut state = State::new(&[]);
        step(&mut state, &training, &fake, &catalogue, &settings).unwrap();
        for generation in 1..6 {
            let before = state.islands().to_vec();
            fake.take();
            step(&mut state, &training, &fake, &catalogue, &settings).unwrap();
            let sent: HashSet<String> = fake.take()[0].iter().map(|c| c.0.name.clone()).collect();
            for (old, new) in before.iter().zip(state.islands()) {
                let kept: Vec<_> = new
                    .iter()
                    .filter(|i| i.origin.generation < generation)
                    .cloned()
                    .collect();
                // Exactly the best two, with their results.
                assert_eq!(kept, old[..2]);
                assert!(kept.iter().all(|i| !sent.contains(&i.id)));
            }
        }
    }

    #[test]
    fn crossover_and_mutation_come_at_the_set_rates() {
        let share = |crossover: f64, mutation: f64| {
            let mut settings = settings();
            let e = &mut settings.evolution;
            (e.population, e.elite, e.immigrants_percent) = (700, 0, 0.0);
            (e.crossover_rate, e.mutation_rate) = (crossover, mutation);
            let (training, catalogue, fake) = (training(), catalogue(&settings), Fake::new(0));
            let mut state = State::new(&[]);
            for _ in 0..2 {
                step(&mut state, &training, &fake, &catalogue, &settings).unwrap();
            }
            let count = |method: Method| {
                let all = state.islands().iter().flatten();
                all.filter(|i| i.origin.method == method).count() as f64
            };
            let both = count(Method::CrossoverMutation);
            let crossed = count(Method::Crossover) + both;
            let children = crossed + count(Method::Mutation);
            // The others were copies of a strategy in the island.
            assert!(children > 1900.0, "{children} of 2100");
            for i in state.islands().iter().flatten() {
                let parents = match i.origin.method {
                    Method::Crossover | Method::CrossoverMutation => 2,
                    Method::Mutation => 1,
                    _ => 0,
                };
                assert_eq!(i.origin.parents.len(), parents);
            }
            (crossed / children, both / crossed.max(1.0))
        };
        // 2100 children: the standard deviation is about 0.01.
        let (crossed, mutated) = share(0.6, 0.3);
        println!("{crossed:.3} {mutated:.3}");
        assert!((crossed - 0.6).abs() < 0.05, "{crossed}");
        assert!((mutated - 0.3).abs() < 0.05, "{mutated}");
        assert_eq!(share(0.0, 1.0), (0.0, 0.0));
        let (crossed, mutated) = share(1.0, 0.0);
        assert!(crossed > 0.95 && mutated == 0.0, "{crossed} {mutated}");
    }

    #[test]
    fn a_candidate_takes_the_place_of_all_the_worse_ones_like_it() {
        let series = |values: [f64; 4]| -> Series {
            let length = values.iter().map(|v| v * v).sum::<f64>().sqrt();
            Some(values.iter().map(|v| v / length).collect())
        };
        // `b` is similar to `a` and to `c`, but `a` and `c` are not similar.
        let a = series([1.0, 0.0, 0.0, 0.0]);
        let b = series([1.0, 0.4, 0.0, 0.0]);
        let c = series([1.0, 0.8, 0.0, 0.0]);
        let other = series([0.0, 0.0, 1.0, 0.0]);
        let settings = settings();
        let mut state = State::default();
        let mut admit = |id: &str, score: f64, series: &Series| {
            state.admit(&individual(id, score, 1.0), series.clone(), &settings);
            assert_eq!(state.series.len(), state.archive.len());
            ids(&state.archive).join(" ")
        };
        assert_eq!(admit("a", 2.0, &a), "a");
        assert_eq!(admit("x", 1.5, &other), "a x");
        assert_eq!(admit("c", 1.0, &c), "a x c");
        // The same score as a similar one is not enough, also with an earlier id.
        assert_eq!(admit("0", 2.0, &b), "a x c");
        assert_eq!(admit("b", 3.0, &b), "b x");
        // `b` is better, although `a` is not there now.
        assert_eq!(admit("a", 2.0, &a), "b x");
        // Without variance nothing is similar.
        assert_eq!(admit("n", 0.5, &None), "b x n");
        assert_eq!(admit("m", 0.5, &None), "b x m n");
    }

    /// The step from exact to estimated counts comes in the middle, and each state goes to the
    /// disk and back, or none.
    #[test]
    fn estimated_counts_are_the_same_with_and_without_pauses() {
        let settings = settings();
        let (training, catalogue) = (training(), catalogue(&settings));
        let run = |pauses: bool| {
            let mut state = State::new(&[]);
            state.ids = Ids::with_limit(100);
            let fake = Fake::new(0);
            let (mut file, mut all) = (Vec::new(), Vec::new());
            for _ in 0..8 {
                step(&mut state, &training, &fake, &catalogue, &settings).unwrap();
                let text = serde_json::to_string(&state).unwrap();
                all.push((state.counters().estimated, text.clone()));
                if pauses {
                    file.extend(state.unsaved_ids());
                    state = serde_json::from_str(&text).unwrap();
                    state.ids = Ids::with_limit(100);
                    let ids = state.ids_in_file().unwrap_or(0) as usize;
                    state.load_ids(file[..ids].iter().copied()).unwrap();
                }
            }
            all
        };
        let whole = run(false);
        assert!(!whole[0].0 && whole[7].0);
        assert!(whole == run(true));
    }

    #[test]
    fn an_error_leaves_the_state_as_it_was() {
        let settings = settings();
        let (training, catalogue) = (training(), catalogue(&settings));
        let mut state = State::new(&[]);
        step(&mut state, &training, &Fake::new(0), &catalogue, &settings).unwrap();
        let before = serde_json::to_string(&state).unwrap();
        for method in ["metrics", "detail"] {
            let mut broken = Fake::new(0);
            broken.broken = method;
            let error = step(&mut state, &training, &broken, &catalogue, &settings).unwrap_err();
            assert_eq!(error.0, "broken");
            assert_eq!(serde_json::to_string(&state).unwrap(), before);
        }
    }
}
