//! Random strategies, crossover and mutation (SPEC section 3).
//!
//! Each change is a free try on a copy. [`Catalogue::check`] decides if the copy lives, so no
//! rule about valid strategies is written here a second time.
use crate::blocks::{kind, Catalogue, Kind};
use crate::formula::{canonical, named};
use crate::rng::Rng;
use crate::settings::Direction;
use fvbe_engine::{Indicator, Level, Op, Operand, Rule, SideRules, Strategy};

/// Tries before an operator gives up. Most need one or two.
const TRIES: usize = 60;

pub fn random(catalogue: &Catalogue, rng: &mut Rng) -> Strategy {
    let direction = catalogue.blocks.direction;
    for _ in 0..TRIES {
        let strategy = Strategy {
            name: String::new(),
            long: (direction != Direction::Short).then(|| random_side(catalogue, rng)),
            short: (direction != Direction::Long).then(|| random_side(catalogue, rng)),
        };
        if catalogue.check(&strategy).is_ok() {
            return named(canonical(&strategy));
        }
    }
    named(canonical(catalogue.simplest()))
}

/// A copy of `a` with one part of `b`. Both must pass the check of the catalogue.
pub fn crossover(catalogue: &Catalogue, a: &Strategy, b: &Strategy, rng: &mut Rng) -> Strategy {
    let (a, b) = (canonical(a), canonical(b));
    for _ in 0..TRIES {
        let mut child = a.clone();
        swap_part(&mut child, &b, rng);
        let child = canonical(&child);
        if child != a && child != b && catalogue.check(&child).is_ok() {
            return named(child);
        }
    }
    named(a)
}

/// A copy with one change.
pub fn mutate(catalogue: &Catalogue, strategy: &Strategy, rng: &mut Rng) -> Strategy {
    let parent = canonical(strategy);
    for _ in 0..TRIES {
        let mut child = parent.clone();
        let mut sides: Vec<_> = [&mut child.long, &mut child.short]
            .into_iter()
            .flatten()
            .collect();
        if sides.is_empty() {
            break;
        }
        let side = rng.below(sides.len());
        change_part(catalogue, sides[side], rng);
        let child = canonical(&child);
        if child != parent && catalogue.check(&child).is_ok() {
            return named(child);
        }
    }
    random(catalogue, rng)
}

fn random_side(catalogue: &Catalogue, rng: &mut Rng) -> SideRules {
    SideRules {
        entry: random_rule(catalogue, catalogue.blocks.max_entry_conditions, rng),
        exit: random_exit(catalogue, rng).filter(|_| rng.chance(0.5)),
        stop: Some(catalogue.stop(rng)),
        target: catalogue.target(rng).filter(|_| rng.chance(0.7)),
    }
}

fn random_exit(catalogue: &Catalogue, rng: &mut Rng) -> Option<Rule> {
    let limit = catalogue.blocks.max_exit_conditions;
    (limit > 0).then(|| random_rule(catalogue, limit, rng))
}

/// From 1 to `limit` comparisons, sometimes with inner groups.
fn random_rule(catalogue: &Catalogue, limit: usize, rng: &mut Rng) -> Rule {
    let mut left = 1 + rng.below(limit);
    if left == 1 {
        return catalogue.comparison(rng);
    }
    let all = rng.chance(0.7);
    let mut rules = Vec::new();
    while left > 0 {
        // One inner group must not take everything: the outer group needs 2 rules.
        let room = if rules.is_empty() { left - 1 } else { left };
        let size = if room >= 2 && rng.chance(0.25) {
            2 + rng.below(room - 1)
        } else {
            1
        };
        rules.push(if size == 1 {
            catalogue.comparison(rng)
        } else {
            group(!all, (0..size).map(|_| catalogue.comparison(rng)).collect())
        });
        left -= size;
    }
    group(all, rules)
}

fn group(all: bool, rules: Vec<Rule>) -> Rule {
    if all {
        Rule::All(rules)
    } else {
        Rule::Any(rules)
    }
}

/// Puts one part of `b` in the same place of `child`. It can do nothing.
fn swap_part(child: &mut Strategy, b: &Strategy, rng: &mut Rng) {
    let (own, same, opposite) = if rng.chance(0.5) {
        (&mut child.long, &b.long, &b.short)
    } else {
        (&mut child.short, &b.short, &b.long)
    };
    let choice = rng.below(8);
    if choice == 0 {
        if same.is_some() {
            own.clone_from(same);
        }
        return;
    }
    // A strategy of the user can have one side only: then its other side gives the part.
    let (Some(own), Some(other)) = (own, same.as_ref().or(opposite.as_ref())) else {
        return;
    };
    match choice {
        1..=3 => swap_rule(&mut own.entry, &other.entry, rng),
        4 => match (&mut own.exit, &other.exit) {
            (Some(own), Some(other)) if rng.chance(0.5) => swap_rule(own, other, rng),
            (own, other) => own.clone_from(other),
        },
        5 => own.stop = other.stop,
        6 => own.target = other.target,
        _ => match (&mut own.exit, &other.exit) {
            (Some(own), Some(other)) if rng.chance(0.3) => swap_operand(own, other, rng),
            _ => swap_operand(&mut own.entry, &other.entry, rng),
        },
    }
}

