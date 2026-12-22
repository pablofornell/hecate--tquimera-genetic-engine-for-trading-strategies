# Results of the proof experiments

- Tested strategies in each run: 100000
- Training: 2016-05-24 to 2022-08-18, 36870 candles, 6 periods
- Validation: 2022-08-19 to 2024-09-15, 12265 candles
- Final test, not read: 2024-09-16 to 2026-10-14, 12283 candles
- Costs: spread 0.25, commission 3.5 per lot and 0 bps, slippage 0.5 bps, swap long -30 and short 8 per lot, 100 units in a lot, 3 swap nights on wednesday
- Engine: fvbe-engine 0.1.0. Data `a547131b82d0c9d8`, code `5d01fb4e9fe9615a`

## A. Evolution against random generation

Each number is the median of the 20 best strategies of a run, or of all if there are fewer: the total score in training, the period score in validation. Validation removes none of them.

### Real data

| Seed | Training: evolution | Training: random | Evolution | Validation: evolution | Validation: random | Evolution | Strategies |
|---|---|---|---|---|---|---|---|
| 1 | 0.654 | 0.243 | wins | -0.314 | -0.180 | loses | 20 and 20 |
| 2 | 0.645 | 0.208 | wins | -0.298 | -0.237 | loses | 20 and 20 |
| 3 | 0.677 | 0.224 | wins | 0.297 | -0.085 | wins | 20 and 20 |
| 4 | 0.601 | 0.229 | wins | 0.461 | -0.077 | wins | 20 and 20 |
| 5 | 0.631 | 0.220 | wins | -0.176 | -0.319 | wins | 20 and 20 |
| 6 | 0.747 | 0.244 | wins | 0.174 | -0.080 | wins | 20 and 20 |
| 7 | 0.746 | 0.189 | wins | 0.283 | -0.290 | wins | 20 and 20 |
| 8 | 0.614 | 0.240 | wins | 0.345 | -0.301 | wins | 20 and 20 |
| 9 | 0.610 | 0.233 | wins | -0.356 | 0.162 | loses | 20 and 20 |
| 10 | 0.641 | 0.220 | wins | 0.351 | -0.241 | wins | 20 and 20 |

- **Training: evolution is better.** Wins: 10, losses: 0, ties: 0. 9 wins are necessary.
- **Validation: evolution is not better.** Wins: 7, losses: 3, ties: 0. 9 wins are necessary.
- Evolution fits the past better, and no more: the win is only in training.
- All the seeds use the same prices. This is about the method on these prices, not on all markets.

### Planted effect

| Seed | Training: evolution | Training: random | Evolution | Validation: evolution | Validation: random | Evolution | Strategies |
|---|---|---|---|---|---|---|---|
| 1 | 0.729 | 0.381 | wins | 0.809 | 0.424 | wins | 20 and 20 |
| 2 | 0.702 | 0.371 | wins | 0.734 | 0.499 | wins | 20 and 20 |
| 3 | 0.732 | 0.420 | wins | -0.527 | 0.541 | loses | 20 and 20 |
| 4 | 0.710 | 0.379 | wins | 0.514 | 0.446 | wins | 20 and 20 |
| 5 | 0.711 | 0.388 | wins | 0.485 | 0.449 | wins | 20 and 20 |
| 6 | 0.715 | 0.384 | wins | 0.515 | 0.394 | wins | 20 and 20 |
| 7 | 0.714 | 0.394 | wins | 0.431 | 0.509 | loses | 20 and 20 |
| 8 | 0.709 | 0.387 | wins | 0.312 | 0.466 | loses | 20 and 20 |
| 9 | 0.718 | 0.391 | wins | 0.738 | 0.542 | wins | 20 and 20 |
| 10 | 0.767 | 0.382 | wins | 0.198 | 0.513 | loses | 20 and 20 |

- **Training: evolution is better.** Wins: 10, losses: 0, ties: 0. 9 wins are necessary.
- **Validation: evolution is not better.** Wins: 6, losses: 4, ties: 0. 9 wins are necessary.
- Evolution fits the past better, and no more: the win is only in training.
- All the seeds use the same prices. This is about the method on these prices, not on all markets.

The effect: when RSI(14) is below 30 at a close, the mean of the next candle is 0.2 of its volatility above 0; when it is above 70, as much below 0. The exact rule alone, after costs:

`LONG RSI(14) < 30 | EXIT RSI(14) > 30 | SL 5% || SHORT RSI(14) > 70 | EXIT RSI(14) < 70 | SL 5%`

