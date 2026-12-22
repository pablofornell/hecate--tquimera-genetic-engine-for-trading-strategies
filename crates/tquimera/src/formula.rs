//! The canonical form, the id and the readable text of a strategy (SPEC section 4).
use fvbe_engine::{Indicator, Level, Op, Operand, PriceField, Rule, SideRules, Strategy};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;

/// The same rules always in the same form: groups sorted, `all` in `all` and `any` in `any`
/// joined, a fixed side for each operand, no name.
pub fn canonical(strategy: &Strategy) -> Strategy {
    let side = |side: &Option<SideRules>| {
        side.as_ref().map(|s| SideRules {
            entry: canonical_rule(&s.entry),
            exit: s.exit.as_ref().map(canonical_rule),
            stop: s.stop,
            target: s.target,
        })
    };
    Strategy {
        name: String::new(),
        long: side(&strategy.long),
        short: side(&strategy.short),
    }
}

/// First 16 hex digits of the SHA-256 of the canonical JSON.
pub fn id(strategy: &Strategy) -> String {
    hash(&canonical(strategy))
}

/// Gives a strategy that is already canonical its id as its name.
pub(crate) fn named(mut canonical: Strategy) -> Strategy {
    canonical.name = hash(&canonical);
    canonical
}

fn hash(canonical: &Strategy) -> String {
    // serde_json writes the shortest text that reads back as the same float, so it is exact.
    let json = serde_json::to_vec(canonical).expect("a strategy is always valid JSON");
    let digest = Sha256::digest(&json);
    let first = u64::from_be_bytes(std::array::from_fn(|i| digest[i]));
    format!("{first:016x}")
}

pub(crate) fn canonical_rule(rule: &Rule) -> Rule {
    let group = |rules: &[Rule], all: bool| {
        let mut out = Vec::with_capacity(rules.len());
        for rule in rules {
            match canonical_rule(rule) {
                Rule::All(inner) if all => out.extend(inner),
                Rule::Any(inner) if !all => out.extend(inner),
                other => out.push(other),
            }
        }
        out.sort_by(compare);
        out
    };
    let rules = match rule {
        Rule::Is(a, op, b) => {
            // -0 and 0 are the same number, but not the same text.
            let plain = |o: &Operand| match o {
                Operand::Value(v) => Operand::Value(v + 0.0),
                other => *other,
            };
            let (a, b) = (plain(a), plain(b));
            return if compare_operands(&a, &b) == Ordering::Greater {
                Rule::Is(b, mirror(*op), a)
            } else {
                Rule::Is(a, *op, b)
            };
        }
        Rule::All(rules) => group(rules, true),
        Rule::Any(rules) => group(rules, false),
    };
    match (rules.len(), rule) {
        (1, _) => rules.into_iter().next().expect("it has one rule"),
        (_, Rule::All(_)) => Rule::All(rules),
        _ => Rule::Any(rules),
    }
}

/// `a op b` is the same as `b mirror(op) a`.
pub(crate) fn mirror(op: Op) -> Op {
    match op {
        Op::Above => Op::Below,
        Op::Below => Op::Above,
        Op::CrossesAbove => Op::CrossesBelow,
        Op::CrossesBelow => Op::CrossesAbove,
    }
}

/// Position in the canonical order: prices first, numbers last, then short periods first.
fn key(operand: &Operand) -> (u8, [f64; 3]) {
    use Indicator::*;
    let one = |rank, period: u32| (rank, [period as f64, 0.0, 0.0]);
    match *operand {
        Operand::Price(field) => (field as u8, [0.0; 3]),
        Operand::Value(v) => (u8::MAX, [v, 0.0, 0.0]),
        Operand::Indicator(indicator) => match indicator {
            Sma { period } => one(10, period),
            Ema { period } => one(11, period),
            BollingerUpper { period, mult } => (12, [period as f64, mult, 0.0]),
            BollingerLower { period, mult } => (13, [period as f64, mult, 0.0]),
            DonchianHigh { period } => one(14, period),
            DonchianLow { period } => one(15, period),
            Rsi { period } => one(16, period),
            StochK { period } => one(17, period),
            Roc { period } => one(18, period),
            MacdLine { fast, slow } => (19, [fast as f64, slow as f64, 0.0]),
            MacdSignal { fast, slow, signal } => (20, [fast, slow, signal].map(f64::from)),
            Atr { period } => one(21, period),
            VolumeSma { period } => one(22, period),
        },
    }
}

