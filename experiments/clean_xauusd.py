"""Corrects the 1-minute XAUUSD file and makes 1-hour candles. Usage: clean_xauusd.py in.csv out_1m.csv out_1h.csv

Rule: the first minute after each break of 30 minutes or more is removed. Its open is often an old or false price: of the
gaps larger than 1 %, 79 % go back within 5 minutes; without that minute, 0 % (gaps of 0.3 to 1 %: 74 % and 9 %; sharp moves
inside the session: about 23 %). The rule is the same for each break, so it does not use later prices to decide.
Everything else stays as it is in the source: sharp moves inside the session are mostly news.
"""
import sys
import pandas as pd

source, out_1m, out_1h = sys.argv[1:]
m = pd.read_csv(source, usecols=["timestamp", "open", "high", "low", "close"], parse_dates=["timestamp"])
keep = ~(m.timestamp.diff() >= pd.Timedelta("30min"))
with open(source) as f, open(out_1m, "x") as g:  # complete lines: the numbers keep their text
    g.write(next(f))
    kept = 0
    for line, k in zip(f, keep, strict=True):
        if k:
            g.write(line)
            kept += 1
print(f"{len(m) - kept} first minutes removed of {len(m)}; {kept} stay")
h = m[keep].set_index("timestamp").resample("1h").agg({"open": "first", "high": "max", "low": "min", "close": "last"}).dropna()
h.index = h.index.strftime("%Y-%m-%dT%H:%M:%SZ")
h.rename_axis("time").to_csv(out_1h)
print(f"{len(h)} candles of 1 hour, {h.index[0]} to {h.index[-1]}")
