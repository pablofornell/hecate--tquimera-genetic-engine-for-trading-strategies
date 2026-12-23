# TQuimera: a genetic search for trading strategies

TQuimera searches for trading strategies in your price data. It is a Rust library and a command-line tool, `tquimera`. The backtests run in the engine [FVBE](../hecate--fast-vectorized-backtest-engine/README.md), which must be in a sibling folder.

## What it does

TQuimera makes random strategies and improves them with a genetic algorithm. The search uses only the training part of your data. The best strategies are then checked on the validation part, and the results go to a databank. Each run is saved in a folder, so you can pause it and resume it.

## What it does not do

It has no walk-forward or Monte Carlo test, no optimization step, no portfolios, no export, no live trading and no app. Use the command line or the Rust library.

## Quick start

You need Rust 1.89 or newer, a CPU with AVX2 and FMA, and the engine repository in `../hecate--fast-vectorized-backtest-engine`.

```sh
# 1. Build the tool.
cargo build --release -p tquimera-cli

# 2. Make 20,000 hourly test candles with the engine. The prices are made up.
(cd ../hecate--fast-vectorized-backtest-engine && cargo build --release -p fvbe-cli)
../hecate--fast-vectorized-backtest-engine/target/release/fvbe generate-data --out candles.csv --candles 20000 --seed 1

# 3. Write all the settings with their defaults. Edit the file if you want.
./target/release/tquimera settings > settings.toml

# 4. Show the parts of the data. This does not search.
./target/release/tquimera split --data candles.csv --settings settings.toml

# 5. Start a run in a new folder. It shows the parts and asks you to confirm.
./target/release/tquimera run --data candles.csv --out runs/first --settings settings.toml

# 6. Show the best strategies, or the state of a run that is not finished.
./target/release/tquimera show runs/first --top 10
./target/release/tquimera show runs/first --id <id>
```

The defaults test up to 100,000 strategies. For a first test, set `generations = 4` and `population = 40` in the `[evolution]` section. On the build node (3 CPUs, release build), the search tested about 2,900 to 4,600 strategies per second.

Your own data must be a CSV file with the columns `time`, `open`, `high`, `low` and `close`. A `volume` column is optional. The time can be a Unix time or an ISO date.

**Pause, resume and stop:**

```sh
./target/release/tquimera pause runs/first    # saves after the current generation, then ends
./target/release/tquimera resume runs/first   # goes on from the saved generation
./target/release/tquimera stop runs/first     # ends the search now and writes the databank
```

Ctrl+C in the terminal of a run does the same as `pause`. A second Ctrl+C quits at once, and you lose at most the work since the last save (about 10 seconds and one generation). A stopped run cannot continue.

**Your own strategies:**

```sh
./target/release/tquimera run --data candles.csv --out runs/mine --settings settings.toml --strategies my.json
```

`my.json` holds one strategy, or a list (format in section 4). The strategies join the first generation. The run checks them before it asks you to confirm, and it shows under "Provided strategies" the reason for each one that did not pass. Use `--seed 7` for another seed, and `--yes` to skip the question.

## How a run works

**Split.** By default, the first 60 % of the time is training, the next 20 % is validation, and the last 20 % is the final test. The percentages become exact UTC days. To set the dates yourself, set `validation_from` and `test_from` in `[split]`, as `YYYY-MM-DD`. Use both or none. `run` shows the dates and asks you to confirm.

**The final test is never used.** When the data loads, the candles after validation are dropped. The program keeps only their dates and their count.

**Periods.** The training part is cut into periods of 12 months. Each strategy has a result for each period. A last piece shorter than half a period joins the period before it.

**Evolution.** The search has 4 islands of 250 strategies. Each generation keeps the best strategies, adds some random ones, and makes children from parents chosen by a tournament. Every 10 generations, the best 5 strategies of each island move to the next island. If the best score does not improve for 15 generations, the islands restart with random strategies. The archive is kept.

**Archive.** Strategies that pass the training filter go into the archive, up to 500. A strategy that behaves like one already in it does not go in.

**Validation.** When the search ends, the archive is checked on the validation part. Validation only removes strategies. It does not change the score or the rank, and it sends nothing back to the search.

**Databank.** The databank lists up to 50 strategies in order of training score. It skips a strategy whose daily equity changes correlate above 0.9 with a better one. Each record has the rules, the formula, the results per period, the warnings, and the origin (parents, island, generation). The run record has the seed, the data hash, the settings, the dates and the counts. The same seed, data, settings and build give the same `databank.json`, also after a pause and with another number of threads. Tests check this.

