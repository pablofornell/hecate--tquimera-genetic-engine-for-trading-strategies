//! The report of the result files, with the decision rules of `docs/EXPERIMENTS.md`.
use std::fmt::Write;
use std::ops::RangeInclusive;
use std::path::Path;

use chrono::DateTime;

use super::{
    common, prices, read_results, Experiment, RuleResult, Search, SeedResult, Setup, SEEDS,
};
use crate::data::Part;
use crate::run::at;
use crate::{Error, Metrics, Result, Settings};

/// Evolution must win this many of the 10 seeds.
const WINS: usize = 9;
/// Section D of the rules: the tests of each run, the shuffles before the first look, and all.
const LARGE: u64 = 1_000_000;
const FIRST_SHUFFLES: u64 = 19;
const ALL_SHUFFLES: u64 = 99;
/// The settings of the rules.
const PROOF: &str = include_str!("../../../../experiments/xauusd.toml");

/// The Markdown report of all the result files of a folder.
pub fn report(dir: &Path) -> Result<String> {
    let results = read_results(dir)?;
    let first = results
        .first()
        .ok_or_else(|| at(dir, "there are no results in this folder"))?;
    for r in &results {
        let error = |text| Err(at(&dir.join(r.experiment.file(r.seed)), text));
        if r.hash != first.hash {
            return error("this result has another code, other settings or other data");
        }
        // These series are the same for all the seeds.
        let same = matches!(r.experiment, Experiment::Versus | Experiment::Planted);
        if same && of(&results, r.experiment).any(|o| o.prices != r.prices) {
            return error("this result has other prices than another seed of its experiment");
        }
    }
    text(&results, &first.setup).map_err(|e| Error::new(format!("report: {e}")))
}

fn of(results: &[SeedResult], experiment: Experiment) -> impl Iterator<Item = &SeedResult> {
    results.iter().filter(move |r| r.experiment == experiment)
}

fn text(results: &[SeedResult], setup: &Setup) -> std::result::Result<String, std::fmt::Error> {
    let mut out = String::from("# Results of the proof experiments\n\n");
    head(&mut out, setup)?;
    out.push_str("\n## A. Evolution against random generation\n\n");
    out.push_str(
        "Each number is the median of the 20 best strategies of a run, or of all if there are \
         fewer: the total score in training, the period score in validation. Validation removes none of them.\n",
    );
    versus(&mut out, "Real data", results, Experiment::Versus)?;
    versus(&mut out, "Planted effect", results, Experiment::Planted)?;
    if let Some(rule) = of(results, Experiment::Planted).find_map(|r| r.planted_rule.as_ref()) {
        planted_rule(&mut out, rule)?;
    }
    out.push_str("\n## B. Prices with nothing to find\n\n");
    null(&mut out, results)?;
    Ok(out)
}

fn head(out: &mut String, setup: &Setup) -> std::fmt::Result {
    let s = &setup.settings;
    let rules = Settings::from_toml(PROOF).expect("a test reads this file");
    if *s != common(rules) {
        writeln!(
            out,
            "**These are not the proof runs of the rules: the settings are not the ones of \
             `experiments/xauusd.toml`.**\n"
        )?;
    }
    let dates = |p: &Part| {
        let day = |t| {
            DateTime::from_timestamp_millis(t)
                .map_or_else(|| t.to_string(), |d| d.format("%Y-%m-%d").to_string())
        };
        format!("{} to {}, {} candles", day(p.from), day(p.to), p.candles)
    };
    let split = &setup.split;
    let c = &s.costs;
    writeln!(
        out,
        "- Tested strategies in each run: {}",
        s.evolution.max_tested
    )?;
    writeln!(
        out,
        "- Training: {}, {} periods",
        dates(&split.training),
        split.periods.len()
    )?;
    writeln!(out, "- Validation: {}", dates(&split.validation))?;
    writeln!(out, "- Final test, not read: {}", dates(&split.test))?;
    writeln!(
        out,
        "- Costs: spread {}, commission {} per lot and {} bps, slippage {} bps, swap long {} and \
         short {} per lot, {} units in a lot, 3 swap nights on {}",
        c.spread,
        c.commission_per_lot,
        c.commission_bps,
        c.slippage_bps,
        c.swap_long_per_lot,
        c.swap_short_per_lot,
        c.lot_size,
        c.triple_swap_day
    )?;
    writeln!(
        out,
        "- Engine: {}. Data `{}`, code `{}`",
        setup.engine,
        &setup.data_hash[..16.min(setup.data_hash.len())],
        &setup.code[..16.min(setup.code.len())]
    )
}

