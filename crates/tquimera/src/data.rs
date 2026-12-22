//! The candles of a run: CSV, the date split and the training periods.
use crate::{Candles, Error, Result, Settings};
use chrono::{DateTime, Datelike, Months, Timelike, Weekday};
use chrono_tz::America::New_York;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::ops::Range;
use std::path::Path;

const DAY_MS: i64 = 86_400_000;

/// The roll of the swap: this hour in New York, also with daylight saving time.
const ROLL_HOUR: u32 = 17;

/// Times of the first and the last candle, Unix milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub from: i64,
    pub to: i64,
    pub candles: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Split {
    pub training: Part,
    pub periods: Vec<Part>,
    pub validation: Part,
    pub test: Part,
}

/// What evolution sees: the training candles only.
#[derive(Debug, Clone)]
pub struct Training {
    pub candles: Candles,
    /// One window per training period.
    pub windows: Vec<Range<usize>>,
}

#[derive(Debug, Clone)]
pub struct Validation {
    /// Training and validation candles: the indicators need the history.
    pub candles: Candles,
    pub window: Range<usize>,
}

/// It holds no candle of the final test; [`Split::test`] has only its dates and count.
#[derive(Debug, Clone)]
pub struct Dataset {
    pub split: Split,
    pub training: Training,
    pub validation: Validation,
    /// False if the volume is 0 on every training candle.
    pub has_volume: bool,
    /// SHA-256 of the prices of the training and validation candles. The swap nights are not in
    /// it: they come from the times and from a setting.
    pub hash: String,
}

/// Reads a CSV file of candles (see `fvbe_engine::data::read_csv`) and splits it. A volume of
/// -1 on every row means "no volume".
pub fn load(path: &Path, settings: &Settings) -> Result<Dataset> {
    let fail = |e: &dyn std::fmt::Display| Error::new(format!("{}: {e}", path.display()));
    let bytes = std::fs::read(path).map_err(|e| fail(&e))?;
    let rewritten = std::str::from_utf8(&bytes)
        .ok()
        .and_then(drop_absent_volume);
    let text = rewritten.as_ref().map_or(&bytes[..], |t| t.as_bytes());
    let candles = fvbe_engine::data::read_csv(text).map_err(|e| fail(&e))?;
    prepare(candles, settings)
}

/// The text with empty volume cells, if the volume is -1 on every row; the engine reads an empty
/// cell as 0 and refuses a negative one. `None` leaves the file as it is, so that the engine
/// reports what is wrong with it.
fn drop_absent_volume(text: &str) -> Option<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // The delimiter and the volume column, from the header.
    let mut header = None;
    let mut rows = 0;
    let mut out = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim().is_empty() {
            out.push(line.to_string());
            continue;
        }
        match header {
            None => {
                let count = |c| line.matches(c).count();
                let delimiter = if count(';') > count(',') { ';' } else { ',' };
                header = Some((delimiter, volume_column(fields(line, delimiter))?));
                out.push(line.to_string());
            }
            Some((delimiter, column)) => {
                let mut cells: Vec<&str> = fields(line, delimiter).collect();
                let cell = cells.get_mut(column)?;
                if unquoted(cell).parse() != Ok(-1.0_f64) {
                    return None;
                }
                *cell = "";
                rows += 1;
                out.push(cells.join(delimiter.encode_utf8(&mut [0; 4])));
            }
        }
    }
    (rows > 0).then(|| out.join("\n"))
}

/// The fields of a line. A delimiter between quotes does not split.
fn fields(line: &str, delimiter: char) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    line.split(move |c| {
        quoted ^= c == '"';
        c == delimiter && !quoted
    })
}

fn unquoted(field: &str) -> &str {
    field.trim().trim_matches('"').trim()
}

/// The column that the engine takes as volume: `volume`, else the first name like it.
fn volume_column<'a>(header: impl Iterator<Item = &'a str>) -> Option<usize> {
    let names: Vec<String> = header
        .map(|h| unquoted(h).to_ascii_lowercase().replace(' ', "_"))
        .collect();
    let like_volume = |n: &String| {
        n.starts_with("volume")
            || n.strip_prefix("vol")
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphabetic()))
    };
    names
        .iter()
        .position(|n| n == "volume")
        .or_else(|| names.iter().position(like_volume))
}

