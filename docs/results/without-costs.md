# Results of the proof experiments

**These are not the proof runs of the rules: the settings are not the ones of `experiments/xauusd.toml`.**

- Tested strategies in each run: 100000
- Training: 2016-05-24 to 2022-08-18, 36870 candles, 6 periods
- Validation: 2022-08-19 to 2024-09-15, 12265 candles
- Final test, not read: 2024-09-16 to 2026-10-14, 12283 candles
- Costs: spread 0, commission 0 per lot and 0 bps, slippage 0 bps, swap long 0 and short 0 per lot, 100 units in a lot, 3 swap nights on wednesday
- Engine: fvbe-engine 0.1.0. Data `a547131b82d0c9d8`, code `5d01fb4e9fe9615a`

## A. Evolution against random generation

Each number is the median of the 20 best strategies of a run, or of all if there are fewer: the total score in training, the period score in validation. Validation removes none of them.

### Real data

| Seed | Training: evolution | Training: random | Evolution | Validation: evolution | Validation: random | Evolution | Strategies |
|---|---|---|---|---|---|---|---|
| 1 | 0.696 | 0.426 | wins | 0.605 | 0.074 | wins | 20 and 20 |
| 2 | 0.647 | 0.416 | wins | 0.265 | 0.358 | loses | 20 and 20 |
| 3 | 0.647 | 0.425 | wins | 0.524 | 0.351 | wins | 20 and 20 |
| 4 | 0.688 | 0.419 | wins | 0.183 | 0.274 | loses | 20 and 20 |
| 5 | 0.672 | 0.417 | wins | 0.422 | 0.190 | wins | 20 and 20 |
| 6 | 0.613 | 0.410 | wins | 0.348 | 0.220 | wins | 20 and 20 |
| 7 | 0.677 | 0.406 | wins | 0.102 | -0.043 | wins | 20 and 20 |
| 8 | 0.632 | 0.432 | wins | 0.521 | 0.391 | wins | 20 and 20 |
| 9 | 0.693 | 0.449 | wins | 0.114 | 0.329 | loses | 20 and 20 |
| 10 | 0.686 | 0.413 | wins | 0.517 | 0.277 | wins | 20 and 20 |

- **Training: evolution is better.** Wins: 10, losses: 0, ties: 0. 9 wins are necessary.
- **Validation: evolution is not better.** Wins: 7, losses: 3, ties: 0. 9 wins are necessary.
- Evolution fits the past better, and no more: the win is only in training.
- All the seeds use the same prices. This is about the method on these prices, not on all markets.

### Planted effect

| Seed | Training: evolution | Training: random | Evolution | Validation: evolution | Validation: random | Evolution | Strategies |
|---|---|---|---|---|---|---|---|
| 1 | 0.765 | 0.505 | wins | 0.757 | 0.636 | wins | 20 and 20 |
| 2 | 0.771 | 0.530 | wins | 0.722 | 0.664 | wins | 20 and 20 |
| 3 | 0.762 | 0.550 | wins | 0.213 | 0.694 | loses | 20 and 20 |
| 4 | 0.764 | 0.516 | wins | 0.819 | 0.586 | wins | 20 and 20 |
| 5 | 0.770 | 0.505 | wins | 0.753 | 0.595 | wins | 20 and 20 |
| 6 | 0.778 | 0.525 | wins | 0.640 | 0.567 | wins | 20 and 20 |
| 7 | 0.778 | 0.543 | wins | 0.773 | 0.588 | wins | 20 and 20 |
| 8 | 0.772 | 0.515 | wins | 0.764 | 0.572 | wins | 20 and 20 |
| 9 | 0.749 | 0.519 | wins | 0.768 | 0.672 | wins | 20 and 20 |
| 10 | 0.766 | 0.520 | wins | 0.753 | 0.643 | wins | 20 and 20 |

- **Training: evolution is better.** Wins: 10, losses: 0, ties: 0. 9 wins are necessary.
- **Validation: evolution is better.** Wins: 9, losses: 1, ties: 0. 9 wins are necessary.
- All the seeds use the same prices. This is about the method on these prices, not on all markets.

The effect: when RSI(14) is below 30 at a close, the mean of the next candle is 0.2 of its volatility above 0; when it is above 70, as much below 0. The exact rule alone, after costs:

`LONG RSI(14) < 30 | EXIT RSI(14) > 30 | SL 5% || SHORT RSI(14) > 70 | EXIT RSI(14) < 70 | SL 5%`