## The strategy format

A strategy is JSON. This one has a long side only:

```json
{
  "name": "EMA trend with ATR stop",
  "long": {
    "entry": { "all": [
      { "is": [ { "indicator": { "type": "ema", "period": 20 } }, "crosses_above", { "indicator": { "type": "ema", "period": 50 } } ] },
      { "is": [ { "indicator": { "type": "rsi", "period": 14 } }, "below", { "value": 70 } ] }
    ] },
    "exit": { "is": [ { "price": "close" }, "below", { "indicator": { "type": "ema", "period": 50 } } ] },
    "stop": { "type": "atr", "period": 14, "mult": 2 },
    "target": { "type": "percent", "value": 4 }
  }
}
```

It reads as this formula:

    LONG EMA(20) crosses above EMA(50) AND RSI(14) < 70 | EXIT Close < EMA(50) | SL 2 x ATR(14) | TP 4%

Each comparison uses blocks of one type:

| Type | Blocks | Can be compared with |
|---|---|---|
| Price | open, high, low, close, SMA, EMA, Bollinger, Donchian | another Price block, never a number |
| RSI | rsi | a number from 0 to 100; rsi with another period |
| Stochastic | stoch_k | a number from 0 to 100; stoch_k with another period |
| Change | roc | a number in percent; roc with another period |
| MACD | macd_line, macd_signal | the line with its own signal; the line with 0 |
| Volatility | atr | atr with another period |
| Volume | volume, volume_sma | another Volume block |
| Rule | comparison, all, any | a Rule of the same role (entry or exit) |
| Stop, Target | percent, atr | only the same type |

A block is never compared with itself. A comparison that is always true, such as high above low, is refused. Each side needs a stop.

## Main settings

Run `tquimera settings` for all of them. These are the main ones.

| Setting | Default | Meaning |
|---|---|---|
| `seed` | 0 | Random seed. The same seed, data and settings give the same result. |
| `split.training_percent`, `validation_percent`, `test_percent` | 60, 20, 20 | Shares of the time. They must add up to 100. |
| `split.validation_from`, `split.test_from` | none | Exact start dates, `YYYY-MM-DD`. They replace the percentages. |
| `split.period_months` | 12 | Length of a training period, in months. |
| `account.initial_capital`, `account.trade_value` | 10000, 10000 | Starting cash, and the cash value of each trade. No compounding. |
| `blocks.direction` | both | `long`, `short` or `both`. |
| `blocks.max_entry_conditions`, `max_exit_conditions` | 3, 1 | Most comparisons in the entry and exit rules. |
| `score.min_trades_per_period` | 30 | Fewer trades in a training period give a penalty and a warning. |
| `training_filter.min_trades` | 100 | Least trades in all training periods together. |
| `training_filter.max_drawdown_percent` | 25 | Largest drawdown allowed in the worst training period. |
| `training_filter.min_profitable_periods_percent` | 60 | Least share of training periods with a profit. |
| `validation_filter.min_trades`, `warn_trades` | 10, 30 | Fewer trades fail validation; fewer give a warning. |
| `evolution.islands`, `evolution.population` | 4, 250 | Islands, and strategies in each island. |
| `evolution.generations` | 100 | Generations in the run. |
| `evolution.max_tested` | 0 | Stop after this many tested strategies. 0: no limit. |
| `evolution.archive_candidates` | see `tquimera settings` | Best new strategies of each island that can enter the archive. |
| `databank.size`, `databank.max_correlation` | 50, 0.9 | Most strategies in the databank; the correlation above which two strategies count as the same. |

## Costs

All costs are 0 by default. Set them to your broker's values before you trust a result. They are in the `[costs]` section, and the backtests of strategies and of buy and hold use all of them.

| Setting | Meaning |
|---|---|
| `spread` | Full spread, in price units (0.30 is 0.30 USD for gold). Your prices count as the middle price. |
| `commission_bps` | Commission of each fill, in basis points of its value. |
| `commission_per_lot` | Commission of each fill (one side), in cash for one lot. |
| `lot_size` | Units in one lot: 100 ounces for gold. |
| `slippage_bps` | Slippage of each fill, in basis points. |
| `swap_long_per_lot`, `swap_short_per_lot` | Cash for one lot and one night. Negative is a cost. |
| `triple_swap_day` | The day that counts three nights, `monday` to `friday`, for the weekend. |

