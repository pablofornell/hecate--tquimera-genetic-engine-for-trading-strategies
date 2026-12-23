//! The text that the commands print: aligned columns, at most 120 characters wide.
use std::fmt::Write;
use std::path::Path;

use chrono::DateTime;
use tquimera::data::{Dataset, Part};
use tquimera::databank::{Counters, Databank, PeriodResult, Record};
use tquimera::evolution::ProvidedResult;
use tquimera::settings::{Costs, Direction};
use tquimera::types::Method;
use tquimera::{Result, Settings};

const WIDTH: usize = 120;

/// The comment above each section of the settings file.
const SECTIONS: [(&str, &str); 9] = [
    (
        "split",
        "# Training, validation and final test, in time order. The percentages add up to 100.\n\
         # Exact dates win over the percentages (both or none), for example:\n\
         # validation_from = \"2023-01-01\"\n\
         # test_from = \"2024-07-01\"\n\
         # period_months: training is scored in periods of this length.",
    ),
    (
        "costs",
        "# The costs of your broker. All are 0: set them before you trust a result.\n\
         # spread: in price units. commission_per_lot: each side. lot_size: units in one lot.\n\
         # swap_*_per_lot: for one lot and one night, negative is a cost. The night ends at 17:00 in\n\
         # New York. triple_swap_day counts 3 nights, for the weekend. Holidays are not modeled.",
    ),
    (
        "account",
        "# Starting cash, and the cash value of each trade (no compounding).",
    ),
    (
        "blocks",
        "# What a strategy can be made of. direction: \"long\", \"short\" or \"both\".\n\
         # The lists are the permitted values; an empty list switches the block off.",
    ),
    (
        "score",
        "# The training score: weights of return/drawdown, Sharpe and profit factor in each period,\n\
         # and the penalties for weak periods, few trades and complex rules.",
    ),
    (
        "training_filter",
        "# What a strategy must reach in training to be kept.",
    ),
    (
        "validation_filter",
        "# What a kept strategy must reach in validation to enter the databank.",
    ),
    (
        "evolution",
        "# The search: islands x population strategies in each generation.\n\
         # max_tested: end after exactly this number of tested strategies; 0 is no limit.",
    ),
    (
        "databank",
        "# The final list: its size, and how alike two of its strategies can be.",
    ),
];

/// All the defaults as TOML, with a comment above each section.
pub fn settings_file() -> Result<String> {
    let mut out = String::from(
        "# Settings of TQuimera, with all the defaults. A value that you remove has its default.\n\
         # seed: the same seed, data and settings give the same results.\n",
    );
    for line in Settings::default().to_toml()?.lines() {
        let name = line.strip_prefix('[').and_then(|l| l.strip_suffix(']'));
        if let Some((_, comment)) = SECTIONS.iter().find(|s| Some(s.0) == name) {
            let _ = writeln!(out, "{comment}");
        }
        let _ = writeln!(out, "{line}");
    }
    Ok(out)
}

fn date(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms)
        .map_or_else(|| ms.to_string(), |t| t.format("%Y-%m-%d").to_string())
}

/// A number that can be absent.
pub fn number(value: Option<f64>, decimals: usize) -> String {
    value.map_or_else(|| "-".into(), |v| format!("{v:.decimals$}"))
}

pub fn split(data: &Path, dataset: &Dataset) -> String {
    let s = &dataset.split;
    let mut out = format!(
        "Data: {}\n{:<14}  {:<10}  {:<10}  {:>9}\n",
        data.display(),
        "part",
        "from (UTC)",
        "to (UTC)",
        "candles"
    );
    let mut row = |name: &str, p: &Part| {
        let _ = writeln!(
            out,
            "{name:<14}  {}  {}  {:>9}",
            date(p.from),
            date(p.to),
            p.candles
        );
    };
    row("training", &s.training);
    for (i, period) in s.periods.iter().enumerate() {
        row(&format!("  period {}", i + 1), period);
    }
    row("validation", &s.validation);
    row("final test", &s.test);
    out.push_str("The final test is not used: the search and the validation never see it.\n");
    if !dataset.has_volume {
        out.push_str("The data has no volume: the volume blocks are off.\n");
    }
    out
}

const NO_COSTS: &str =
    "ALL COSTS ARE 0: no spread, commission, slippage or swap. Real results will be worse.";