| Part | Score | Net profit | Trades | Sharpe |
|---|---|---|---|---|
| Training period 1 |  | 1598 | 170 | 4.47 |
| Training period 2 |  | 1623 | 177 | 4.20 |
| Training period 3 |  | 1283 | 158 | 3.62 |
| Training period 4 |  | 1293 | 153 | 3.50 |
| Training period 5 |  | 1834 | 163 | 5.07 |
| Training period 6 |  | 1407 | 190 | 3.15 |
| Training | 0.721 | | | |
| Validation | 0.832 | 3395 | 328 | 4.28 |

It passes the training and validation filters.

## B. Prices with nothing to find

Evolution only. The complete archive is validated: the size of the databank is no limit here. Median of the runs, and the lowest and the highest run.

| Strategies | Random walks (10 runs) | Shuffles (10 runs) | Real data (10 runs) |
|---|---|---|---|
| Pass the training filter | 68635 (61699 to 75563) | 70862.5 (63666 to 76580) | 72564 (67267 to 75885) |
| In the archive | 500 (500 to 500) | 500 (500 to 500) | 500 (500 to 500) |
| Pass validation | 257 (46 to 474) | 391.5 (41 to 456) | 410 (282 to 449) |
| Share of the archive that passes | 0.514 (0.092 to 0.948) | 0.783 (0.082 to 0.912) | 0.820 (0.564 to 0.898) |
| Best training score | 0.702 (0.674 to 0.794) | 0.742 (0.677 to 0.803) | 0.705 (0.636 to 0.714) |

- On random walks, 257 strategies still pass validation (median; 46 to 474).
- On shuffles, 391.5 strategies still pass validation (median; 41 to 456).
- **The results on the real data are not better than luck.** Both numbers must be above the range of the shuffles:
- Strategies that pass validation: the median of the real data, 410, is inside the range of the shuffles, 41 to 456.
- Share of the archive that passes: the median of the real data, 0.820, is inside the range of the shuffles, 0.082 to 0.912.


### Each run

| Prices | Seed | Pass the training filter | In the archive | Pass validation | Share of the archive that passes | Best training score |
|---|---|---|---|---|---|---|
| Random walks | 1 | 63532 | 500 | 182 | 0.364 | 0.710 |
| Random walks | 2 | 63446 | 500 | 429 | 0.858 | 0.682 |
| Random walks | 3 | 64175 | 500 | 418 | 0.836 | 0.674 |
| Random walks | 4 | 61699 | 500 | 332 | 0.664 | 0.704 |
| Random walks | 5 | 70003 | 500 | 82 | 0.164 | 0.794 |
| Random walks | 6 | 67267 | 500 | 474 | 0.948 | 0.683 |
| Random walks | 7 | 75563 | 500 | 348 | 0.696 | 0.712 |
| Random walks | 8 | 72160 | 500 | 171 | 0.342 | 0.705 |
| Random walks | 9 | 73722 | 500 | 167 | 0.334 | 0.685 |
| Random walks | 10 | 74320 | 500 | 46 | 0.092 | 0.700 |
| Shuffles | 1 | 71919 | 500 | 41 | 0.082 | 0.803 |
| Shuffles | 2 | 71047 | 500 | 454 | 0.908 | 0.742 |
| Shuffles | 3 | 76580 | 500 | 400 | 0.800 | 0.747 |
| Shuffles | 4 | 71850 | 500 | 298 | 0.596 | 0.677 |
| Shuffles | 5 | 69208 | 500 | 410 | 0.820 | 0.693 |
| Shuffles | 6 | 72013 | 500 | 161 | 0.322 | 0.743 |
| Shuffles | 7 | 64899 | 500 | 332 | 0.664 | 0.689 |
| Shuffles | 8 | 70678 | 500 | 420 | 0.840 | 0.769 |
| Shuffles | 9 | 63666 | 500 | 456 | 0.912 | 0.724 |
| Shuffles | 10 | 65723 | 500 | 383 | 0.766 | 0.768 |
| Real data | 1 | 75885 | 500 | 426 | 0.852 | 0.711 |
| Real data | 2 | 67267 | 500 | 411 | 0.822 | 0.668 |
| Real data | 3 | 73898 | 500 | 449 | 0.898 | 0.679 |
| Real data | 4 | 71095 | 500 | 354 | 0.708 | 0.709 |
| Real data | 5 | 71413 | 500 | 362 | 0.724 | 0.701 |
| Real data | 6 | 70390 | 500 | 438 | 0.876 | 0.636 |
| Real data | 7 | 75738 | 500 | 282 | 0.564 | 0.693 |
| Real data | 8 | 72088 | 500 | 425 | 0.850 | 0.714 |
| Real data | 9 | 73040 | 500 | 409 | 0.818 | 0.708 |
| Real data | 10 | 73426 | 500 | 397 | 0.794 | 0.713 |
