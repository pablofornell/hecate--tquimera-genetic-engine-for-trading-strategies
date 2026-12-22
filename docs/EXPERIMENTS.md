# Proof experiments: rules

Written on 2026-12-22, before the first proof run. The rules do not change after a result is seen. If the code
changes after a run, all the runs are made again. Results go to `docs/RESULTS.md`, good or bad.

Common to all runs: the settings in `experiments/xauusd.toml`: defaults, the assumed costs, and a limit of 100,000 tested
strategies (`evolution.max_tested`). The experiment ignores `generations`, so that every run reaches the limit. Real data: XAUUSD, 1 hour, 60/20/20: `data/XAUUSD_1h.csv`, made
by `experiments/clean_xauusd.py` from the 1-minute file that ends on 2026-10-14 (SHA-256 of the result: `15fa08546180a98c373f78c869c4a147b89ea766f0c766604e16ad146eaef638`). No experiment reads the final test.

## A. Evolution against random generation

- Both use the same generator, blocks, filters, archive and similarity rule, and test exactly the same number of strategies.
- Two data sets: real gold, and random prices with a planted effect that exists in all the parts.
- 10 seeds (1 to 10) for each data set and method.
- From each run: the 20 best strategies of the archive by training score, after the similarity rule. **Validation removes none of
  them**, because that would hide the bad ones.
- Result of a run in training: the median of their total scores. In validation: the median of their period score (section 6 of
  SPEC). With fewer than 20 strategies, the median of those that exist. A run with none loses; two with none are a tie.
- For each seed, evolution wins or loses. **Evolution is better on a data set and part if it wins at least 9 of 10 seeds** (sign
  test, one side, p = 0.011; 8 of 10 gives 0.055 and is not enough).
- Training and validation are reported separately. A win only in training means that evolution fits the past better, and no more.
- The seeds use the same prices. So this measures the method on these prices, not on all markets.

## B. Prices with nothing to find

- Evolution with the default filters on 10 random walks and on 10 shuffles of the real gold candles. The shuffle moves complete
  candles (gap, high, low and close relative to the candle before), inside training and inside validation separately. Both keep
  the times of the real data. The random walks have no drift and the volatility of gold; the shuffles keep the total drift of gold.
- For each run: strategies that pass the training filter (all of them, not only the archive), size of the archive, how many of
  the archive pass validation, and the best training score. **The complete archive is validated**: the databank limit of 50 does
  not apply here.
- The same numbers from the 10 evolution runs on real gold go next to them.
- The answer to "how many still pass" is the median and the range of the 10 runs. If real gold is inside the range of the shuffles,
  the report says that the results on gold are not better than luck.
- Exact rule: two numbers of each run are compared: the strategies that pass validation, and the share that passes (passed /
  validated; 0 if none was validated). For each one, the median of the 10 gold runs goes against the range (lowest to highest)
  of the 10 shuffles. **Gold is better than luck only if both medians are above their range.** If one or both are inside or
  below, the report says "not better than luck", and it shows both numbers.

## C. The same runs without costs

All the runs of A and B again, with all costs at 0 (`experiments/xauusd-no-costs.toml`), in another folder. The user asked for
them to see the effect of the costs. The tables use the same rules, but **the conclusions about gold come only from the runs with
costs**. A good result without costs that is not there with costs means that the costs are larger than the effect.

## D. A larger search on five candle sizes

- Data: 5, 15 and 30 minutes, 1 hour and 4 hours (`experiments/timeframes.py`), the same split dates and the costs of
  `experiments/xauusd.toml`.
- 1,000,000 tested strategies in each run, 10 times more than in A and B.
- For each size: 10 evolution runs on gold and 19 on shuffles of the same candles.
- The same two numbers as in B. For each size, the median of gold must be above **all 19** shuffles, for both numbers.
- **Why 19 and not 10:** the 10 gold runs use the same prices, so they count as one case. Without any real effect, gold is above
  10 shuffles by chance in 1 of 11 cases for one number, and with five sizes in about 38 % of the cases for at least one size. With
  19 it is 1 of 20 for each size, and about 23 % for five.
- So a size that is above all 19 is only a **candidate**. It then gets 80 more shuffles (99 in total). It is better than luck only
  if it is above all 99: 1 of 100 for each size, about 5 % for the five sizes.
- This validation part was already seen at 1 hour. A result at 1 hour is weaker evidence than one at another size.
- The final test stays unused.

## Changes to these rules

- 2026-12-22, before any run on real gold: the archive refuses near copies, `generations` is ignored, and the exact rule of B was
  added. Reason: in tests on synthetic data, up to 496 of 500 archived strategies of evolution were near copies, so the comparison
  used only a few strategies.
- 2026-12-22, before any run on real gold: the review asked for a rule for the case that the two numbers of B disagree.
- 2026-12-22, before any run on real gold: the complete archive is validated. With the stop at 50 strategies that pass, one
  shuffle that reached 50 made "better than luck" impossible for gold.
- 2026-12-22, before any run on real gold: the data is the longest 1-minute file, changed to 1 hour. The first minute after each
  daily or weekend break is removed, because its open is often false and a strategy that enters at the open could make a false
  profit there. The rule and its numbers are in the script.
- 2026-12-22, before any run on real gold: section C was added.
- 2026-12-22, after the results of A, B and C and before any run of D: section D was added.
- 2026-12-22, before the first run of D: 1 hour is the first size, on this machine (`scripts/run-local.sh runs/D-1h`), as a fast
  test before the other sizes. The report says "candidate" with 19 shuffles, and decides only with 99. The engine was a fixed copy of
  code that was not committed yet: `runs/D-1h/engine.sha256` has its checksums. If the committed source is different, the runs are made again.
