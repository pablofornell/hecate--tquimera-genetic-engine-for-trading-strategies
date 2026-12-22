# TQuimera plan

Status: approved on 2026-12-22. All the tasks are done. The proof is not met in validation with costs: see `RESULTS.md`. The engine has the trading windows (commit `6936cad`).
`docs/SPEC.md` is the exact contract and wins over this file.

Changes at approval: all costs are 0 by default, and the broker values are asked before the proof runs; comparisons that can
never be true are rejected; fewer than 30 trades in a training period gives a penalty and a warning; buy and hold, and long
and short results, for each period; review and corrections come before the proof runs, and a later code change repeats them.

## 1. Analysis

- **Problem:** a search through many strategies finds good results by luck. The design must make luck visible:
  strict date split, scores on many periods, a count of all tests, and runs on random prices.
- **Technology:** Rust library `tquimera` and command-line tool `tquimera-cli`. Settings in TOML.
  Strategies, databank and checkpoints in JSON. No database and no app.
- **Backtester:** `fvbe-engine`, behind one trait. TQuimera has no simulation code.
- **Format gap:** none. **Engine gap:** trading windows, spread, commission per lot and overnight swap (all done).

## 2. Strategy format

The genome is the `Strategy` tree of the engine. There is no second format and no conversion.

    { "name": "a41f09c2",
      "long": {
        "entry": { "all": [
          { "is": [ {"indicator":{"type":"ema","period":20}}, "crosses_above", {"indicator":{"type":"ema","period":50}} ] },
          { "is": [ {"indicator":{"type":"rsi","period":14}}, "below", {"value":70} ] } ] },
        "exit": { "is": [ {"price":"close"}, "below", {"indicator":{"type":"ema","period":50}} ] },
        "stop":   { "type":"atr", "period":14, "mult":2 },
        "target": { "type":"percent", "value":4 } } }

Readable formula of this strategy:

    LONG  EMA(20) crosses above EMA(50) AND RSI(14) < 70 | EXIT Close < EMA(50) | SL 2 x ATR(14) | TP 4%

Types. A comparison is valid only inside one row:

| Type | Blocks | Can be compared with |
|---|---|---|
| Price | open, high, low, close, SMA, EMA, Bollinger, Donchian | another Price block, never a number |
| RSI | rsi | a number from 0 to 100; rsi with another period |
| Stochastic | stoch_k | a number from 0 to 100; stoch_k with another period |
| Change | roc | a number in percent; roc with another period |
| MACD | macd_line, macd_signal | line with its own signal; line with 0 |
| Volatility | atr | atr with another period |
| Volume | volume, volume_sma | another Volume block |
| Rule | comparison, all, any | swaps with a Rule of the same role (entry or exit) |
| Stop, Target | percent, atr | swaps only with its own type |

- A comparison of a block with itself, or one that is always true (high above low), is not permitted.
- Each side always has a stop. Volume blocks go off if the data has no volume.
- Settings choose the permitted blocks, the list of values of each parameter, and the maximum number of conditions
  (default 3 for entry, 1 for exit). Default direction: long and short with separate rules.

## 3. Design

Data flow: CSV -> date split -> evolution on training -> filters -> validation -> databank.

- **Split:** 60/20/20 by time, or exact dates. The candles after the end of validation are dropped at load; only
  their dates stay in the report. Evolution receives an object that contains only the training candles.
  `run` shows all the dates and asks for confirmation (`--yes` skips the question).
- **Periods:** one year each. A last piece shorter than half a period joins the period before it.
- **Evaluator trait:** strategies and windows in, metrics per window out, plus detail for one strategy.
- **Score of one period:** weighted mean of return/drawdown, Sharpe and profit factor, each put on a scale
  from -1 to 1. The weights are settings. A period with few trades loses points. No trades gives -1.
- **Total score:** the mean of the median and the lower quartile of the periods, minus a complexity
  penalty per condition. One excellent year cannot lift the median.
- **Evolution:** 4 islands of 250. Tournament selection, typed crossover and mutation, elite copied. Every 10
  generations the best strategies move to the next island (ring).
- **Duplicates:** same rules after sorting, or the same trade count and rounded profit in all the periods, are
  replaced with new random strategies.