| Part | Score | Net profit | Trades | Sharpe |
|---|---|---|---|---|
| Training period 1 |  | 1013 | 170 | 2.86 |
| Training period 2 |  | 1029 | 177 | 2.68 |
| Training period 3 |  | 755 | 158 | 2.14 |
| Training period 4 |  | 697 | 153 | 1.89 |
| Training period 5 |  | 1129 | 163 | 3.14 |
| Training period 6 |  | 592 | 190 | 1.33 |
| Training | 0.589 | | | |
| Validation | 0.677 | 1698 | 328 | 2.15 |

It passes the training and validation filters.

## B. Prices with nothing to find

Evolution only. The complete archive is validated: the size of the databank is no limit here. Median of the runs, and the lowest and the highest run.

| Strategies | Random walks (10 runs) | Shuffles (10 runs) | Real data (10 runs) |
|---|---|---|---|
| Pass the training filter | 52965.5 (35795 to 64773) | 49375.5 (41713 to 57565) | 48269.5 (44211 to 53329) |
| In the archive | 500 (367 to 500) | 500 (498 to 500) | 500 (500 to 500) |
| Pass validation | 192.5 (1 to 431) | 138.5 (70 to 364) | 226.5 (74 to 442) |
| Share of the archive that passes | 0.385 (0.002 to 0.862) | 0.278 (0.140 to 0.728) | 0.453 (0.148 to 0.884) |
| Best training score | 0.689 (0.628 to 0.778) | 0.713 (0.637 to 0.782) | 0.670 (0.635 to 0.757) |

- On random walks, 192.5 strategies still pass validation (median; 1 to 431).
- On shuffles, 138.5 strategies still pass validation (median; 70 to 364).
- **The results on the real data are not better than luck.** Both numbers must be above the range of the shuffles:
- Strategies that pass validation: the median of the real data, 226.5, is inside the range of the shuffles, 70 to 364.
- Share of the archive that passes: the median of the real data, 0.453, is inside the range of the shuffles, 0.140 to 0.728.


### Each run

| Prices | Seed | Pass the training filter | In the archive | Pass validation | Share of the archive that passes | Best training score |
|---|---|---|---|---|---|---|
| Random walks | 1 | 35795 | 500 | 17 | 0.034 | 0.638 |
| Random walks | 2 | 42697 | 500 | 410 | 0.820 | 0.742 |
| Random walks | 3 | 55338 | 500 | 431 | 0.862 | 0.687 |
| Random walks | 4 | 47361 | 500 | 196 | 0.392 | 0.690 |
| Random walks | 5 | 50593 | 500 | 143 | 0.286 | 0.765 |
| Random walks | 6 | 44917 | 500 | 264 | 0.528 | 0.778 |
| Random walks | 7 | 58185 | 500 | 224 | 0.448 | 0.731 |
| Random walks | 8 | 59648 | 500 | 189 | 0.378 | 0.633 |
| Random walks | 9 | 64773 | 367 | 134 | 0.365 | 0.644 |
| Random walks | 10 | 63858 | 500 | 1 | 0.002 | 0.628 |
| Shuffles | 1 | 49642 | 500 | 70 | 0.140 | 0.679 |
| Shuffles | 2 | 52695 | 500 | 316 | 0.632 | 0.637 |
| Shuffles | 3 | 57565 | 500 | 85 | 0.170 | 0.731 |
| Shuffles | 4 | 51636 | 500 | 100 | 0.200 | 0.724 |
| Shuffles | 5 | 49109 | 500 | 126 | 0.252 | 0.694 |
| Shuffles | 6 | 41713 | 498 | 127 | 0.255 | 0.752 |
| Shuffles | 7 | 51238 | 500 | 185 | 0.370 | 0.702 |
| Shuffles | 8 | 47640 | 500 | 364 | 0.728 | 0.641 |
| Shuffles | 9 | 47193 | 500 | 340 | 0.680 | 0.756 |
| Shuffles | 10 | 43696 | 500 | 150 | 0.300 | 0.782 |
| Real data | 1 | 51620 | 500 | 114 | 0.228 | 0.673 |
| Real data | 2 | 47145 | 500 | 90 | 0.180 | 0.667 |
| Real data | 3 | 51109 | 500 | 371 | 0.742 | 0.691 |
| Real data | 4 | 44211 | 500 | 442 | 0.884 | 0.650 |
| Real data | 5 | 46021 | 500 | 115 | 0.230 | 0.646 |
| Real data | 6 | 49522 | 500 | 376 | 0.752 | 0.757 |
| Real data | 7 | 53329 | 500 | 307 | 0.614 | 0.754 |
| Real data | 8 | 47591 | 500 | 216 | 0.432 | 0.635 |
| Real data | 9 | 48948 | 500 | 74 | 0.148 | 0.647 |
| Real data | 10 | 47239 | 500 | 237 | 0.474 | 0.674 |