/// Splits the candles into training, validation and final test, in time order.
pub fn prepare(candles: Candles, settings: &Settings) -> Result<Dataset> {
    let dates = settings.split.check()?;
    let time = candles.time();
    let (first, last) = (time[0], time[time.len() - 1]);
    // Also keeps the arithmetic below far from the limits of i64.
    if [first, last]
        .iter()
        .any(|&t| DateTime::from_timestamp_millis(t).is_none())
    {
        return Err(Error::new("the data has a time that is not a date"));
    }
    let (validation_start, test_start) = dates.unwrap_or_else(|| {
        // The first UTC midnight at or after this share of the time span. The share is rounded
        // to 1 ms first: float noise must not move an exact midnight to the next day.
        let border = |percent: f64| {
            let at = first + ((last - first) as f64 * percent / 100.0).round() as i64;
            (at + DAY_MS - 1).div_euclid(DAY_MS) * DAY_MS
        };
        let s = &settings.split;
        (
            border(s.training_percent),
            border(s.training_percent + s.validation_percent),
        )
    });
    let training_end = time.partition_point(|&t| t < validation_start);
    let validation_end = time.partition_point(|&t| t < test_start);
    let training = part(time, 0..training_end, "the training part")?;
    let validation = part(time, training_end..validation_end, "the validation part")?;
    let test = part(time, validation_end..time.len(), "the final test part")?;
    let windows = period_windows(
        &time[..training_end],
        validation_start,
        settings.split.period_months,
    );
    let periods = windows
        .iter()
        .enumerate()
        .map(|(i, w)| part(time, w.clone(), &format!("training period {}", i + 1)))
        .collect::<Result<_>>()?;

    // Not of the final test: what is there must not change the earlier parts.
    let triple = triple_swap_day(&settings.costs.triple_swap_day)?;
    let nights = swap_nights(&time[..validation_end], triple)?;
    let training_candles = head(&candles, &nights[..training_end])?;
    let validation_candles = head(&candles, &nights)?;
    Ok(Dataset {
        split: Split {
            training,
            periods,
            validation,
            test,
        },
        has_volume: training_candles.volume().iter().any(|&v| v != 0.0),
        hash: hash(&validation_candles),
        training: Training {
            candles: training_candles,
            windows,
        },
        validation: Validation {
            candles: validation_candles,
            window: training_end..validation_end,
        },
    })
}

fn part(time: &[i64], window: Range<usize>, what: &str) -> Result<Part> {
    let candles = window.len();
    if candles < 2 {
        return Err(Error::new(format!(
            "{what} has {candles} candles, at least 2 are necessary: check the split settings \
             and the dates of the data"
        )));
    }
    Ok(Part {
        from: time[window.start],
        to: time[window.end - 1],
        candles,
    })
}

/// Windows of `months` calendar months from the first candle; `end` is where training ends. Each
/// border counts from the first candle, so from 31 January: 29 February, then 31 March.
fn period_windows(time: &[i64], end: i64, months: u32) -> Vec<Range<usize>> {
    let first = DateTime::from_timestamp_millis(time[0]);
    let border = |k: u32| {
        first
            .zip(months.checked_mul(k))
            .and_then(|(t, m)| t.checked_add_months(Months::new(m)))
            .map_or(i64::MAX, |t| t.timestamp_millis())
    };
    let mut starts = vec![time[0]];
    let mut k = 1;
    while border(k) < end {
        starts.push(border(k));
        k += 1;
    }
    // A last piece shorter than half a period joins the period before it.
    let last = starts[starts.len() - 1];
    if starts.len() > 1 && 2 * (end - last) < border(k).saturating_sub(last) {
        starts.pop();
    }
    let index: Vec<usize> = starts
        .iter()
        .map(|&s| time.partition_point(|&t| t < s))
        .chain([time.len()])
        .collect();
    index.windows(2).map(|w| w[0]..w[1]).collect()
}

/// The first candles, one for each value of `nights`.
fn head(c: &Candles, nights: &[u8]) -> Result<Candles> {
    let n = nights.len();
    let take = |column: &[f64]| column[..n].to_vec();
    let candles = Candles::new(
        c.time()[..n].to_vec(),
        take(c.open()),
        take(c.high()),
        take(c.low()),
        take(c.close()),
        take(c.volume()),
    )?;
    Ok(candles.with_nights(nights.to_vec())?)
}