- **Restart:** after 15 generations with no improvement. The best strategies stay in an archive.
- **Same result always:** one random stream per seed, restart, island, generation and child. No result
  depends on threads or on hash map order.
- **Pause, resume, stop:** a checkpoint after each generation, written to a temporary file and then renamed.
  Ctrl+C or `pause` saves and exits. `resume` continues. `stop` finishes the run with what exists.
  `resume` refuses changed data or settings.
- **Validation:** runs only after evolution ends, and only on the archive. Nothing goes back to evolution.
- **Databank:** ranked by training score. If the equity changes of two strategies in training have a correlation
  above 0.9, only the better one stays. Each record has the rules, formula, results per training period and in
  validation, warnings, and origin (operator, parents, island, generation).
  The run record has the seed, data hash, settings, dates, and the number of strategies and backtests.
- **Commands:** `split`, `run`, `pause`, `resume`, `stop`, `show`, `experiment`.

## 4. Decisions

- Default costs are 0.
- Warning limits: fewer than 30 trades in a training period or in validation. Both are settings.
- The proof runs use XAUUSD 1-hour candles (no volume), synthetic data with a planted effect, and random prices.
- The engine is a path dependency. The build node gets both repositories in one staging folder.

## 5. Tasks and subagents

Each brief says: continue until the task is complete and checked, use the build node, do not commit.

| Task | Subagent (model) | Reason | Inputs | Outputs | Depends on |
|---|---|---|---|---|---|
| T0 Trading windows in the engine | the user decides who | other repository | `tquimera-requirements.md` | new engine API | - |
| T1 Workspace, settings, CSV load, date split, periods | implementer (sonnet) | clear rules, medium size | sections 3 and 4 | `settings.rs`, `data.rs`, tests | T0 |
| T2 Types, block catalogue, generator, crossover, mutation, formula, hash | implementer (opus) | hard core, many invariants | section 2 | `blocks.rs`, `genome.rs`, `operators.rs`, property tests | T1 |
| T3 Evaluator trait, engine adapter, score, filters | implementer (sonnet) | small and exact formulas | T0 API, section 3 | `evaluator.rs`, `score.rs`, tests | T1 |
| T4 Islands, restart, checkpoint, pause and resume | implementer (opus) | hard: exact repetition | T2, T3 | `evolution.rs`, `checkpoint.rs`, tests | T2, T3 |
| T5 Validation, similarity, databank | implementer (sonnet) | clear input and output | T3, T4 types | `databank.rs`, tests | T4 |
| T6 Command-line tool | implementer (sonnet) | routine work | T4, T5 | `tquimera-cli` | T5 |
| T7 Experiment command (code only) | implementer (opus) | statistics need care | T6 | `experiment` command | T6 |
| T8 Review of all the code | reviewer (opus) | must not be the author | full diff | list of defects | T7 |
| T9 Corrections | the implementer of that part | has the context | T8 list | corrected code | T8 |
| T10 README | implementer (haiku) | simple text | final commands | `README.md` | T9 |
| T11 Proof runs | main agent | owns the result | broker values, engine costs | `docs/RESULTS.md` | T9 |
| T12 Final check and report | main agent | owns the result | all | verified result | T11 |

T2 and T3 run at the same time. There is no frontend, so there is no UX/UI subagent.

## 6. Proof

1. **Types:** 100,000 random, crossed and mutated strategies are all valid and correctly typed.
2. **Repetition:** the same seed gives the same databank bytes with 1 and N threads, and with a pause in the middle.
3. **No leak:** a change of the validation or final test candles does not change the evolution.
4. **Evolution against random:** the same generator, number of backtests and filters, 10 seeds. The top 20
   are compared by median score in training and in validation, on gold and on the planted effect.
5. **Random prices:** the same settings on random walks and on shuffled gold candles. The report shows how many
   strategies pass the training filters and then the validation filters, next to the real data.

The comparison rule of points 4 and 5 is written before the first run. If evolution does not win in validation, the
report says so.

## 7. Suggestions, not included

- A deflated Sharpe ratio in a later module, from the saved number of tests.
- Session filter and maximum holding time in the engine.
