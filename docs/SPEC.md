# TQuimera specification

The contract of all the modules. `settings.rs`, `types.rs`, `rng.rs` and `error.rs` are part of it.
The trading rules are in `docs/SPEC.md` of `hecate--fast-vectorized-backtest-engine`.

## 1. Data (`data.rs`)

```rust
pub struct Part { pub from: i64, pub to: i64, pub candles: usize }     // times of the first and last candle, Unix ms
pub struct Split { pub training: Part, pub periods: Vec<Part>, pub validation: Part, pub test: Part }
pub struct Training { pub candles: Candles, pub windows: Vec<Range<usize>> }   // training candles only
pub struct Validation { pub candles: Candles, pub window: Range<usize> }       // training + validation candles
pub struct Dataset { pub split: Split, pub training: Training, pub validation: Validation,
                     pub has_volume: bool, pub hash: String }
pub fn load(path: &Path, settings: &Settings) -> Result<Dataset>
pub fn prepare(candles: Candles, settings: &Settings) -> Result<Dataset>
```

- Time order always. `test_percent` is the most recent part. The three percentages add up to 100.
- With percentages, a border is the start of the first UTC day at or after that share of the time span.
- With dates, both dates are necessary. Each part and each period has at least 2 candles, or it is an error.
- Periods start at the first training candle and are `period_months` calendar months long. A last piece shorter
  than half a period joins the period before it. The periods cover the training part with no gap and no overlap.
- `Dataset` does not hold a test candle. `split.test` has only dates and a count. `hash` is the SHA-256 of
  the training and validation candles (time, prices and volume, little-endian). The swap nights are not in it: they
  come from the times and from `costs.triple_swap_day`, which is in the hash of the settings.
- Swap nights. The training and validation candles have them (`Candles::with_nights`). The roll is at 17:00
  America/New_York, with daylight saving time. `nights[t]` counts the rolls `R` with `time[t-1] < R <= time[t]`
  (candle times are open times), and `nights[0] = 0`. A roll on Monday to Friday (the day in New York) counts 1, on
  `costs.triple_swap_day` 3, on Saturday and Sunday 0: a full week is 7. More than 255 nights between two candles is
  an error. Holidays are not modeled: they count as other days, also when the market is closed.
- `has_volume` is false if the volume is 0 on every training candle.
- `settings.rs` gets `Settings::from_toml(&str)`, `to_toml()` and `validate()`: each number in its sensible limits,
  one clear message with the name of the setting. `validate` does not repeat the catalogue checks of section 2.

## 2. Typed blocks (`blocks.rs`)

The genome is `fvbe_engine::Strategy`. Its operands have a type:

| Type | Operands | Permitted partner |
|---|---|---|
| Price | open, high, low, close, SMA, EMA, Bollinger, Donchian | another Price operand, never a number |
| Rsi | rsi | a number; rsi with another period |
| Stoch | stoch_k | a number; stoch_k with another period |
| Roc | roc | a number; roc with another period |
| Macd | macd_line, macd_signal | line with its own signal (same fast and slow); line with 0 |
| Atr | atr | atr with another period |
| Volume | volume, volume_sma | volume with volume_sma; volume_sma with another period |

```rust
pub struct Catalogue { /* from BlockSettings and has_volume */ }
impl Catalogue {
    pub fn new(blocks: &BlockSettings, has_volume: bool) -> Result<Self>;
    pub fn check(&self, strategy: &Strategy) -> Result<()>;   // types, sense, limits, permitted blocks
}
```

A comparison must be able to be true and able to be false. `check` rejects, for all four operators:

- An operand with itself. A number with a number.
- Two price fields of the same candle, except open with close: high and low limit the others.
- Donchian high with Donchian low (any periods): the high is never below the low.
- Donchian highs `p < q`: `high(p)` cannot be above or cross above `high(q)`; the mirror also. Donchian lows: the
  opposite. The possible directions stay permitted (also `crosses_below` in the possible direction).
- Bollinger with the same period: upper with lower, two uppers, two lowers, and a band with the SMA of that period.
  The order is fixed.
