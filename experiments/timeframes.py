"""Makes candles of other sizes from the corrected 1-minute file. Usage: timeframes.py XAUUSD_1m_clean.csv out_folder

Candles start at whole multiples of their size in UTC, like the 1-hour file of clean_xauusd.py. An existing file stays.
"""
import sys
from pathlib import Path

import pandas as pd

source, out = sys.argv[1], Path(sys.argv[2])
m = pd.read_csv(source, usecols=["timestamp", "open", "high", "low", "close"], parse_dates=["timestamp"], index_col="timestamp")
for name, size in {"5m": "5min", "15m": "15min", "30m": "30min", "1h": "1h", "4h": "4h"}.items():
    c = m.resample(size).agg({"open": "first", "high": "max", "low": "min", "close": "last"}).dropna()
    c.index = c.index.strftime("%Y-%m-%dT%H:%M:%SZ")
    path = out / f"XAUUSD_{name}.csv"
    if path.exists():
        print(f"{path} exists")
        continue
    c.rename_axis("time").to_csv(path)
    print(f"{name}: {len(c)} candles, {c.index[0]} to {c.index[-1]}")
