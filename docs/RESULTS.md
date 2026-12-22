# Proof results

Runs of 2026-12-22, by the rules in `EXPERIMENTS.md`, which were fixed before the first run. 120 runs, 100,000 tested strategies
in each one: 60 with costs and 60 without. The code and the settings did not change after the runs. No experiment read the
final test (2024-09-16 to 2026-10-14).

**The costs are assumed values, not the ones of a real broker**: spread 0.25 USD, commission 3.50 USD per lot and side, slippage
0.5 bps, swap -30 USD (long) and +8 USD (short) per lot and night.

## Answers

| Question | With costs | Without costs |
|---|---|---|
| Is evolution better than random generation in training, on gold? | **Yes**, 10 of 10 seeds | Yes, 10 of 10 |
| Is it better in validation, on gold? | **Not proved**, 7 of 10 (9 are necessary) | Not proved, 7 of 10 |
| Is it better in training, with a planted effect? | **Yes**, 10 of 10 | Yes, 10 of 10 |
| Is it better in validation, with a planted effect? | **Not proved**, 6 of 10 | Yes, 9 of 10 |
| Are the results on gold better than luck? | **No** | No |

The conclusions about gold come only from the runs with costs. **The requirement "evolution beats random generation in training
and in validation" is not met with costs.**

## A. Evolution against random generation

Median of the 10 seeds. The number of a seed is the median score of its 20 best strategies by training score.

| Data | Costs | Training: evolution | Training: random | Validation: evolution | Validation: random | Wins in validation |
|---|---|---|---|---|---|---|
| Gold | yes | 0.643 | 0.227 | 0.228 | -0.208 | 7 of 10 |
| Gold | no | 0.675 | 0.418 | 0.385 | 0.276 | 7 of 10 |
| Planted effect | yes | 0.714 | 0.386 | 0.499 | 0.483 | 6 of 10 |
| Planted effect | no | 0.768 | 0.520 | 0.755 | 0.615 | 9 of 10 |

- Evolution searches better: with the same number of tests, its training score is higher in all 40 comparisons.
- Much of that gain is lost in validation. On gold with costs, evolution goes from 0.643 to 0.228.
- 7 of 10 is not proof: it occurs by chance in 17 % of the cases (sign test, one side). The seeds also use the same prices.
- The planted effect without costs shows that the method can find a real effect and keep it in validation. With costs, the same
  effect is weaker, and the gain in validation is too small to prove.

## B. Prices with nothing to find

Evolution only, median of 10 runs (lowest to highest). The archive has up to 500 strategies, and all of them are validated.

| With costs | Random walks | Shuffled gold | Real gold |
|---|---|---|---|
| Pass the training filter, of 100,000 | 52,966 | 49,376 | 48,270 |
| Pass validation | 193 (1 to 431) | 139 (70 to 364) | 227 (74 to 442) |
| Share of the archive that passes | 39 % (0 to 86) | 28 % (14 to 73) | 45 % (15 to 88) |

| Without costs | Random walks | Shuffled gold | Real gold |
|---|---|---|---|
| Pass the training filter, of 100,000 | 68,635 | 70,863 | 72,564 |
| Pass validation | 257 (46 to 474) | 392 (41 to 456) | 410 (282 to 449) |
| Share of the archive that passes | 51 % (9 to 95) | 78 % (8 to 91) | 82 % (56 to 90) |

- **The default filters are weak.** On prices with nothing to find, about half of the tested strategies pass the training filter,
  and hundreds of archived ones can pass validation. "Passed validation" is not evidence of a real effect.
- Real gold is inside the range of the shuffles for both numbers, so it is not better than luck. This does not prove that gold has
  no effect: the shuffles vary a lot, so a small effect would not be visible.

## D. The larger search, 1 hour

Runs of 2026-12-22, by section D of `EXPERIMENTS.md`: gold with the assumed costs, 1,000,000 tested strategies in each run (10 times
more), 10 runs on gold and 19 on shuffles. **1 hour is not a candidate**, so the 80 more shuffles are not made.

| | Shuffled gold (19 runs) | Real gold (10 runs) | Shuffles at or above the gold median |
|---|---|---|---|
| Pass validation, of 500 | 161 (59 to 360) | 207 (77 to 314) | 6 of 19 |
| Share of the archive that passes | 32 % (12 to 72) | 41 % (15 to 63) | 6 of 19 |
| Best training score | 0.779 (0.734 to 0.818) | 0.743 (0.710 to 0.764) | 18 of 19 |

| Median of the 10 seeds, gold | 100,000 tests | 1,000,000 tests |
|---|---|---|
| Training: evolution | 0.643 | 0.722 |
| Validation: evolution | 0.228 | -0.129 |
| Validation: random | -0.208 | -0.249 |
| Wins of evolution in validation | 7 of 10 | 8 of 10 (9 are necessary) |

- A larger search made the training score higher, but not the validation score. This agrees with fitting to noise. The validation
  difference between the two sizes was not tested, so it is a sign and not a proof.
- The best training score is usually higher on shuffled gold than on real gold. The rule does not use this number.
- The engine was a copy of code that was not committed yet. It is now commit `1783b7c`, and all its source files are the same.

## Effect of the costs

The costs make the typical results worse. On gold, the share that passes validation goes from 82 % to 45 %, and random generation goes
from a positive to a negative validation score. The conclusions about gold are the same in both sets.

## Limits

- One instrument, one candle size (1 hour) and one validation part.
- The costs are fixed in USD, so they weigh more at a low price. The random walks can have other price levels. The decision in B
  uses only the shuffles.
- A change made because of these results needs new runs. This validation part has now been seen, so it is weaker evidence for
  the next version.

Tables for each seed: `results/with-costs.md`, `results/without-costs.md` and `results/large-1h.md` (D).