/// The setting `costs.triple_swap_day`.
pub(crate) fn triple_swap_day(name: &str) -> Result<Weekday> {
    match name {
        "monday" => Ok(Weekday::Mon),
        "tuesday" => Ok(Weekday::Tue),
        "wednesday" => Ok(Weekday::Wed),
        "thursday" => Ok(Weekday::Thu),
        "friday" => Ok(Weekday::Fri),
        _ => Err(Error::new(
            "setting costs.triple_swap_day: must be monday, tuesday, wednesday, thursday or friday",
        )),
    }
}

/// The swap nights of each candle (SPEC section 1): the rolls after the open time of the candle
/// before it, up to and including its own open time. The first candle has none. The times
/// increase.
pub(crate) fn swap_nights(time: &[i64], triple: Weekday) -> Result<Vec<u8>> {
    let mut before = None;
    time.iter()
        .map(|&t| {
            let now = nights_until(t, triple)?;
            let nights = now - before.replace(now).unwrap_or(now);
            u8::try_from(nights).map_err(|_| {
                // The time is a date: `nights_until` read it.
                let at = DateTime::from_timestamp_millis(t)
                    .map_or(t.to_string(), |d| d.format("%Y-%m-%d %H:%M").to_string());
                Error::new(format!(
                    "the data has a gap of {nights} swap nights before the candle of {at} UTC: \
                     at most 255 are possible"
                ))
            })
        })
        .collect()
}

/// The nights of all the days up to the last roll at or before `time`, counted from a fixed day
/// long ago: only differences have a use.
fn nights_until(time: i64, triple: Weekday) -> Result<i64> {
    let not_a_date = || Error::new("the data has a time that is not a date");
    let local = DateTime::from_timestamp_millis(time)
        .ok_or_else(not_a_date)?
        .with_timezone(&New_York)
        .naive_local();
    let mut day = local.date();
    if local.hour() < ROLL_HOUR {
        day = day.pred_opt().ok_or_else(not_a_date)?;
    }
    // Days since a Monday: 1 January of the year 1.
    let days = i64::from(day.num_days_from_ce()) - 1;
    // Monday to Friday count 1, the triple day 3, the weekend 0: 7 in each week.
    let triple = i64::from(triple.num_days_from_monday());
    let of_this_week: i64 = (0..=days.rem_euclid(7))
        .map(|d| match d {
            d if d == triple => 3,
            0..=4 => 1,
            _ => 0,
        })
        .sum();
    Ok(days.div_euclid(7) * 7 + of_this_week)
}