/// The seeds of the rules that have no result yet.
fn missing<'a>(
    results: impl Iterator<Item = &'a SeedResult>,
    seeds: RangeInclusive<u64>,
) -> Vec<String> {
    let made: Vec<u64> = results.map(|r| r.seed).collect();
    seeds
        .filter(|s| !made.contains(s))
        .map(|s| s.to_string())
        .collect()
}

/// The mean of the two middle values for an even number. `None` for no values.
fn median(mut values: Vec<f64>) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(values[n / 2]),
        _ => Some((values[n / 2 - 1] + values[n / 2]) / 2.0),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Win,
    Loss,
    Tie,
}

/// For evolution. A run without strategies loses; two without are a tie.
fn compare(evolution: Option<f64>, random: Option<f64>) -> Outcome {
    // `None` is less than any `Some`.
    match evolution.partial_cmp(&random) {
        Some(std::cmp::Ordering::Greater) => Outcome::Win,
        Some(std::cmp::Ordering::Less) => Outcome::Loss,
        _ => Outcome::Tie,
    }
}

fn score(value: Option<f64>) -> String {
    value.map_or("none".into(), |v| format!("{v:.3}"))
}

fn versus(
    out: &mut String,
    title: &str,
    results: &[SeedResult],
    experiment: Experiment,
) -> std::fmt::Result {
    writeln!(out, "\n### {title}\n")?;
    let runs: Vec<(u64, &Search, &Search)> = of(results, experiment)
        .filter_map(|r| Some((r.seed, &r.evolution, r.random.as_ref()?)))
        .collect();
    if runs.is_empty() {
        return writeln!(out, "No results.");
    }
    writeln!(
        out,
        "| Seed | Training: evolution | Training: random | Evolution | Validation: evolution | \
         Validation: random | Evolution | Strategies |\n|---|---|---|---|---|---|---|---|"
    )?;
    let mut outcomes = [Vec::new(), Vec::new()];
    for (seed, evolution, random) in runs {
        write!(out, "| {seed} |")?;
        let training = |s: &Search| median(s.top.iter().map(|t| t.training).collect());
        let validation = |s: &Search| median(s.top.iter().map(|t| t.validation).collect());
        let parts = [
            (training(evolution), training(random)),
            (validation(evolution), validation(random)),
        ];
        for ((evolution, random), outcomes) in parts.into_iter().zip(&mut outcomes) {
            let outcome = compare(evolution, random);
            let word = match outcome {
                Outcome::Win => "wins",
                Outcome::Loss => "loses",
                Outcome::Tie => "tie",
            };
            write!(out, " {} | {} | {word} |", score(evolution), score(random))?;
            outcomes.push(outcome);
        }
        writeln!(out, " {} and {} |", evolution.top.len(), random.top.len())?;
    }
    out.push('\n');
    let missing = missing(of(results, experiment), SEEDS);
    if !missing.is_empty() {
        return writeln!(
            out,
            "**No decision yet.** Seeds without a result: {}.",
            missing.join(", ")
        );
    }
    let count = |list: &[Outcome], o| list.iter().filter(|x| **x == o).count();
    let mut better = [false; 2];
    for ((name, list), better) in ["Training", "Validation"]
        .iter()
        .zip(&outcomes)
        .zip(&mut better)
    {
        let wins = count(list, Outcome::Win);
        *better = wins >= WINS;
        writeln!(
            out,
            "- **{name}: evolution is {}.** Wins: {wins}, losses: {}, ties: {}. {WINS} wins are \
             necessary.",
            if *better { "better" } else { "not better" },
            count(list, Outcome::Loss),
            count(list, Outcome::Tie)
        )?;
    }
    if better == [true, false] {
        writeln!(
            out,
            "- Evolution fits the past better, and no more: the win is only in training."
        )?;
    }
    writeln!(
        out,
        "- All the seeds use the same prices. This is about the method on these prices, not on \
         all markets."
    )
}