/// Only the costs that are not 0, or a clear text that all are 0.
fn costs(c: &Costs) -> String {
    let set: Vec<String> = [
        ("spread", c.spread),
        ("commission_bps", c.commission_bps),
        ("commission_per_lot", c.commission_per_lot),
        ("slippage_bps", c.slippage_bps),
        ("swap_long_per_lot", c.swap_long_per_lot),
        ("swap_short_per_lot", c.swap_short_per_lot),
    ]
    .iter()
    .filter(|(_, value)| *value != 0.0)
    .map(|(name, value)| format!("{name} {value}"))
    .collect();
    if set.is_empty() {
        return NO_COSTS.into();
    }
    let mut out = set.join(", ");
    // What the costs per lot mean.
    let swaps = c.swap_long_per_lot != 0.0 || c.swap_short_per_lot != 0.0;
    if swaps || c.commission_per_lot != 0.0 {
        let _ = write!(out, "; 1 lot is {} units", c.lot_size);
    }
    if swaps {
        let _ = write!(out, "; 3 swap nights on {}", c.triple_swap_day);
    }
    out
}

/// What the user should check before a run starts.
pub fn main_settings(s: &Settings, provided: usize) -> String {
    let e = &s.evolution;
    let direction = match s.blocks.direction {
        Direction::Long => "long only",
        Direction::Short => "short only",
        Direction::Both => "long and short",
    };
    let method = if e.random_only {
        "random strategies only"
    } else {
        "evolution"
    };
    let limit = match e.max_tested {
        0 => String::new(),
        max => format!(", at most {max} tested"),
    };
    let t = &s.training_filter;
    let v = &s.validation_filter;
    format!(
        "\nSettings:\n  \
         seed               {}\n  \
         search             {method}: {} islands x {} strategies, {} generations{limit}\n  \
         rules              {direction}, at most {} entry and {} exit conditions\n  \
         provided           {provided} strategies\n  \
         training filter    trades >= {}, drawdown <= {} %, profitable periods >= {} %, net profit > {}\n  \
         validation filter  trades >= {}, drawdown <= {} %, profit factor >= {}, net profit > {}\n  \
         account            capital {}, each trade {}\n\
         {}",
        s.seed,
        e.islands,
        e.population,
        e.generations,
        s.blocks.max_entry_conditions,
        s.blocks.max_exit_conditions,
        t.min_trades,
        t.max_drawdown_percent,
        t.min_profitable_periods_percent,
        t.min_net_profit,
        v.min_trades,
        v.max_drawdown_percent,
        v.min_profit_factor,
        v.min_net_profit,
        s.account.initial_capital,
        s.account.trade_value,
        wrap("  costs              ", &costs(&s.costs)),
    )
}

/// Lines of at most [`WIDTH`] characters. `first` starts the first line, with a space after it
/// if it has none; the next lines are indented 2 more than the text of the first one.
fn wrap(first: &str, text: &str) -> String {
    let mut line = first.to_string();
    if !line.ends_with(' ') {
        line.push(' ');
    }
    let indent = " ".repeat(first.len() + 2);
    let mut out = String::new();
    let mut empty = true;
    for word in text.split(' ') {
        if !empty && line.len() + 1 + word.len() > WIDTH {
            let _ = writeln!(out, "{line}");
            line = indent.clone();
            empty = true;
        }
        if !empty {
            line.push(' ');
        }
        line.push_str(word);
        empty = false;
    }
    out + &line + "\n"
}

/// The counts of the different strategies. After millions of them they are estimates.
pub fn distinct(c: &Counters) -> String {
    let about = if c.estimated { "about " } else { "" };
    format!(
        "{about}{} different, {about}{} passed the training filter",
        c.distinct, c.passed
    )
}

/// The best strategies, best first.
pub fn ranking(databank: &Databank, top: Option<usize>) -> String {
    let c = &databank.counters;
    let all = &databank.strategies;
    let mut out = format!(
        "\nTested {} strategies ({}), {} backtests.\n\
         The more tests, the more a good result can be luck.\nDatabank: {} strategies. Left out: {} like a better one, {} failed \
         validation, {} not examined (databank full).\n",
        c.tested,
        distinct(c),
        c.backtests,
        all.len(),
        databank.skipped_similar,
        databank.failed_validation.len(),
        databank.not_examined,
    );
    if !databank.failures_by_reason.is_empty() {
        let reasons: Vec<String> = databank
            .failures_by_reason
            .iter()
            .map(|(reason, count)| format!("{reason}: {count}"))
            .collect();
        out += &wrap("Failed limits:", &reasons.join(", "));
    }
    let costs = costs(&databank.settings.costs);
    if costs == NO_COSTS {
        let _ = writeln!(out, "Warning: {costs}");
    }
    if all.is_empty() {
        out.push_str("No strategy is in the databank.\n");
        return out;
    }
    let shown = top.unwrap_or(all.len()).min(all.len());
    if shown < all.len() {
        let _ = writeln!(out, "The best {shown} of {}:", all.len());
    }
    out.push_str(
        "\n                                    training (all periods)     validation\n\
         rank  id                 score    trades         net  DD %    trades         net  DD %\n",
    );
    for r in &all[..shown] {
        let training = r.training.iter().map(|p| &p.metrics);
        let trades: u64 = training.clone().map(|m| u64::from(m.trades)).sum();
        let net: f64 = training.clone().map(|m| m.net_profit).sum();
        let drawdown = training.map(|m| m.max_drawdown_pct).fold(0.0, f64::max);
        let v = &r.validation.metrics;
        let _ = writeln!(
            out,
            "{:>4}  {:<16}  {:>6.3}    {trades:>6} {net:>11.2} {:>5.1}    {:>6} {:>11.2} {:>5.1}",
            r.rank,
            r.id,
            r.score,
            100.0 * drawdown,
            v.trades,
            v.net_profit,
            100.0 * v.max_drawdown_pct,
        );
        for side in r.formula.split(" || ") {
            out += &wrap("      ", side);
        }
        for warning in &r.warnings {
            out += &wrap("      warning:", warning);
        }
    }
    out.push_str("DD %: the largest drawdown in percent; in training, of the worst period.\n");
    out
}