- Close with a Bollinger band of period `p` and `mult >= sqrt(p-1)`: the close cannot be outside the band.
- rsi or stoch_k with a number outside `0 < v < 100`. roc with a number of -100 or less.
- An SMA, EMA or Bollinger with period 1 (the EMA and SMA are then the close).
- Any other pair that has a fixed order in mathematics. Prove each one with a test.

In one group, rules that contradict each other are also rejected:
- `all`: the same operand above `a` and below `b` with `b <= a`; the same pair above and below; two equal rules.
- `any`: the same operand above `a` or below `b` with `b > a`; the same pair above and below; two equal rules.
- The mirrored form (`a above b` = `b below a`) counts as the same.

Limits: at most `max_entry_conditions` and `max_exit_conditions` comparisons, groups at most 2 levels deep, a group
has 2 or more rules, each side has a stop. The direction setting says which sides exist (`both`: long and short).
A strategy given by the user can have parameter values that are not in the lists and can have only one side when the
direction is `both`; all the other checks apply.

## 3. Genetic operators (`operators.rs`)

```rust
pub fn random(catalogue: &Catalogue, rng: &mut Rng) -> Strategy;
pub fn crossover(catalogue: &Catalogue, a: &Strategy, b: &Strategy, rng: &mut Rng) -> Strategy;
pub fn mutate(catalogue: &Catalogue, strategy: &Strategy, rng: &mut Rng) -> Strategy;
```

- Every result passes `Catalogue::check`. No operator can loop forever: after a fixed number of tries,
  `crossover` returns `a` and `mutate` returns a new random strategy.
- `random` chooses the type first, then the blocks in it, so a type with many blocks does not take over.
- Crossover swaps subtrees of the same type and role: entry rule with entry rule, exit rule with exit rule, operand
  with operand of the same type, stop with stop, target with target, or a full side with the same side.
- Mutation does one thing: change a parameter to a near value of its list; change an operand, an operator or a number;
  replace, add or remove a condition; change `all` to `any` or back; change, add or remove the target or the exit rule;
  change the stop; or replace a subtree.
- The name of each result is its id (section 4).

## 4. Text (`formula.rs`)

```rust
pub fn canonical(strategy: &Strategy) -> Strategy;  // sorted groups, a fixed side for each operand, no name
pub fn id(strategy: &Strategy) -> String;           // first 16 hex digits of SHA-256 of the canonical JSON
pub fn formula(strategy: &Strategy) -> String;
pub fn conditions(strategy: &Strategy) -> usize;    // number of comparisons, entry and exit, both sides
```

`LONG EMA(20) crosses above EMA(50) AND RSI(14) < 70 | EXIT Close < EMA(50) | SL 2 x ATR(14) | TP 4%`. Two sides are
joined with ` || `. An inner group has parentheses. Strategies with the same meaning after sorting have the same id.

## 5. Evaluation (`evaluator.rs`)

```rust
pub trait Evaluator {
    fn metrics(&self, candles: &Candles, strategies: &[Strategy], windows: &[Range<usize>]) -> Result<Vec<Vec<Metrics>>>;
    fn detail(&self, candles: &Candles, strategy: &Strategy, window: Range<usize>) -> Result<Detail>;
    // `detail` of many strategies: `each(index, details)` runs in parallel and keeps only what it needs.
    // The default calls `detail` in a loop; Fvbe calculates each indicator one time for all of them.
    fn details(&self, candles: &Candles, strategies: &[Strategy], windows: &[Range<usize>],
               each: &(dyn Fn(usize, Vec<Detail>) + Sync)) -> Result<()>;
}
pub struct Fvbe { /* Config */ }
impl Fvbe { pub fn new(costs: &Costs, account: &Account) -> Result<Self>; }
pub struct SideResult { pub trades: u32, pub net_profit: f64, pub win_rate: Option<f64>, pub profit_factor: Option<f64> }
pub fn by_side(detail: &Detail) -> (SideResult, SideResult);   // long, short
pub fn buy_and_hold(evaluator: &dyn Evaluator, candles: &Candles, windows: &[Range<usize>]) -> Result<Vec<Metrics>>;
```