fn planted_rule(out: &mut String, rule: &RuleResult) -> std::fmt::Result {
    writeln!(
        out,
        "\nThe effect: when RSI(14) is below 30 at a close, the mean of the next candle is {} of \
         its volatility above 0; when it is above 70, as much below 0. The exact rule alone, \
         after costs:\n\n`{}`\n",
        prices::EFFECT,
        rule.formula
    )?;
    writeln!(
        out,
        "| Part | Score | Net profit | Trades | Sharpe |\n|---|---|---|---|---|"
    )?;
    let row = |out: &mut String, name: &str, value: Option<f64>, m: &Metrics| {
        writeln!(
            out,
            "| {name} | {} | {:.0} | {} | {} |",
            value.map_or(String::new(), |v| format!("{v:.3}")),
            m.net_profit,
            m.trades,
            m.sharpe.map_or("none".into(), |s| format!("{s:.2}"))
        )
    };
    for (i, m) in rule.training.iter().enumerate() {
        row(out, &format!("Training period {}", i + 1), None, m)?;
    }
    writeln!(out, "| Training | {:.3} | | | |", rule.training_score)?;
    row(
        out,
        "Validation",
        Some(rule.validation_score),
        &rule.validation,
    )?;
    if rule.failures.is_empty() {
        writeln!(out, "\nIt passes the training and validation filters.")
    } else {
        writeln!(
            out,
            "\nIt does not pass the filters: {}",
            rule.failures.join(" ")
        )
    }
}

/// A number of a run. No value is below all the values.
type Number = fn(&Search) -> f64;

/// The two numbers of the decision.
const PASS: Number = |s| s.passed_validation as f64;
/// Of the archive, which is validated completely. 0 if it is empty.
const SHARE: Number = |s| s.passed_validation as f64 / s.archive.max(1) as f64;
const NUMBERS: [(&str, Number, Format); 5] = [
    (
        "Pass the training filter",
        |s| s.counters.passed as f64,
        count,
    ),
    ("In the archive", |s| s.archive as f64, count),
    ("Pass validation", PASS, count),
    ("Share of the archive that passes", SHARE, decimal),
    (
        "Best training score",
        |s| s.best.unwrap_or(f64::NEG_INFINITY),
        decimal,
    ),
];

type Format = fn(f64) -> String;

/// No digits after the point, except a median of two.
fn count(value: f64) -> String {
    value.to_string()
}

fn decimal(value: f64) -> String {
    if value == f64::NEG_INFINITY {
        "none".into()
    } else {
        format!("{value:.3}")
    }
}

/// Median, lowest and highest.
fn range(runs: &[&Search], value: Number) -> Option<[f64; 3]> {
    let values: Vec<f64> = runs.iter().map(|s| value(s)).collect();
    let low = values.iter().copied().min_by(f64::total_cmp)?;
    let high = values.iter().copied().max_by(f64::total_cmp)?;
    Some([median(values)?, low, high])
}

/// The exact rule of section B: the medians of both numbers must be above all the shuffles.
///
/// In the larger search, being above the first 19 is only a reason to make the other 80.
fn luck(out: &mut String, real: &[&Search], shuffles: &[&Search], large: bool) -> std::fmt::Result {
    let mut better = true;
    let mut lines = String::new();
    let numbers: [(&str, Number, Format); 2] = [
        ("Strategies that pass validation", PASS, count),
        ("Share of the archive that passes", SHARE, decimal),
    ];
    for (name, value, format) in numbers {
        let (Some([median, ..]), Some([_, low, high])) =
            (range(real, value), range(shuffles, value))
        else {
            return Ok(());
        };
        let place = if median > high {
            "above"
        } else if median < low {
            "below"
        } else {
            "inside"
        };
        better &= median > high;
        writeln!(
            lines,
            "- {name}: the median of the real data, {}, is {place} the range of the shuffles, {} \
             to {}.",
            format(median),
            format(low),
            format(high)
        )?;
    }
    if better && large && shuffles.len() < ALL_SHUFFLES as usize {
        return writeln!(
            out,
            "- **The results on the real data are only a candidate.** Both numbers are above the {} \
             shuffles. Section D of the rules needs all {ALL_SHUFFLES} for a decision:\n{lines}",
            shuffles.len()
        );
    }
    writeln!(
        out,
        "- **The results on the real data are {} than luck.** Both numbers must be above the \
         range of the shuffles:\n{lines}",
        if better { "better" } else { "not better" }
    )
}

/// The shuffles that a decision needs: all up to the last one, and at least those of the rules.
fn shuffle_seeds(runs: &[&SeedResult], large: bool) -> RangeInclusive<u64> {
    let last = runs.iter().map(|r| r.seed).max().unwrap_or(0);
    let end = match (large, last) {
        (true, ..=FIRST_SHUFFLES) => FIRST_SHUFFLES,
        (true, _) => ALL_SHUFFLES,
        (false, _) => last.max(*SEEDS.end()),
    };
    1..=end
}