fn swap_rule(own: &mut Rule, other: &Rule, rng: &mut Rng) {
    // `node` needs a mutable tree.
    let mut other = other.clone();
    let part = random_node(&mut other, rng).clone();
    *random_node(own, rng) = part;
}

fn swap_operand(own: &mut Rule, other: &Rule, rng: &mut Rng) {
    let mut other = other.clone();
    let (Rule::Is(a1, _, b1), Rule::Is(a2, _, b2)) =
        (random_leaf(own, rng), random_leaf(&mut other, rng))
    else {
        return;
    };
    // The first operand of a canonical comparison is never a number.
    if kind(a1) == kind(a2) {
        let new = if rng.chance(0.5) { *a2 } else { *b2 };
        *(if rng.chance(0.5) { a1 } else { b1 }) = new;
    }
}

/// One mutation of one side. It can do nothing or give an invalid side.
fn change_part(catalogue: &Catalogue, side: &mut SideRules, rng: &mut Rng) {
    // The changes of the rules work on the entry or on the exit.
    let is_exit = side.exit.is_some() && rng.chance(0.3);
    let limit = if is_exit {
        catalogue.blocks.max_exit_conditions
    } else {
        catalogue.blocks.max_entry_conditions
    };
    let rule = match &mut side.exit {
        Some(exit) if is_exit => exit,
        _ => &mut side.entry,
    };
    match rng.below(16) {
        0..=2 => near_values(catalogue, random_leaf(rule, rng), rng),
        3 => {
            let (level, is_stop) = match &mut side.target {
                Some(target) if rng.chance(0.5) => (target, false),
                _ => match &mut side.stop {
                    Some(stop) => (stop, true),
                    None => return,
                },
            };
            near_level(catalogue, level, is_stop, rng);
        }
        4 => change_operand(catalogue, random_leaf(rule, rng), rng),
        5 => {
            if let Rule::Is(_, op, _) = random_leaf(rule, rng) {
                *op = *rng.pick(&[Op::Above, Op::Below, Op::CrossesAbove, Op::CrossesBelow]);
            }
        }
        6 => {
            if let Rule::Is(a, _, Operand::Value(v)) = random_leaf(rule, rng) {
                let levels = kind(a).map_or(&[][..], |k| catalogue.levels(k));
                if !levels.is_empty() {
                    *v = *rng.pick(levels);
                }
            }
        }
        7 => *random_leaf(rule, rng) = catalogue.comparison(rng),
        8 | 9 => {
            let new = catalogue.comparison(rng);
            match random_node(rule, rng) {
                Rule::All(rules) | Rule::Any(rules) => rules.push(new),
                leaf => *leaf = group(rng.chance(0.7), vec![leaf.clone(), new]),
            }
        }
        10 | 11 => {
            if let Rule::All(rules) | Rule::Any(rules) = random_node(rule, rng) {
                let i = rng.below(rules.len());
                if matches!(rules[i], Rule::Is(..)) {
                    // A group of one rule becomes that rule in the canonical form.
                    rules.remove(i);
                }
            }
        }
        12 => {
            let node = random_node(rule, rng);
            *node = match std::mem::replace(node, Rule::All(vec![])) {
                Rule::All(rules) => Rule::Any(rules),
                Rule::Any(rules) => Rule::All(rules),
                leaf => leaf,
            };
        }
        13 => {
            // Change or add, or remove.
            side.exit = random_exit(catalogue, rng).filter(|_| rng.chance(0.6));
        }
        14 => {
            if rng.chance(0.5) {
                side.stop = Some(catalogue.stop(rng));
            } else {
                side.target = catalogue.target(rng).filter(|_| rng.chance(0.7));
            }
        }
        _ => *random_node(rule, rng) = random_rule(catalogue, limit, rng),
    }
}