fn hash(c: &Candles) -> String {
    let mut sha = Sha256::new();
    for t in c.time() {
        sha.update(t.to_le_bytes());
    }
    for column in [c.open(), c.high(), c.low(), c.close(), c.volume()] {
        for v in column {
            sha.update(v.to_le_bytes());
        }
    }
    format!("{:x}", sha.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR_MS: i64 = 3_600_000;

    /// Unix milliseconds of `YYYY-MM-DD`.
    fn day(text: &str) -> i64 {
        let date: chrono::NaiveDate = text.parse().unwrap();
        date.and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp_millis()
    }

    /// Six columns: time, open, high, low, close, volume.
    #[derive(Clone)]
    struct Raw(Vec<i64>, [Vec<f64>; 5]);

    impl Raw {
        fn new(time: Vec<i64>) -> Self {
            let price = |i: usize, add: f64| 100.0 + (i % 17) as f64 + add;
            let column = |add: f64| (0..time.len()).map(|i| price(i, add)).collect();
            let columns = [
                column(1.0),
                column(3.0),
                column(0.0),
                column(2.0),
                column(5.0),
            ];
            Self(time, columns)
        }

        /// `count` candles from `from`, `step` apart.
        fn every(step: i64, from: i64, count: usize) -> Self {
            Self::new((0..count as i64).map(|i| from + i * step).collect())
        }

        fn daily(from: &str, to: &str) -> Self {
            let count = (day(to) - day(from)) / DAY_MS + 1;
            Self::every(DAY_MS, day(from), count as usize)
        }

        fn candles(&self) -> Candles {
            let [o, h, l, c, v] = self.1.clone();
            Candles::new(self.0.clone(), o, h, l, c, v).unwrap()
        }
    }

    fn by_dates(validation: &str, test: &str, months: u32) -> Settings {
        let mut s = Settings::default();
        s.split.validation_from = Some(validation.into());
        s.split.test_from = Some(test.into());
        s.split.period_months = months;
        s
    }

    fn message(raw: &Raw, settings: &Settings) -> String {
        prepare(raw.candles(), settings).unwrap_err().to_string()
    }

    #[test]
    fn percent_borders_are_utc_midnights() {
        // A span of 100 days that starts at 05:00: the shares of 60 % and 80 % are at 05:00 too.
        let raw = Raw::every(HOUR_MS, day("2020-01-01") + 5 * HOUR_MS, 2401);
        let d = prepare(raw.candles(), &Settings::default()).unwrap();
        assert_eq!(d.split.validation.from, day("2020-03-02"));
        assert_eq!(d.split.training.to, day("2020-03-02") - HOUR_MS);
        assert_eq!(d.split.test.from, day("2020-03-22"));
        assert_eq!(d.split.validation.to, day("2020-03-22") - HOUR_MS);

        // A share that is exactly a midnight is the border.
        let raw = Raw::every(HOUR_MS, day("2020-01-01"), 2401);
        let d = prepare(raw.candles(), &Settings::default()).unwrap();
        assert_eq!(d.split.training.candles, 60 * 24);
        assert_eq!(d.split.validation.from, day("2020-03-01"));
        assert_eq!(d.split.test.from, day("2020-03-21"));
        assert_eq!(d.split.test.candles, 20 * 24 + 1);
        assert_eq!(d.split.test.to, raw.0[2400]);
        assert_eq!(d.validation.window, 60 * 24..80 * 24);
        assert_eq!(d.validation.candles.len(), 80 * 24);
        assert_eq!(d.training.candles.len(), 60 * 24);
    }

    #[test]
    fn exact_dates() {
        let raw = Raw::daily("2020-01-01", "2020-06-30");
        let d = prepare(raw.candles(), &by_dates("2020-03-01", "2020-05-01", 12)).unwrap();
        let part = |from, to, candles| Part {
            from: day(from),
            to: day(to),
            candles,
        };
        assert_eq!(d.split.training, part("2020-01-01", "2020-02-29", 60));
        assert_eq!(d.split.validation, part("2020-03-01", "2020-04-30", 61));
        assert_eq!(d.split.test, part("2020-05-01", "2020-06-30", 61));
        assert_eq!(d.split.periods, [d.split.training]);
    }

    #[test]
    fn a_bad_split_is_an_error() {
        let raw = Raw::daily("2020-01-01", "2020-06-30");
        let m = message(&raw, &by_dates("2020-02-30", "2020-05-01", 12));
        assert!(
            m.contains("validation_from") && m.contains("2020-02-30"),
            "{m}"
        );
        let mut one = Settings::default();
        one.split.test_from = Some("2020-05-01".into());
        assert!(message(&raw, &one).contains("validation_from"));
        let mut sum = Settings::default();
        sum.split.training_percent = 70.0;
        assert!(message(&raw, &sum).contains("not 100"));
        // Each part needs 2 candles.
        for (validation, test, what) in [
            ("2020-01-02", "2020-05-01", "the training part has 1 "),
            ("2020-03-01", "2020-03-02", "the validation part has 1 "),
            ("2020-03-01", "2020-06-30", "the final test part has 1 "),
            ("2021-01-01", "2022-01-01", "the validation part has 0 "),
        ] {
            let m = message(&raw, &by_dates(validation, test, 12));
            assert!(m.contains(what), "{m}");
        }
        // And each period: here there is no data in February.
        let mut time = Raw::daily("2020-01-01", "2020-01-31").0;
        time.extend(Raw::daily("2020-03-01", "2020-06-30").0);
        let m = message(&Raw::new(time), &by_dates("2020-05-01", "2020-06-01", 1));
        assert!(m.contains("training period 2 has 0 "), "{m}");
    }

    /// The first day of each period, after checking that the windows tile the training part.
    fn periods(from: &str, validation: &str, months: u32) -> Vec<i64> {
        let raw = Raw::daily(from, "2026-12-31");
        let d = prepare(raw.candles(), &by_dates(validation, "2026-07-01", months)).unwrap();
        let windows = &d.training.windows;
        assert_eq!(windows[0].start, 0);
        assert_eq!(windows[windows.len() - 1].end, d.training.candles.len());
        assert!(windows.windows(2).all(|w| w[0].end == w[1].start));
        assert_eq!(windows.len(), d.split.periods.len());
        for (w, p) in windows.iter().zip(&d.split.periods) {
            assert!(w.len() >= 2);
            assert_eq!((p.from, p.to), (raw.0[w.start], raw.0[w.end - 1]));
            assert_eq!(p.candles, w.len());
        }
        d.split.periods.iter().map(|p| p.from).collect()
    }

    fn days(list: &[&str]) -> Vec<i64> {
        list.iter().map(|d| day(d)).collect()
    }

    #[test]
    fn periods_are_calendar_months_from_the_first_candle() {
        assert_eq!(
            periods("2020-01-31", "2020-07-01", 1),
            days(&[
                "2020-01-31",
                "2020-02-29",
                "2020-03-31",
                "2020-04-30",
                "2020-05-31"
            ])
        );
        // From a leap day, the next leap day is again the 29th.
        assert_eq!(
            periods("2020-02-29", "2025-01-01", 12),
            days(&[
                "2020-02-29",
                "2021-02-28",
                "2022-02-28",
                "2023-02-28",
                "2024-02-29"
            ])
        );
        assert_eq!(
            periods("2021-05-17", "2022-02-01", 3),
            days(&["2021-05-17", "2021-08-17", "2021-11-17"])
        );
    }

    #[test]
    fn a_short_last_piece_joins_the_period_before() {
        // Half of the year 2021 is 182.5 days.
        assert_eq!(
            periods("2020-01-01", "2021-07-02", 12),
            days(&["2020-01-01"])
        );
        assert_eq!(
            periods("2020-01-01", "2021-07-03", 12),
            days(&["2020-01-01", "2021-01-01"])
        );
        // Exactly half is not shorter: April has 30 days.
        assert_eq!(
            periods("2020-01-01", "2020-04-16", 1),
            days(&["2020-01-01", "2020-02-01", "2020-03-01", "2020-04-01"])
        );
        // A training part shorter than one period is one period.
        assert_eq!(
            periods("2020-01-01", "2020-02-01", 12),
            days(&["2020-01-01"])
        );
        // A whole period at the end stays.
        assert_eq!(
            periods("2020-01-01", "2022-01-01", 12),
            days(&["2020-01-01", "2021-01-01"])
        );
    }

    #[test]
    fn later_candles_do_not_change_earlier_parts() {
        let raw = Raw::daily("2020-01-01", "2020-06-30");
        let settings = by_dates("2020-03-01", "2020-05-01", 1);
        let load = |raw: &Raw| prepare(raw.candles(), &settings).unwrap();
        let base = load(&raw);
        let changed = |index: usize, column: usize| {
            let mut other = raw.clone();
            // High goes up and low goes down, so the candle stays valid.
            other.1[column][index] += if column == 2 { -0.5 } else { 0.5 };
            load(&other)
        };
        let first_test = base.validation.candles.len();
        for index in first_test..raw.0.len() {
            for column in [1, 2, 4] {
                let d = changed(index, column);
                assert_eq!(d.training.candles, base.training.candles);
                assert_eq!(d.validation.candles, base.validation.candles);
                assert_eq!(d.hash, base.hash);
                assert_eq!(d.split, base.split);
            }
        }
        // Every column of the last validation candle and of a training candle is in the hash.
        for column in [1, 2, 4] {
            let d = changed(first_test - 1, column);
            assert_eq!(d.training.candles, base.training.candles);
            assert_ne!(d.validation.candles, base.validation.candles);
            assert_ne!(d.hash, base.hash);
            assert_ne!(changed(0, column).hash, base.hash);
        }
        assert_eq!(base.hash.len(), 64);
    }

    #[test]
    fn the_hash_is_the_sha_of_the_columns() {
        let mut raw = Raw::daily("2020-01-01", "2020-01-06");
        let d = prepare(raw.candles(), &by_dates("2020-01-03", "2020-01-05", 1)).unwrap();
        let mut bytes: Vec<u8> = raw.0[..4].iter().flat_map(|t| t.to_le_bytes()).collect();
        for column in &mut raw.1 {
            bytes.extend(column[..4].iter().flat_map(|v| v.to_le_bytes()));
        }
        assert_eq!(d.hash, format!("{:x}", Sha256::digest(bytes)));
    }

    #[test]
    fn volume_counts_only_in_training() {
        let mut raw = Raw::daily("2020-01-01", "2020-06-30");
        raw.1[4] = vec![0.0; raw.0.len()];
        let settings = by_dates("2020-03-01", "2020-05-01", 12);
        raw.1[4][100] = 7.0; // in validation
        assert!(!prepare(raw.candles(), &settings).unwrap().has_volume);
        raw.1[4][10] = 7.0;
        assert!(prepare(raw.candles(), &settings).unwrap().has_volume);
    }

    /// `load` of a temporary file with this text.
    fn load_text(name: &str, text: &str) -> Result<Dataset> {
        let path = std::env::temp_dir().join(format!("tquimera-{name}-{}.csv", std::process::id()));
        std::fs::write(&path, text).unwrap();
        let dataset = load(&path, &by_dates("2020-01-03", "2020-01-05", 1));
        std::fs::remove_file(&path).unwrap();
        dataset
    }

    fn csv(header: &str, volumes: [&str; 6], delimiter: &str) -> String {
        let mut text = header.replace(',', delimiter) + "\r\n";
        for (i, v) in volumes.iter().enumerate() {
            let row = format!("2020-01-0{},1,2,3,0.5,{v},9", i + 1);
            text += &(row.replace(',', delimiter) + "\r\n");
        }
        text
    }

    #[test]
    fn a_volume_of_minus_1_on_every_row_is_no_volume() {
        let header = "timestamp,open,close,high,low,volume,average";
        for (header, delimiter) in [
            (header, ","),
            (header, ";"),
            ("\u{feff}Date,Open,Close,High,Low,\"Vol.\",x", ","),
        ] {
            let d = load_text("none", &csv(header, ["-1.0"; 6], delimiter)).unwrap();
            assert!(!d.has_volume);
            assert_eq!(d.validation.candles.volume(), [0.0; 4]);
            assert_eq!(d.validation.candles.close(), [2.0; 4]);
            assert_eq!(d.validation.candles.high(), [3.0; 4]);
        }
        // Real volumes stay.
        let d = load_text("real", &csv(header, ["5"; 6], ",")).unwrap();
        assert_eq!(d.validation.candles.volume(), [5.0; 4]);
        assert!(d.has_volume);
        // Any mix is an error, also with the other value in the last row.
        for volumes in [
            ["-1", "-1", "-1", "-1", "-1", "5"],
            ["5", "-1", "-1", "-1", "-1", "-1"],
            ["-1", "-1", "", "-1", "-1", "-1"],
            ["-2"; 6],
        ] {
            let m = load_text("mix", &csv(header, volumes, ","))
                .unwrap_err()
                .to_string();
            assert!(
                m.contains("volume is negative") && m.contains(".csv"),
                "{m}"
            );
        }
    }

    #[test]
    fn a_quoted_delimiter_does_not_move_the_volume() {
        let mut text = String::from("note,time,open,high,low,close,volume\n");
        for i in 1..=6 {
            text += &format!("\"a,b\",2020-01-0{i},1,3,0.5,2,\"-1\"\n");
        }
        assert!(!load_text("quoted", &text).unwrap().has_volume);
    }

    #[test]
    fn a_file_that_is_not_there_is_named() {
        let m = load(Path::new("/no/such.csv"), &Settings::default())
            .unwrap_err()
            .to_string();
        assert!(m.contains("/no/such.csv"), "{m}");
    }

    /// Unix milliseconds of `YYYY-MM-DD HH:MM`, UTC. The roll at 17:00 New York is 22:00 UTC in
    /// winter and 21:00 UTC in summer.
    fn utc(text: &str) -> i64 {
        chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M")
            .unwrap()
            .and_utc()
            .timestamp_millis()
    }

    /// The candles with nights, as their time and count, of candles every `step` from `from` to
    /// `to`, both included.
    fn rolls(step: i64, from: &str, to: &str, triple: Weekday) -> Vec<(i64, u8)> {
        let time: Vec<i64> = (utc(from)..=utc(to)).step_by(step as usize).collect();
        let nights = swap_nights(&time, triple).unwrap();
        assert_eq!(nights[0], 0);
        time.into_iter()
            .zip(nights)
            .filter(|&(_, n)| n != 0)
            .collect()
    }

    fn at(list: &[(&str, u8)]) -> Vec<(i64, u8)> {
        list.iter().map(|&(t, n)| (utc(t), n)).collect()
    }

    #[test]
    fn the_roll_is_at_17_in_new_york_with_the_triple_day() {
        // Winter. 6 January 2021 is a Wednesday.
        assert_eq!(
            rolls(
                HOUR_MS,
                "2021-01-05 00:00",
                "2021-01-07 23:00",
                Weekday::Wed
            ),
            at(&[
                ("2021-01-05 22:00", 1),
                ("2021-01-06 22:00", 3),
                ("2021-01-07 22:00", 1),
            ])
        );
        // Summer.
        assert_eq!(
            rolls(
                HOUR_MS,
                "2021-07-06 00:00",
                "2021-07-08 23:00",
                Weekday::Wed
            ),
            at(&[
                ("2021-07-06 21:00", 1),
                ("2021-07-07 21:00", 3),
                ("2021-07-08 21:00", 1),
            ])
        );
    }

    #[test]
    fn the_roll_moves_with_the_clock_change() {
        // The clock goes forward on Sunday 14 March and back on Sunday 7 November 2021. The
        // weekend has no nights.
        assert_eq!(
            rolls(
                HOUR_MS,
                "2021-03-12 00:00",
                "2021-03-15 23:00",
                Weekday::Wed
            ),
            at(&[("2021-03-12 22:00", 1), ("2021-03-15 21:00", 1)])
        );
        assert_eq!(
            rolls(
                HOUR_MS,
                "2021-11-05 00:00",
                "2021-11-08 23:00",
                Weekday::Wed
            ),
            at(&[("2021-11-05 21:00", 1), ("2021-11-08 22:00", 1)])
        );
    }

    #[test]
    fn a_candle_that_opens_at_the_roll_gets_the_night() {
        let roll = utc("2021-01-05 22:00");
        for (second, expected) in [
            (roll - 1, [0, 0, 1]),
            (roll, [0, 1, 0]),
            (roll + 1, [0, 1, 0]),
        ] {
            let time = [roll - HOUR_MS, second, roll + HOUR_MS];
            assert_eq!(swap_nights(&time, Weekday::Wed).unwrap(), expected);
        }
    }

    #[test]
    fn long_candles_and_gaps() {
        // Friday evening to Sunday evening: only the roll of Friday.
        let weekend = [utc("2021-01-08 21:00"), utc("2021-01-10 23:00")];
        assert_eq!(swap_nights(&weekend, Weekday::Wed).unwrap(), [0, 1]);
        assert_eq!(swap_nights(&weekend, Weekday::Fri).unwrap(), [0, 3]);
        // 4 hours.
        assert_eq!(
            rolls(
                4 * HOUR_MS,
                "2021-01-06 18:00",
                "2021-01-07 02:00",
                Weekday::Wed
            ),
            at(&[("2021-01-06 22:00", 3)])
        );
        assert_eq!(
            rolls(
                4 * HOUR_MS,
                "2021-07-07 16:00",
                "2021-07-08 04:00",
                Weekday::Wed
            ),
            at(&[("2021-07-08 00:00", 3)])
        );
        // Days, from Monday 4 to Tuesday 12 January: each night in the candle after it.
        assert_eq!(
            rolls(DAY_MS, "2021-01-04 00:00", "2021-01-12 00:00", Weekday::Wed),
            at(&[
                ("2021-01-05 00:00", 1),
                ("2021-01-06 00:00", 1),
                ("2021-01-07 00:00", 3),
                ("2021-01-08 00:00", 1),
                ("2021-01-09 00:00", 1),
                ("2021-01-12 00:00", 1),
            ])
        );
        // A week has 7 nights from any day.
        for day in 4..11 {
            let from = utc(&format!("2021-01-{day:02} 12:00"));
            let week = [from, from + 7 * DAY_MS];
            assert_eq!(swap_nights(&week, Weekday::Wed).unwrap(), [0, 7], "{day}");
        }
    }

    #[test]
    fn the_nights_of_a_year() {
        // 2021 starts and ends on a Friday: 52 weeks of 7 nights, and Friday 31 December. With
        // the triple day on Friday, that one counts 3.
        for (triple, expected) in [(Weekday::Wed, 365), (Weekday::Fri, 367)] {
            let total: u32 = rolls(HOUR_MS, "2021-01-01 00:00", "2022-01-01 00:00", triple)
                .iter()
                .map(|&(_, n)| u32::from(n))
                .sum();
            assert_eq!(total, expected, "{triple}");
        }
    }

    #[test]
    fn a_gap_of_more_than_255_nights_is_an_error() {
        // From Wednesday noon: 36 weeks are 252 nights, with the Wednesday 255.
        let from = utc("2021-01-06 12:00");
        let after = |days: i64| [from, from + (36 * 7 + days) * DAY_MS];
        assert_eq!(swap_nights(&after(1), Weekday::Wed).unwrap(), [0, 255]);
        let m = swap_nights(&after(2), Weekday::Wed)
            .unwrap_err()
            .to_string();
        assert!(
            m.contains("256 swap nights") && m.contains("2021-09-17 12:00"),
            "{m}"
        );
    }

    #[test]
    fn prepare_puts_the_nights_on_the_candles() {
        // Daily candles at midnight UTC from Friday 1 January 2021.
        let raw = Raw::daily("2021-01-01", "2021-01-20");
        let mut settings = by_dates("2021-01-08", "2021-01-15", 12);
        let d = prepare(raw.candles(), &settings).unwrap();
        // The nights of Thursday 31 December to Wednesday 13 January, without the first.
        let nights = [0, 1, 0, 0, 1, 1, 3, 1, 1, 0, 0, 1, 1, 3];
        assert_eq!(d.validation.candles.nights(), Some(&nights[..]));
        assert_eq!(d.training.candles.nights(), Some(&nights[..7]));

        settings.costs.triple_swap_day = "friday".into();
        let other = prepare(raw.candles(), &settings).unwrap();
        assert_eq!(other.validation.candles.nights().unwrap()[..3], [0, 3, 0]);
        // The hash is of the prices.
        assert_eq!(other.hash, d.hash);

        settings.costs.triple_swap_day = "sunday".into();
        let m = message(&raw, &settings);
        assert!(m.contains("costs.triple_swap_day"), "{m}");
    }

    #[test]
    fn a_long_gap_in_the_final_test_is_not_an_error() {
        let mut time = Raw::daily("2020-01-01", "2020-06-30").0;
        time.extend((1..5).map(|d| day(&format!("2022-01-{d:02}"))));
        let settings = by_dates("2020-03-01", "2020-05-01", 12);
        prepare(Raw::new(time.clone()).candles(), &settings).unwrap();
        // The same gap before the final test is.
        let late = by_dates("2020-06-01", "2022-01-03", 12);
        let m = message(&Raw::new(time), &late);
        assert!(m.contains("swap nights"), "{m}");
    }

    /// The first rows of a real file: `timestamp,open,close,high,low,volume,...`, volume -1.
    #[test]
    fn the_real_gold_file_loads_as_it_is() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/XAUUSD_1h_head.csv");
        let d = load(&path, &Settings::default()).unwrap();
        assert!(!d.has_volume);
        let c = &d.training.candles;
        assert_eq!(c.time()[0], day("2016-05-15") + 22 * HOUR_MS);
        assert_eq!(
            [c.open()[0], c.high()[0], c.low()[0], c.close()[0]],
            [1271.8, 1274.58, 1271.17, 1272.83]
        );
        let s = &d.split;
        assert_eq!(
            s.training.candles + s.validation.candles + s.test.candles,
            299
        );
        assert_eq!(s.validation.from % DAY_MS, 0);
        assert_eq!(s.test.from % DAY_MS, 0);
    }
}