fn compare_operands(a: &Operand, b: &Operand) -> Ordering {
    let ((rank_a, a), (rank_b, b)) = (key(a), key(b));
    let numbers = a.iter().zip(&b).map(|(a, b)| a.total_cmp(b));
    rank_a
        .cmp(&rank_b)
        .then_with(|| numbers.fold(Ordering::Equal, Ordering::then))
}

fn compare(a: &Rule, b: &Rule) -> Ordering {
    let rank = |r: &Rule| match r {
        Rule::Is(..) => 0,
        Rule::All(_) => 1,
        Rule::Any(_) => 2,
    };
    match (a, b) {
        (Rule::Is(a1, op1, b1), Rule::Is(a2, op2, b2)) => compare_operands(a1, a2)
            .then_with(|| compare_operands(b1, b2))
            .then_with(|| (*op1 as u8).cmp(&(*op2 as u8))),
        (Rule::All(a), Rule::All(b)) | (Rule::Any(a), Rule::Any(b)) => {
            let first_difference = a.iter().zip(b).map(|(a, b)| compare(a, b));
            first_difference
                .fold(Ordering::Equal, Ordering::then)
                .then(a.len().cmp(&b.len()))
        }
        _ => rank(a).cmp(&rank(b)),
    }
}

/// One line for people. Two sides are joined with ` || `.
pub fn formula(strategy: &Strategy) -> String {
    let side = |name: &str, side: &SideRules| {
        let mut parts = vec![format!("{name} {}", rule_text(&side.entry))];
        if let Some(exit) = &side.exit {
            parts.push(format!("EXIT {}", rule_text(exit)));
        }
        if let Some(stop) = &side.stop {
            parts.push(format!("SL {}", level_text(stop)));
        }
        if let Some(target) = &side.target {
            parts.push(format!("TP {}", level_text(target)));
        }
        parts.join(" | ")
    };
    let long = strategy.long.as_ref().map(|s| side("LONG", s));
    let short = strategy.short.as_ref().map(|s| side("SHORT", s));
    [long, short]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" || ")
}

/// Number of comparisons, entry and exit, both sides.
pub fn conditions(strategy: &Strategy) -> usize {
    [&strategy.long, &strategy.short]
        .into_iter()
        .flatten()
        .map(|s| comparisons(&s.entry) + s.exit.as_ref().map_or(0, comparisons))
        .sum()
}

pub(crate) fn comparisons(rule: &Rule) -> usize {
    match rule {
        Rule::All(rules) | Rule::Any(rules) => rules.iter().map(comparisons).sum(),
        Rule::Is(..) => 1,
    }
}

pub(crate) fn rule_text(rule: &Rule) -> String {
    let group = |rules: &[Rule], word: &str| {
        let texts = rules.iter().map(|r| match r {
            Rule::Is(..) => rule_text(r),
            _ => format!("({})", rule_text(r)),
        });
        texts.collect::<Vec<_>>().join(word)
    };
    match rule {
        Rule::All(rules) => group(rules, " AND "),
        Rule::Any(rules) => group(rules, " OR "),
        Rule::Is(a, op, b) => {
            let op = match op {
                Op::Above => ">",
                Op::Below => "<",
                Op::CrossesAbove => "crosses above",
                Op::CrossesBelow => "crosses below",
            };
            format!("{} {op} {}", operand_text(a), operand_text(b))
        }
    }
}

pub(crate) fn operand_text(operand: &Operand) -> String {
    use Indicator::*;
    match *operand {
        Operand::Price(field) => match field {
            PriceField::Open => "Open",
            PriceField::High => "High",
            PriceField::Low => "Low",
            PriceField::Close => "Close",
            PriceField::Volume => "Volume",
        }
        .into(),
        Operand::Value(v) => v.to_string(),
        Operand::Indicator(indicator) => match indicator {
            Sma { period } => format!("SMA({period})"),
            Ema { period } => format!("EMA({period})"),
            Rsi { period } => format!("RSI({period})"),
            Atr { period } => format!("ATR({period})"),
            Roc { period } => format!("ROC({period})"),
            StochK { period } => format!("Stoch({period})"),
            BollingerUpper { period, mult } => format!("Bollinger upper({period}, {mult})"),
            BollingerLower { period, mult } => format!("Bollinger lower({period}, {mult})"),
            MacdLine { fast, slow } => format!("MACD({fast}, {slow})"),
            MacdSignal { fast, slow, signal } => format!("MACD signal({fast}, {slow}, {signal})"),
            DonchianHigh { period } => format!("Donchian high({period})"),
            DonchianLow { period } => format!("Donchian low({period})"),
            VolumeSma { period } => format!("Volume SMA({period})"),
        },
    }
}