/// Moves one value of a comparison one or two places in its list.
fn near_values(catalogue: &Catalogue, leaf: &mut Rule, rng: &mut Rng) {
    use Indicator::{MacdLine, MacdSignal};
    use Operand::Indicator as I;
    let Rule::Is(a, _, b) = leaf else { return };
    let blocks = &catalogue.blocks;
    if let I(MacdLine { fast, slow }) = a {
        // The line and its signal must keep the same periods.
        let mut periods = [*fast, *slow];
        if let I(MacdSignal { signal, .. }) = b {
            let mut signal = *signal;
            if rng.chance(0.5) {
                near(&blocks.macd_signals, &mut signal, rng);
            } else {
                near(&blocks.macd_periods, &mut periods, rng);
            }
            let [fast, slow] = periods;
            *b = I(MacdSignal { fast, slow, signal });
        } else {
            near(&blocks.macd_periods, &mut periods, rng);
        }
        [*fast, *slow] = periods;
        return;
    }
    let family = kind(a);
    match if rng.chance(0.5) { a } else { b } {
        Operand::Price(_) => {}
        Operand::Value(v) => near(family.map_or(&[], |k| catalogue.levels(k)), v, rng),
        I(indicator) => near_indicator(catalogue, indicator, rng),
    }
}

fn near_indicator(catalogue: &Catalogue, indicator: &mut Indicator, rng: &mut Rng) {
    use Indicator::*;
    let b = &catalogue.blocks;
    match indicator {
        Sma { period } => near(&b.sma_periods, period, rng),
        Ema { period } => near(&b.ema_periods, period, rng),
        Rsi { period } => near(&b.rsi_periods, period, rng),
        Atr { period } => near(&b.atr_periods, period, rng),
        Roc { period } => near(&b.roc_periods, period, rng),
        StochK { period } => near(&b.stoch_periods, period, rng),
        DonchianHigh { period } | DonchianLow { period } => near(&b.donchian_periods, period, rng),
        VolumeSma { period } => near(&b.volume_periods, period, rng),
        BollingerUpper { period, mult } | BollingerLower { period, mult } => {
            if rng.chance(0.5) {
                near(&b.bollinger_periods, period, rng)
            } else {
                near(&b.bollinger_mults, mult, rng)
            }
        }
        // Both change together in `near_values`.
        MacdLine { .. } | MacdSignal { .. } => {}
    }
}

fn near_level(catalogue: &Catalogue, level: &mut Level, is_stop: bool, rng: &mut Rng) {
    let b = &catalogue.blocks;
    let (percents, mults) = if is_stop {
        (&b.stop_percents, &b.stop_atr_mults)
    } else {
        (&b.target_percents, &b.target_atr_mults)
    };
    match level {
        Level::Percent { value } => near(percents, value, rng),
        Level::Atr { period, .. } if rng.chance(0.5) => near(&b.level_atr_periods, period, rng),
        Level::Atr { mult, .. } => near(mults, mult, rng),
    }
}

/// `list` is sorted. The value itself does not have to be in it.
fn near<T: Copy + PartialOrd>(list: &[T], value: &mut T, rng: &mut Rng) {
    if list.is_empty() {
        return;
    }
    let step = 1 + rng.below(2);
    let i = if rng.chance(0.5) {
        list.partition_point(|v| *v <= *value) + step - 1
    } else {
        list.partition_point(|v| *v < *value).saturating_sub(step)
    };
    *value = list[i.min(list.len() - 1)];
}

fn change_operand(catalogue: &Catalogue, leaf: &mut Rule, rng: &mut Rng) {
    let Rule::Is(a, _, b) = leaf else { return };
    if let Operand::Indicator(Indicator::MacdLine { fast, slow }) = a {
        *b = catalogue.macd_partner(*fast, *slow, rng);
    } else if let Some(new) = kind(a).and_then(|k: Kind| catalogue.operand(k, rng)) {
        *(if rng.chance(0.5) { a } else { b }) = new;
    }
}

fn count(rule: &Rule) -> usize {
    match rule {
        Rule::All(rules) | Rule::Any(rules) => 1 + rules.iter().map(count).sum::<usize>(),
        Rule::Is(..) => 1,
    }
}

/// A random group or comparison of the tree.
fn random_node<'a>(rule: &'a mut Rule, rng: &mut Rng) -> &'a mut Rule {
    fn nth(rule: &mut Rule, mut n: usize) -> &mut Rule {
        if n == 0 {
            return rule;
        }
        n -= 1;
        if let Rule::All(rules) | Rule::Any(rules) = rule {
            for rule in rules {
                let size = count(rule);
                if n < size {
                    return nth(rule, n);
                }
                n -= size;
            }
        }
        unreachable!("n is less than the number of nodes")
    }
    let n = rng.below(count(rule));
    nth(rule, n)
}

/// A random comparison of the tree.
fn random_leaf<'a>(rule: &'a mut Rule, rng: &mut Rng) -> &'a mut Rule {
    fn collect<'a>(rule: &'a mut Rule, out: &mut Vec<&'a mut Rule>) {
        match rule {
            Rule::All(rules) | Rule::Any(rules) => rules.iter_mut().for_each(|r| collect(r, out)),
            Rule::Is(..) => out.push(rule),
        }
    }
    let mut leaves = Vec::new();
    collect(rule, &mut leaves);
    let i = rng.below(leaves.len());
    leaves.swap_remove(i)
}