fn null(out: &mut String, results: &[SeedResult]) -> std::fmt::Result {
    let large = results
        .iter()
        .any(|r| r.setup.settings.evolution.max_tested >= LARGE);
    let groups = [
        ("Random walks", Experiment::Walk),
        ("Shuffles", Experiment::Shuffle),
        ("Real data", Experiment::Versus),
    ]
    .map(|(name, experiment)| {
        let runs: Vec<&SeedResult> = of(results, experiment).collect();
        (name, runs)
    });
    writeln!(
        out,
        "Evolution only. The complete archive is validated: the size of the databank is no limit \
         here. Median of the runs, and the lowest and the highest run.\n"
    )?;
    write!(out, "| Strategies |")?;
    for (name, runs) in &groups {
        write!(out, " {name} ({} runs) |", runs.len())?;
    }
    writeln!(out, "\n|---|---|---|---|")?;
    let searches = groups
        .each_ref()
        .map(|(_, runs)| runs.iter().map(|r| &r.evolution).collect::<Vec<_>>());
    for (name, value, format) in NUMBERS {
        write!(out, "| {name} |")?;
        for runs in &searches {
            match range(runs, value) {
                None => write!(out, " |")?,
                Some(r) => {
                    let [median, low, high] = r.map(format);
                    write!(out, " {median} ({low} to {high}) |")?;
                }
            }
        }
        out.push('\n');
    }
    out.push('\n');

    let mut complete = true;
    for (name, runs) in &groups {
        // The walks do not count for the decision: section D has none.
        if runs.is_empty() && *name == "Random walks" {
            continue;
        }
        let seeds = match *name {
            "Shuffles" => shuffle_seeds(runs, large),
            _ => SEEDS,
        };
        let missing = missing(runs.iter().copied(), seeds);
        if !missing.is_empty() {
            complete = false;
            let seeds = missing.join(", ");
            writeln!(out, "- {name}: seeds without a result: {seeds}.")?;
        }
    }
    if complete {
        for (name, runs) in [("random walks", &searches[0]), ("shuffles", &searches[1])] {
            if let Some([median, low, high]) = range(runs, PASS) {
                writeln!(
                    out,
                    "- On {name}, {median} strategies still pass validation (median; {low} to \
                     {high})."
                )?;
            }
        }
        luck(out, &searches[2], &searches[1], large)?;
    } else {
        writeln!(out, "\n**No decision yet.**")?;
    }

    writeln!(out, "\n### Each run\n")?;
    write!(out, "| Prices | Seed |")?;
    for (name, ..) in NUMBERS {
        write!(out, " {name} |")?;
    }
    writeln!(out, "\n|---|---|{}", "---|".repeat(NUMBERS.len()))?;
    for (name, runs) in &groups {
        for r in runs {
            write!(out, "| {name} | {} |", r.seed)?;
            for (_, value, format) in NUMBERS {
                write!(out, " {} |", format(value(&r.evolution)))?;
            }
            out.push('\n');
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::databank::Counters;
    use crate::experiment::TopStrategy;

    fn metrics() -> Metrics {
        Metrics {
            net_profit: 1.0,
            max_drawdown: 1.0,
            max_drawdown_pct: 0.1,
            sharpe: None,
            profit_factor: None,
            win_rate: None,
            trades: 1,
        }
    }

    /// The training and validation scores of the top strategies of a run.
    type Scores<'a> = &'a [(f64, f64)];

    /// How many of the archive pass validation, and the size of the archive.
    fn search(top: Scores, [passed, archive]: [usize; 2]) -> Search {
        let strategy = |&(training, validation): &(f64, f64)| TopStrategy {
            id: String::new(),
            formula: String::new(),
            training,
            validation,
            passes_validation: true,
            validation_metrics: metrics(),
        };
        Search {
            counters: Counters::default(),
            archive,
            best: None,
            passed_validation: passed,
            top: top.iter().map(strategy).collect(),
        }
    }

    fn result(experiment: Experiment, seed: u64, evolution: Search, random: Search) -> SeedResult {
        let part = Part {
            from: 0,
            to: 1,
            candles: 2,
        };
        SeedResult {
            hash: String::new(),
            setup: Setup {
                code: String::new(),
                engine: String::new(),
                engine_check: String::new(),
                settings: Settings::default(),
                data_hash: String::new(),
                split: crate::data::Split {
                    training: part,
                    periods: vec![part],
                    validation: part,
                    test: part,
                },
            },
            experiment,
            seed,
            prices: String::new(),
            evolution,
            random: Some(random),
            planted_rule: None,
        }
    }

    /// The report of 10 seeds with these scores: evolution, then random.
    fn decide(runs: &[(Scores, Scores)]) -> String {
        let results: Vec<_> = (1..)
            .zip(runs)
            .map(|(seed, (e, r))| {
                result(
                    Experiment::Versus,
                    seed,
                    search(e, [0, 0]),
                    search(r, [0, 0]),
                )
            })
            .collect();
        text(&results, &results[0].setup).unwrap()
    }

    #[test]
    fn evolution_must_win_nine_seeds() {
        let (good, bad): (&[_], &[_]) = (&[(0.5, 0.5)], &[(0.4, 0.4)]);
        // Better in training only.
        let past: &[_] = &[(0.5, 0.3)];
        let mut runs = vec![(good, bad); 9];
        runs.push((bad, good));
        let nine = decide(&runs);
        assert!(nine.contains("Training: evolution is better.** Wins: 9, losses: 1, ties: 0"));
        assert!(nine.contains("Validation: evolution is better.** Wins: 9"));
        assert!(!nine.contains("fits the past"));

        // A tie is not a win.
        runs[0] = (good, good);
        let eight = decide(&runs);
        assert!(eight.contains("Training: evolution is not better.** Wins: 8, losses: 1, ties: 1"));
        assert!(!eight.contains("evolution is better"));

        let past = decide(&[(past, bad); 10]);
        assert!(past.contains("Training: evolution is better.** Wins: 10"));
        assert!(past.contains("Validation: evolution is not better.** Wins: 0, losses: 10"));
        assert!(past.contains("fits the past better, and no more"));

        let short = decide(&[(good, bad); 9]);
        assert!(short.contains("No decision yet.** Seeds without a result: 10."));
        assert!(!short.contains("evolution is"));
    }

    #[test]
    fn a_run_without_strategies_loses() {
        // Also against the worst score.
        let some: &[_] = &[(-9.0, -9.0)];
        let mut runs = vec![(some, &[] as &[_]); 7];
        runs.extend([(&[] as &[_], some), (&[], some), (&[], &[])]);
        let text = decide(&runs);
        assert!(text.contains("Training: evolution is not better.** Wins: 7, losses: 2, ties: 1"));
        assert!(text.contains("| 10 | none | none | tie | none | none | tie | 0 and 0 |"));
    }

    #[test]
    fn the_result_of_a_run_is_the_median() {
        // Even: 0.35 against 0.3. The means are the other way.
        let evolution: &[_] = &[(0.9, 0.1), (0.4, 0.4), (0.3, 0.3), (-9.0, 0.9)];
        let text = decide(&[(evolution, &[(0.9, 0.2), (0.3, 0.9), (0.2, 0.36)])]);
        assert!(
            text.contains("| 1 | 0.350 | 0.300 | wins | 0.350 | 0.360 | loses | 4 and 3 |"),
            "{text}"
        );
    }

    #[test]
    fn both_numbers_must_be_above_all_the_shuffles() {
        let run = |experiment, seed, numbers| {
            result(experiment, seed, search(&[], numbers), search(&[], [0, 0]))
        };
        let decide = |real: [[usize; 2]; 2]| {
            let mut results = Vec::new();
            for seed in SEEDS {
                // The shuffles pass 2 to 11 of 20, so the share is 0.1 to 0.55.
                results.push(run(Experiment::Shuffle, seed, [seed as usize + 1, 20]));
                // The walks do not count for the decision.
                results.push(run(Experiment::Walk, seed, [50, 50]));
                results.push(run(Experiment::Versus, seed, real[seed as usize % 2]));
            }
            text(&results, &results[0].setup).unwrap()
        };
        let cases = [
            // The medians are 11.5 and 0.575.
            ([[11, 20], [12, 20]], "above", "above", "better"),
            ([[12, 24], [12, 24]], "above", "inside", "not better"),
            ([[12, 200], [12, 200]], "above", "below", "not better"),
            ([[10, 10], [10, 10]], "inside", "above", "not better"),
            ([[1, 1], [1, 1]], "below", "above", "not better"),
            ([[5, 20], [5, 20]], "inside", "inside", "not better"),
            // On the border is not above.
            ([[11, 20], [11, 20]], "inside", "inside", "not better"),
            ([[0, 0], [0, 0]], "below", "below", "not better"),
        ];
        for (real, number, share, decision) in cases {
            let text = decide(real);
            for (name, place) in [
                ("Strategies that pass validation", number),
                ("Share of the archive that passes", share),
            ] {
                let line = text.lines().find(|l| l.starts_with(&format!("- {name}:")));
                let line = line.unwrap();
                assert!(
                    line.contains(&format!("is {place} the range")),
                    "{real:?}: {line}"
                );
            }
            let decision = format!("on the real data are {decision} than luck");
            assert!(text.contains(&decision), "{real:?}: {text}");
        }
        let above = decide(cases[0].0);
        assert!(above.contains("the real data, 11.5, is above the range of the shuffles, 2 to 11."));
        assert!(above.contains("0.575, is above the range of the shuffles, 0.100 to 0.550."));
        assert!(above.contains("| Share of the archive that passes | 1.000 (1.000 to 1.000) | 0.325 (0.100 to 0.550) | 0.575 (0.550 to 0.600) |"));
        assert!(
            above.contains("On shuffles, 6.5 strategies still pass validation (median; 2 to 11)")
        );
        // More shuffles count, and the walks are not necessary.
        let more = |seeds: &[u64], highest: usize, tests| {
            let shuffle = |&seed: &u64| {
                let passed = if seed == seeds[0] { highest } else { 1 };
                run(Experiment::Shuffle, seed, [passed, 20])
            };
            let mut results: Vec<SeedResult> = seeds.iter().map(shuffle).collect();
            results.extend(SEEDS.map(|seed| run(Experiment::Versus, seed, [10, 20])));
            for r in &mut results {
                r.setup.settings.evolution.max_tested = tests;
            }
            text(&results, &results[0].setup).unwrap()
        };
        let to = |last| (1..=last).collect::<Vec<u64>>();
        assert!(more(&to(19), 9, 100_000).contains("are better than luck"));
        assert!(more(&to(19), 10, 100_000).contains("are not better than luck"));
        // The larger search needs 19 for a first look and 99 for a decision.
        let short = more(&to(10), 9, LARGE);
        assert!(short.contains("No decision yet") && short.contains("result: 11, 12"));
        let first = more(&to(19), 9, LARGE);
        assert!(first.contains("only a candidate") && !first.contains("better than luck"));
        assert!(more(&to(19), 10, LARGE).contains("are not better than luck"));
        assert!(more(&to(20), 9, LARGE).contains("No decision yet"));
        assert!(more(&to(99), 9, LARGE).contains("are better than luck"));
        // A gap.
        let gap: Vec<u64> = to(19).into_iter().filter(|s| *s != 15).collect();
        assert!(more(&gap, 9, 100_000).contains("seeds without a result: 15."));
        // An empty archive is a share of 0.
        assert!(decide(cases[7].0).contains("| Real data | 1 | 0 | 0 | 0 | 0.000 | none |"));
        // Without one of the runs there is no decision.
        let one = result(
            Experiment::Walk,
            1,
            search(&[], [3, 5]),
            search(&[], [0, 0]),
        );
        let text = text(std::slice::from_ref(&one), &one.setup).unwrap();
        assert!(text.contains("Random walks: seeds without a result: 2, 3, 4"));
        assert!(text.contains("**No decision yet.**") && !text.contains("luck"));
    }

    #[test]
    fn only_the_settings_of_the_rules_are_the_proof_runs() {
        let warns = |change: fn(&mut Settings)| {
            let mut settings = Settings::from_toml(PROOF).unwrap();
            settings.validate().unwrap();
            change(&mut settings);
            let mut one = result(
                Experiment::Walk,
                1,
                search(&[], [0, 0]),
                search(&[], [0, 0]),
            );
            one.setup.settings = common(settings);
            let text = text(std::slice::from_ref(&one), &one.setup).unwrap();
            text.contains("These are not the proof runs")
        };
        assert!(!warns(|_| ()));
        // The experiment sets these.
        assert!(!warns(|s| s.seed = 5));
        assert!(!warns(|s| s.evolution.generations = 5));
        assert!(warns(|s| s.costs.spread = 0.0));
        assert!(warns(|s| s.costs.swap_short_per_lot = 0.0));
        assert!(warns(|s| s.evolution.max_tested = 99_999));
        assert!(warns(|s| s.validation_filter.min_trades = 9));
        assert!(warns(|s| s.databank.size = 51));
    }
}
