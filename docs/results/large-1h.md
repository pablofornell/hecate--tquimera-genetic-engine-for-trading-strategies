# Results of the proof experiments

**These are not the proof runs of the rules: the settings are not the ones of `experiments/xauusd.toml`.**

- Tested strategies in each run: 1000000
- Training: 2016-05-24 to 2022-08-18, 36870 candles, 6 periods
- Validation: 2022-08-19 to 2024-09-15, 12265 candles
- Final test, not read: 2024-09-16 to 2026-10-14, 12283 candles
- Costs: spread 0.25, commission 3.5 per lot and 0 bps, slippage 0.5 bps, swap long -30 and short 8 per lot, 100 units in a lot, 3 swap nights on wednesday
- Engine: fvbe-engine 0.1.0. Data `a547131b82d0c9d8`, code `220a8fc6cef7ffa2`

## A. Evolution against random generation

Each number is the median of the 20 best strategies of a run, or of all if there are fewer: the total score in training, the period score in validation. Validation removes none of them.

### Real data

| Seed | Training: evolution | Training: random | Evolution | Validation: evolution | Validation: random | Evolution | Strategies |
|---|---|---|---|---|---|---|---|
| 1 | 0.701 | 0.363 | wins | -0.244 | -0.257 | wins | 20 and 20 |
| 2 | 0.746 | 0.328 | wins | -0.476 | -0.278 | loses | 20 and 20 |
| 3 | 0.697 | 0.335 | wins | -0.270 | -0.330 | wins | 20 and 20 |
| 4 | 0.728 | 0.332 | wins | -0.373 | -0.242 | loses | 20 and 20 |
| 5 | 0.712 | 0.317 | wins | -0.280 | -0.284 | wins | 20 and 20 |
| 6 | 0.747 | 0.332 | wins | 0.174 | -0.161 | wins | 20 and 20 |
| 7 | 0.747 | 0.315 | wins | 0.232 | -0.348 | wins | 20 and 20 |
| 8 | 0.737 | 0.337 | wins | 0.316 | -0.233 | wins | 20 and 20 |
| 9 | 0.717 | 0.358 | wins | 0.225 | 0.094 | wins | 20 and 20 |
| 10 | 0.697 | 0.331 | wins | -0.013 | -0.237 | wins | 20 and 20 |

- **Training: evolution is better.** Wins: 10, losses: 0, ties: 0. 9 wins are necessary.
- **Validation: evolution is not better.** Wins: 8, losses: 2, ties: 0. 9 wins are necessary.
- Evolution fits the past better, and no more: the win is only in training.
- All the seeds use the same prices. This is about the method on these prices, not on all markets.

### Planted effect

No results.

## B. Prices with nothing to find

Evolution only. The complete archive is validated: the size of the databank is no limit here. Median of the runs, and the lowest and the highest run.

| Strategies | Random walks (0 runs) | Shuffles (19 runs) | Real data (10 runs) |
|---|---|---|---|
| Pass the training filter | | 522754 (390262 to 585282) | 491212 (456026 to 506340) |
| In the archive | | 500 (500 to 500) | 500 (500 to 500) |
| Pass validation | | 161 (59 to 360) | 207 (77 to 314) |
| Share of the archive that passes | | 0.322 (0.118 to 0.720) | 0.414 (0.154 to 0.628) |
| Best training score | | 0.779 (0.734 to 0.818) | 0.743 (0.710 to 0.764) |

- On shuffles, 161 strategies still pass validation (median; 59 to 360).
- **The results on the real data are not better than luck.** Both numbers must be above the range of the shuffles:
- Strategies that pass validation: the median of the real data, 207, is inside the range of the shuffles, 59 to 360.
- Share of the archive that passes: the median of the real data, 0.414, is inside the range of the shuffles, 0.118 to 0.720.


### Each run

| Prices | Seed | Pass the training filter | In the archive | Pass validation | Share of the archive that passes | Best training score |
|---|---|---|---|---|---|---|
| Shuffles | 1 | 520406 | 500 | 77 | 0.154 | 0.779 |
| Shuffles | 2 | 558120 | 500 | 59 | 0.118 | 0.780 |
| Shuffles | 3 | 565960 | 500 | 89 | 0.178 | 0.782 |
| Shuffles | 4 | 504993 | 500 | 152 | 0.304 | 0.764 |
| Shuffles | 5 | 488994 | 500 | 159 | 0.318 | 0.780 |
| Shuffles | 6 | 471892 | 500 | 182 | 0.364 | 0.792 |
| Shuffles | 7 | 469192 | 500 | 140 | 0.280 | 0.757 |
| Shuffles | 8 | 484314 | 500 | 343 | 0.686 | 0.767 |
| Shuffles | 9 | 465152 | 500 | 116 | 0.232 | 0.790 |
| Shuffles | 10 | 537292 | 500 | 360 | 0.720 | 0.789 |
| Shuffles | 11 | 523790 | 500 | 184 | 0.368 | 0.765 |
| Shuffles | 12 | 522754 | 500 | 224 | 0.448 | 0.760 |
| Shuffles | 13 | 585282 | 500 | 84 | 0.168 | 0.765 |
| Shuffles | 14 | 577092 | 500 | 177 | 0.354 | 0.791 |
| Shuffles | 15 | 522351 | 500 | 231 | 0.462 | 0.746 |
| Shuffles | 16 | 554372 | 500 | 308 | 0.616 | 0.791 |
| Shuffles | 17 | 585096 | 500 | 274 | 0.548 | 0.818 |
| Shuffles | 18 | 532509 | 500 | 161 | 0.322 | 0.756 |
| Shuffles | 19 | 390262 | 500 | 107 | 0.214 | 0.734 |
| Real data | 1 | 482954 | 500 | 77 | 0.154 | 0.716 |
| Real data | 2 | 468984 | 500 | 89 | 0.178 | 0.764 |
| Real data | 3 | 456026 | 500 | 266 | 0.532 | 0.726 |
| Real data | 4 | 492727 | 500 | 109 | 0.218 | 0.751 |
| Real data | 5 | 493653 | 500 | 194 | 0.388 | 0.725 |
| Real data | 6 | 489697 | 500 | 255 | 0.510 | 0.757 |
| Real data | 7 | 485913 | 500 | 314 | 0.628 | 0.755 |
| Real data | 8 | 501577 | 500 | 305 | 0.610 | 0.763 |
| Real data | 9 | 499205 | 500 | 215 | 0.430 | 0.735 |
| Real data | 10 | 506340 | 500 | 199 | 0.398 | 0.710 |