fn level_text(level: &Level) -> String {
    match level {
        Level::Percent { value } => format!("{value}%"),
        Level::Atr { period, mult } => format!("{mult} x ATR({period})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLOSE: Operand = Operand::Price(PriceField::Close);

    fn ema(period: u32) -> Operand {
        Operand::Indicator(Indicator::Ema { period })
    }

    fn rsi_below(v: f64) -> Rule {
        let rsi = Operand::Indicator(Indicator::Rsi { period: 14 });
        Rule::Is(rsi, Op::Below, Operand::Value(v))
    }

    fn cross() -> Rule {
        Rule::Is(ema(20), Op::CrossesAbove, ema(50))
    }

    fn long(entry: Rule) -> Strategy {
        Strategy {
            name: "x".into(),
            long: Some(SideRules {
                entry,
                exit: Some(Rule::Is(CLOSE, Op::Below, ema(50))),
                stop: Some(Level::Atr {
                    period: 14,
                    mult: 2.0,
                }),
                target: Some(Level::Percent { value: 4.0 }),
            }),
            short: None,
        }
    }

    #[test]
    fn writes_the_formula() {
        let mut s = long(Rule::All(vec![cross(), rsi_below(70.0)]));
        let text = "LONG EMA(20) crosses above EMA(50) AND RSI(14) < 70 \
                    | EXIT Close < EMA(50) | SL 2 x ATR(14) | TP 4%";
        assert_eq!(formula(&s), text);
        assert_eq!(formula(&canonical(&s)), text);
        assert_eq!(conditions(&s), 3);

        let nested = Rule::All(vec![cross(), Rule::Any(vec![rsi_below(30.5), cross()])]);
        s.short = Some(SideRules {
            entry: nested,
            exit: None,
            stop: Some(Level::Percent { value: 0.5 }),
            target: None,
        });
        let short = " || SHORT EMA(20) crosses above EMA(50) AND \
                     (RSI(14) < 30.5 OR EMA(20) crosses above EMA(50)) | SL 0.5%";
        assert_eq!(formula(&s), format!("{text}{short}"));
        assert_eq!(conditions(&s), 6);
    }

    #[test]
    fn the_id_reads_the_meaning_and_not_the_order() {
        let mirrored = Rule::Is(ema(50), Op::CrossesBelow, ema(20));
        let zero = |v| {
            let line = Operand::Indicator(Indicator::MacdLine { fast: 5, slow: 9 });
            Rule::Is(line, Op::Above, Operand::Value(v))
        };
        let any = |rules| Rule::Any(rules);
        let all = |rules| Rule::All(rules);
        let base = all(vec![
            cross(),
            rsi_below(70.0),
            any(vec![zero(0.0), rsi_below(20.0)]),
        ]);
        let same = [
            all(vec![
                any(vec![rsi_below(20.0), zero(-0.0)]),
                rsi_below(70.0),
                mirrored.clone(),
            ]),
            all(vec![
                all(vec![rsi_below(70.0), mirrored]),
                any(vec![rsi_below(20.0), zero(0.0)]),
            ]),
        ];
        let expected = id(&long(base.clone()));
        assert_eq!(expected.len(), 16);
        for rule in same {
            let mut s = long(rule);
            s.name = "another name".into();
            assert_eq!(id(&s), expected);
            assert_eq!(canonical(&canonical(&s)), canonical(&s));
        }
        // Each of these has another meaning.
        let different = [
            all(vec![cross(), rsi_below(70.0)]),
            all(vec![
                cross(),
                rsi_below(70.00000000000001),
                any(vec![zero(0.0), rsi_below(20.0)]),
            ]),
            any(vec![
                cross(),
                rsi_below(70.0),
                any(vec![zero(0.0), rsi_below(20.0)]),
            ]),
            all(vec![
                Rule::Is(ema(50), Op::CrossesAbove, ema(20)),
                rsi_below(70.0),
                any(vec![zero(0.0), rsi_below(20.0)]),
            ]),
        ];
        for rule in different {
            assert_ne!(id(&long(rule)), expected);
        }
        let mut short = long(base);
        std::mem::swap(&mut short.long, &mut short.short);
        assert_ne!(id(&short), expected);
    }

    #[test]
    fn the_canonical_json_keeps_each_float() {
        for v in [0.1 + 0.2, 1.0 / 3.0, 5e-324, 69.99999999999999] {
            let s = canonical(&long(rsi_below(v)));
            let back: Strategy = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
            assert_eq!(back, s);
        }
    }
}