- Only this file calls the backtester.
- Each cost goes to the engine; none is ignored or replaced by an estimate, and the engine's own default costs are
  never used. `spread` (price units), `commission_bps` and `slippage_bps` go as they are. The engine counts in units,
  so `commission_per_lot` and `swap_*_per_lot` are divided by `lot_size`, which must be more than 0.
- `data::prepare` puts the swap nights on the candles (section 1). When a swap is not 0 and the candles have none
  (made-up prices: the engine check of a run and the experiments), the evaluator adds them by the same rule.
- `buy_and_hold` runs in the evaluator as a strategy (long, entry `close above 0`, a target that no price reaches),
  so it has the same entry, costs and metrics.

## 6. Score and filters (`score.rs`)

```rust
pub fn period(metrics: &Metrics, settings: &ScoreSettings) -> f64;
pub fn total(periods: &[Metrics], conditions: usize, settings: &ScoreSettings) -> f64;
pub fn training_failures(periods: &[Metrics], filter: &Filter) -> Vec<String>;       // empty: it passes
pub fn validation_failures(metrics: &Metrics, filter: &ValidationFilter) -> Vec<String>;
pub fn warnings(periods: &[Metrics], validation: Option<&Metrics>, settings: &Settings) -> Vec<String>;
```

- Each metric goes to a scale from -1 to 1 with `x / (1 + |x|)`: return/drawdown is `net_profit / max_drawdown`;
  Sharpe is direct; profit factor uses `x = pf - 1`, below 1 `x = 1 - 1/pf`, so gains and losses are symmetric.
- No losing trade: the profit factor part is 1. No drawdown with a profit: that part is 1. Never infinite or NaN.
- Period score = weighted mean, minus `few_trades_penalty * (1 - trades / min_trades_per_period)` when there are fewer
  trades. A period with no trades is `-1 - few_trades_penalty`: it must be worse than any traded period with the
  same trade penalty.
- Total = `(1 - consistency) * median + consistency * lower quartile - complexity_penalty * conditions`.
  Median and quartile use linear interpolation.

## 7. Evolution (`evolution.rs`)

```rust
pub struct State { /* serde; everything that the next generation needs */ }
impl State { pub fn new(..) ; pub fn archive(&self) -> &[Individual]; pub fn provided(&self) -> &[ProvidedResult]; /* counters */ }
pub struct ProvidedResult { pub id: String, pub formula: String, pub score: f64, pub failures: Vec<String> }
pub fn step(state: &mut State, training: &Training, evaluator: &(dyn Evaluator + Sync), catalogue: &Catalogue,
            settings: &Settings) -> Result<Progress>;
```

- `step` makes one generation. It gets `Training`, so it cannot see validation. All islands go in one batch.
- Generation 0 is random, plus the provided strategies, divided between the islands. `provided` keeps the result of each one and
  the limits of the training filter that it does not reach, in the order of the user. Equal ids count as one.
- Next generation of an island: elite, immigrants, children from tournament selection. Ties are broken by id.
- Before the evaluation, a copy of the same id in the island becomes a new random strategy. After it, a strategy with the
  same behavior as a better one in the island (same trades and same net profit, rounded to 6 significant digits, in all
  the periods) is replaced with a new random one, which is evaluated, one time per generation.
- Elites and migrants keep their results and are not tested again.
- Migration: a ring, each `migration_interval` generations. Migrants join the parents before selection.
  If a restart is due in the same generation, there is no migration.
- Restart: no better best score in this start for `restart_after` generations. All islands become random; the archive
  stays. The provided strategies are not used again.
- Archive: strategies that pass the training filter and behave differently, sorted by score and then id. Without the similarity
  rule, evolution fills it with copies of one idea.
  - Candidates of a generation: from each island, the `archive_candidates` best new strategies that pass the filter and have a
    higher score than the worst one of a full archive, or all of them if the archive is not full. A strategy with the behavior of
    an archived one, or of a candidate already chosen, with the same or a higher score is not a candidate: it takes no place.
  - In order of score: a candidate with a correlation above `databank.max_correlation` (daily equity changes in training, the
    same function as section 9) with an archived strategy of the same or a higher score is refused. If not, it goes in, and the
    archived strategies that are similar to it go out.
  - `archive_candidates` is 50 by default. Measured with 100,000 tests on 5 synthetic data sets of 35,000 training candles (3 with
    regimes, 2 walks), evolution, for 10 / 25 / 50 / 100: mean score of the best 50 in the archive 0.705 / 0.726 / 0.733 / 0.737,
    score of the last of them 0.648 / 0.693 / 0.711 / 0.718, time 1 / 1.3 / 1.7 / 2.4. `random_only` has the same archive with all.
  - The daily series are not in the checkpoint. They are calculated again after a resume, with the same result.