A swap night ends at 17:00 in New York, with daylight saving time. Monday to Friday count one night each, the triple day three, and the weekend none. Holidays are not modeled. The times of your candles must be their open times, in UTC.

Every run shows a warning while all costs are 0. Real results will be worse.

## How to read the results

**A good training score proves little.** The search tests many strategies, and some look good by luck. In a check of 16 series of prices with no trend, about 70 % of the tested strategies passed the training filter. Of the selected strategies, 34 % made a profit in validation. In the proof runs on gold with costs, evolution was better than random generation in training (10 of 10 seeds), but this was not proved in validation (7 of 10), and the results were not better than luck. A search 10 times larger gave the same two answers. See `docs/RESULTS.md`.

The summary line counts the search. In `Tested 524 strategies (524 different, 219 passed the training filter), 524 backtests`, **tested** is the strategies sent to the backtester, **distinct** is the strategies with different rules, **passed** is the distinct strategies that passed the training filter (also those the archive did not keep), and **backtests** is tested times the training periods. After 10 million different strategies the program does not keep their ids, so that a long search does not fill the memory. From there **distinct** and **passed** are estimates, and the line says `about`. The standard error is 0.8 %; if fewer than 100,000 passed, that number can be 3 % wrong. The search does not use these two numbers.

Each ranking line shows the training results, then the validation results. This is real output from a test run with made-up data. `DD %` is the largest drawdown in percent (in training, the worst period).

```
rank  id                 score    trades         net  DD %    trades         net  DD %
   1  87d27beddf6b78d5   0.808       111    31391.96   6.5        45     8486.01  24.8
```

Warnings show weak points. `Fewer than 30 trades in training` or `... in validation` means too few trades to trust the result. `ALL COSTS ARE 0` means the costs are not set. The summary also counts the strategies that failed each validation limit.

## Files and more

A run folder holds these files. `settings.toml` holds the settings. `run.json` holds the seed, the data path and hash, the split, and the code and engine checks. `checkpoint.json` holds the state of the search. It is saved after the first generation, then about every 10 seconds, and at each pause, stop or end. `ids.bin` lists the ids seen, up to about 10 million (80 MB). `lock` is held by the process that works on the run. `databank.json` is the result, written at the end. `pause` and `stop` are requests that the process reads.

### Library use

This example compiled and ran as a Rust example on the build node. Put it in a `main` that returns `Result<(), Box<dyn std::error::Error>>`.

```rust
use std::path::Path;
use tquimera::blocks::Catalogue;
use tquimera::data::load;
use tquimera::evaluator::{Evaluator, Fvbe};
use tquimera::run::Run;
use tquimera::{formula, operators, rng::Rng, score, Settings};

let settings = Settings::from_toml(&std::fs::read_to_string("settings.toml")?)?;
let data = load(Path::new("candles.csv"), &settings)?; // training and validation candles only
let catalogue = Catalogue::new(&settings.blocks, data.has_volume)?;
let evaluator = Fvbe::new(&settings.costs, &settings.account)?;
let mut rng = Rng::stream(settings.seed, &[0]);
let strategies: Vec<_> = (0..100).map(|_| operators::random(&catalogue, &mut rng)).collect();
let metrics = evaluator.metrics(&data.training.candles, &strategies, &data.training.windows)?;
for (s, periods) in strategies.iter().zip(&metrics) {
    println!("{:.3}  {}", score::total(periods, formula::conditions(s), &settings.score), formula::formula(s));
}
let mut run = Run::create(Path::new("runs/lib"), Path::new("candles.csv"), data, settings, Vec::new())?;
run.advance(&mut |p| println!("generation {}", p.generation))?;
let databank = run.finish()?;
```

### Tests and the build node

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

`scripts/node.sh <name> '<command>'` runs a command on the build node, with this repository and the engine in one folder. It needs the `.dccs` tool in this repository. The command `tquimera experiment` runs the proof experiments of `docs/EXPERIMENTS.md`. It is not for daily use.

### Repository layout

- `crates/tquimera`: the library (data split, typed blocks, operators, score, evolution, databank, run folder).
- `crates/tquimera-cli`: the `tquimera` command-line tool.
- `docs/`: `SPEC.md` (the contract), `PLAN.md` (goals and decisions), `EXPERIMENTS.md` (proof rules).
- `experiments/xauusd.toml`: the settings of the proof runs. `scripts/node.sh`: runs a command on the build node.

The proof results are in `docs/RESULTS.md`.