/// One entry for each strategy that the user gave: its result in training.
pub fn provided(results: &[ProvidedResult]) -> String {
    if results.is_empty() {
        return String::new();
    }
    let mut out = String::from("\nProvided strategies:\n");
    for p in results {
        let verdict = if p.failures.is_empty() {
            "passed the training filter".into()
        } else {
            format!("did not pass the training filter. {}", p.failures.join(" "))
        };
        out += &wrap(
            &format!("  {}  score {:.3}", p.id, p.score),
            &format!("{} | {verdict}", p.formula),
        );
    }
    out
}

fn return_drawdown(m: &tquimera::Metrics) -> String {
    let ratio = (m.max_drawdown > 0.0).then(|| m.net_profit / m.max_drawdown);
    number(ratio, 2)
}

fn period_row(out: &mut String, name: &str, p: &PeriodResult) {
    let m = &p.metrics;
    let hold = &p.buy_and_hold;
    let _ = writeln!(
        out,
        "{name:<10} {} {} {:>10.2} {:>6} {:>6} {:>5} {:>6} {:>5} {:>9.2} {:>5} {:>9.2} {:>9.2} {:>6}",
        date(p.dates.from),
        date(p.dates.to),
        m.net_profit,
        return_drawdown(m),
        number(m.sharpe, 2),
        number(m.profit_factor, 2),
        m.trades,
        p.long.trades,
        p.long.net_profit,
        p.short.trades,
        p.short.net_profit,
        hold.net_profit,
        return_drawdown(hold),
    );
}

/// All about one strategy of the databank.
pub fn record(r: &Record) -> String {
    let mut out = format!(
        "Strategy {}: rank {}, score {:.3}, {} conditions\n\nRules:\n",
        r.id, r.rank, r.score, r.conditions
    );
    // The formula has the parts of each side between `|`.
    for side in r.formula.split(" || ") {
        let mut parts = side.split(" | ");
        let entry = parts.next().unwrap_or_default();
        let (name, entry) = entry.split_once(' ').unwrap_or(("", entry));
        out += &wrap(&format!("  {name:<6}ENTRY"), entry);
        for part in parts {
            out += &wrap("        ", part);
        }
    }
    out.push_str("\nFormula:\n");
    out += &wrap("  ", &r.formula);

    let o = &r.origin;
    let method = match o.method {
        Method::Provided => "given by you",
        Method::Random => "random",
        Method::Crossover => "crossover",
        Method::Mutation => "mutation",
        Method::CrossoverMutation => "crossover, then mutation",
    };
    let _ = writeln!(
        out,
        "\nOrigin: {method}, in generation {}, island {}, after {} restarts",
        o.generation + 1,
        o.island + 1,
        o.restart
    );
    for parent in &o.parents {
        out += &wrap(&format!("  parent {}:", parent.id), &parent.formula);
    }
    if !r.warnings.is_empty() {
        out.push('\n');
    }
    for warning in &r.warnings {
        out += &wrap("Warning:", warning);
    }

    // The groups and the titles of the columns of `period_row`.
    out += &format!(
        "\n{:33}{:-^37} {:-^15} {:-^15} {:-^16}\n",
        "", " strategy ", " long ", " short ", " buy and hold "
    );
    out.push_str(
        "part       from       to                net ret/DD Sharpe    PF trades     n       net     n       net       net ret/DD\n",
    );
    for (i, p) in r.training.iter().enumerate() {
        period_row(&mut out, &format!("period {}", i + 1), p);
    }
    period_row(&mut out, "validation", &r.validation);
    out.push_str("ret/DD: net profit / largest drawdown. PF: profit factor. -: no value.\n");
    out
}