- Counters: `tested` = strategies sent to the evaluator, `distinct` = different ids, `backtests` = tested x periods.
- After 10 million different ids the ids are not kept: 60 million took 1.7 GB. From that generation on, `distinct` and `passed` are
  estimates (HyperLogLog, 16 KB each in the checkpoint, standard error 0.8 %; a `passed` below 100,000 can be 3 % wrong), they never go down, and `estimated` is true.
  Evolution does not use them. The step comes at the same generation with and without pauses.
- `random_only`: the elite stays and all the new strategies are random. Same archive and same counters.
- `max_tested`: 0 is no limit. With a limit, evolution ends when exactly this number of strategies was tested; the last generation
  tests only as many as are left. `generations` still applies.
- `passed`: the number of tested strategies (different ids) that passed the training filter, also if the archive did not keep them.
- Each random decision uses `Rng::stream(seed, [purpose, generation, island, index])`. No result depends on the number of
  threads, on hash map order, or on a pause.

## 8. Run folder (`run.rs`)

```rust
pub fn create(dir: &Path, data_path: &Path, dataset: Dataset, settings: Settings, provided: Vec<Strategy>) -> Result<Run>;
pub fn is_running(dir: &Path) -> Result<bool>;   // a process has the run open
```

`settings.toml`, `run.json` (seed, data path and hash, split, start, code hash, engine check), `checkpoint.json` (State), `ids.bin`, `lock`, `databank.json`, and the
request files `pause` and `stop`.

- A checkpoint after the first generation of `advance`, then after the first generation that ends 10 seconds or more after the
  last one, and always before `advance` comes back. A checkpoint is some MB: one after each generation wrote 1.8 GB in 45 s. After a
  crash the lost generations are made again, with the same result. Write a temporary file, sync, rename: a crash never leaves
  half a file.
- `ids.bin` holds the ids seen and only grows. It is written before the checkpoint. The checkpoint has the count, so extra bytes
  after a crash are ignored. It is not used any more when the counters are estimates (section 7).
- `lock`: one process for one run folder. A crash releases it. To take it, `create` and `open` try for about 100 ms, because
  `is_running` has it for a moment.
- `create` uses the `Dataset` that the user saw and does not read the file again: the file can have grown.
- `open` also refuses moved split borders. New candles in the test part are permitted.
- `open` refuses a run of another build: the code hash and the engine check are the ones of the experiments (section 10).
- `open` removes an old `pause` directly after it has the lock. A request that comes while the data loads is obeyed.
- `create`, `open` (refuses another data hash), `advance` (steps until done, pause or stop; a callback gets the
  progress), `finish` (makes the databank). A finished run cannot continue.
- The final results are the same with and without pauses.

## 9. Databank (`databank.rs`)

- Input: the archive, `Training`, `Validation`, the evaluator. It runs only after evolution ends.
- In order of training score: skip a strategy whose equity changes over all the training periods have a correlation above
  `max_correlation` with a strategy that is already in; then validate it. Selection by similarity and rank use only
  training. Validation only removes strategies.
- The databank keeps up to `size` strategies that pass, plus the number that failed validation, with the reasons.
- Each record: rank, id, strategy, formula, conditions, score, origin, warnings, and for each training period and
  for validation: dates, metrics, long result, short result, and buy and hold.
- Also: settings, seed, data hash, split with the test dates, `tested`, `distinct`, `backtests`, engine name.

## 10. Experiments (`experiment.rs`)

The rules are in `docs/EXPERIMENTS.md`. The code only runs them and writes JSON and Markdown.
