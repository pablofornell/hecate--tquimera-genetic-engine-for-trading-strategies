//! The typed search space: which comparisons exist, and which of them make sense (SPEC section 2).
use crate::formula::{canonical_rule, comparisons, operand_text, rule_text};
use crate::rng::Rng;
use crate::settings::{BlockSettings, Direction};
use crate::{Error, Result};
use fvbe_engine::{Indicator, Level, Op, Operand, PriceField, Rule, SideRules, Strategy};

/// Limit of the engine.
const MAX_PERIOD: u32 = 10_000;
/// Tries for one random comparison before the catalogue gives a fixed one.
const TRIES: usize = 30;

/// The type of an operand. Only operands of one type can be compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Price,
    Rsi,
    Stoch,
    Roc,
    Macd,
    Atr,
    Volume,
}

/// A number has no type of its own: it takes the type of its partner.
pub(crate) fn kind(operand: &Operand) -> Option<Kind> {
    use Indicator::*;
    Some(match operand {
        Operand::Value(_) => return None,
        Operand::Price(PriceField::Volume) => Kind::Volume,
        Operand::Price(_) => Kind::Price,
        Operand::Indicator(indicator) => match indicator {
            Sma { .. }
            | Ema { .. }
            | BollingerUpper { .. }
            | BollingerLower { .. }
            | DonchianHigh { .. }
            | DonchianLow { .. } => Kind::Price,
            Rsi { .. } => Kind::Rsi,
            StochK { .. } => Kind::Stoch,
            Roc { .. } => Kind::Roc,
            MacdLine { .. } | MacdSignal { .. } => Kind::Macd,
            Atr { .. } => Kind::Atr,
            VolumeSma { .. } => Kind::Volume,
        },
    })
}

/// The table of SPEC section 2.
fn same_type(a: &Operand, b: &Operand) -> bool {
    use Indicator::{MacdLine, MacdSignal};
    use Operand::{Indicator as I, Value};
    match (a, b) {
        (I(MacdLine { .. }), Value(v)) | (Value(v), I(MacdLine { .. })) => *v == 0.0,
        (
            I(MacdLine { fast, slow }),
            I(MacdSignal {
                fast: f, slow: s, ..
            }),
        )
        | (
            I(MacdSignal {
                fast: f, slow: s, ..
            }),
            I(MacdLine { fast, slow }),
        ) => (fast, slow) == (f, s),
        _ => match (kind(a), kind(b)) {
            (Some(Kind::Macd), _) | (_, Some(Kind::Macd)) | (None, None) => false,
            (Some(k), None) | (None, Some(k)) => matches!(k, Kind::Rsi | Kind::Stoch | Kind::Roc),
            (Some(a), Some(b)) => a == b,
        },
    }
}

/// The operators that can be true and can be false for this pair.
///
/// Both orders possible: all four. A market can go from one order to the other, and on the way
/// there is a candle that crosses. One order only: the other operators are never true, and the
/// possible order is almost always true, because equality needs flat prices. The exception is
/// two Donchian highs (or lows): they are equal whenever the newer part holds the extreme.
pub(crate) fn operators(a: &Operand, b: &Operand) -> &'static [Op] {
    use Indicator::{DonchianHigh, DonchianLow};
    use Operand::Indicator as I;
    if !same_type(a, b) {
        return &[];
    }
    let same_extreme = matches!(
        (a, b),
        (I(DonchianHigh { .. }), I(DonchianHigh { .. }))
            | (I(DonchianLow { .. }), I(DonchianLow { .. }))
    );
    match (can_be_above(a, b), can_be_above(b, a)) {
        (true, true) => &[Op::Above, Op::Below, Op::CrossesAbove, Op::CrossesBelow],
        (true, false) if same_extreme => &[Op::Above, Op::CrossesAbove],
        (false, true) if same_extreme => &[Op::Below, Op::CrossesBelow],
        _ => &[],
    }
}

/// `false` only if mathematics makes `a > b` impossible on every price history.
/// Operands of different types have no order, so they give `true`.
fn can_be_above(a: &Operand, b: &Operand) -> bool {
    use Indicator::{DonchianHigh, DonchianLow, Roc, Rsi, StochK};
    use Operand::{Indicator as I, Price, Value};
    use PriceField::{Close, High, Low};
    if a == b {
        return false;
    }
    match (a, b) {
        (Value(a), Value(b)) => a > b,
        // Rsi and stochastic are from 0 to 100. A price above 0 cannot lose 100 %.
        (I(Rsi { .. } | StochK { .. }), Value(v)) => *v < 100.0,
        (Value(v), I(Rsi { .. } | StochK { .. })) => *v > 0.0,
        (Value(v), I(Roc { .. })) => *v > -100.0,
        _ if kind(a) != kind(b) || kind(a) != Some(Kind::Price) => true,

        (Price(a), Price(b)) => *a != Low && *b != High,
        // Both windows have the previous candle, and its high is not below its low.
        (I(DonchianLow { .. }), I(DonchianHigh { .. })) => false,
        // The longer window holds the shorter one.
        (I(DonchianHigh { period: a }), I(DonchianHigh { period: b })) => a > b,
        (I(DonchianLow { period: a }), I(DonchianLow { period: b })) => a < b,

        // The low is not above the close, so it is above a band only if the close is.
        (Price(Low), _) => can_be_above(&Price(Close), b),
        (_, Price(High)) => can_be_above(a, &Price(Close)),

        // The mirror image of the prices turns this into the case below.
        (I(DonchianLow { period }), _) => {
            window(b).is_none_or(|(q, y)| window_above_donchian(q, -y, *period))
        }
        (_, I(DonchianHigh { period })) => {
            window(a).is_none_or(|(p, x)| window_above_donchian(p, x, *period))
        }
        _ => match (window(a), window(b)) {
            (Some(a), Some(b)) => window_above(a, b),
            // Open, high, low, EMA: something outside the window moves them.
            _ => true,
        },
    }
}

/// `(p, x)`: the operand is `mean + x * deviation` of the last `p` closes.
fn window(operand: &Operand) -> Option<(f64, f64)> {
    match *operand {
        Operand::Price(PriceField::Close) => Some((1.0, 0.0)),
        Operand::Indicator(Indicator::Sma { period }) => Some((period as f64, 0.0)),
        Operand::Indicator(Indicator::BollingerUpper { period, mult }) => {
            Some((period as f64, mult))
        }
        Operand::Indicator(Indicator::BollingerLower { period, mult }) => {
            Some((period as f64, -mult))
        }
        _ => None,
    }
}

/// A limit that is reached exactly, such as `mult = sqrt(p - 1)`, has a rounding error.
const ROUNDING: f64 = 1.0 - 1e-12;

/// Can `mean(p) + x * dev(p)` be above `mean(q) + y * dev(q)`? Both windows end now.
///
/// Take p < q, f = p/q, d = mean(p) - mean of the older closes. Then
/// `mean(p) - mean(q) = (1-f) d` and `dev(q)^2 >= f dev(p)^2 + f (1-f) d^2`, with equality if the
/// older closes are equal. By Cauchy-Schwarz the largest `((1-f) d + x dev(p)) / dev(q)` is
/// `sqrt((1 - f + x^2) / f)` for `x >= 0` (at `dev(p) = x d`), and the case `x = 0` for `x < 0`.
/// It is above `y` if `q (x^2 + 1) > p (y^2 + 1)`. The close (p = 1, x = 0) gives `y < sqrt(q - 1)`.
fn window_above((p, x): (f64, f64), (q, y): (f64, f64)) -> bool {
    if p == q {
        x > y
    } else if p > q {
        // Mirror the prices: `a > b` is `-b > -a`.
        window_above((q, -y), (p, -x))
    } else {
        let x = x.max(0.0);
        y < 0.0 || q * (x * x + 1.0) * ROUNDING > p * (y * y + 1.0)
    }
}

/// Can `mean(q) + x * dev(q)` be above the highest high of the `donchian` candles before now?
///
/// `k` closes of the window are under those highs. The mean of `k` of `q` values is at least
/// `mean - dev * sqrt((q - k) / k)`, so a lower band with a larger mult is never above it.
fn window_above_donchian(q: f64, x: f64, donchian: u32) -> bool {
    let k = (donchian as f64).min(q - 1.0);
    x >= 0.0 || k * (x * x + 1.0) < q * ROUNDING
}

/// `(high, low)`: a comparison that is true now says `high > low`.
fn order<'a>(a: &'a Operand, op: Op, b: &'a Operand) -> (&'a Operand, &'a Operand) {
    match op {
        Op::Above | Op::CrossesAbove => (a, b),
        Op::Below | Op::CrossesBelow => (b, a),
    }
}

fn is_cross(op: Op) -> bool {
    matches!(op, Op::CrossesAbove | Op::CrossesBelow)
}

/// Two comparisons, in canonical form, that cannot be true on the same candle.
fn contradict(first: &Rule, second: &Rule) -> bool {
    let (Rule::Is(a1, op1, b1), Rule::Is(a2, op2, b2)) = (first, second) else {
        return false;
    };
    let (high1, low1) = order(a1, *op1, b1);
    let (high2, low2) = order(a2, *op2, b2);
    // high1 <= low2 < high2 <= low1 < high1
    if !can_be_above(high1, low2) && !can_be_above(high2, low1) {
        return true;
    }
    // Up through one number and down through another one in the same candle.
    let numbers = matches!((b1, b2), (Operand::Value(_), Operand::Value(_)));
    a1 == a2 && numbers && op1 != op2 && is_cross(*op1) && is_cross(*op2)
}

/// Two comparisons of which one is always true, except when all four values are equal.
fn cover_everything(first: &Rule, second: &Rule) -> bool {
    let (Rule::Is(a1, op1, b1), Rule::Is(a2, op2, b2)) = (first, second) else {
        return false;
    };
    let (high1, low1) = order(a1, *op1, b1);
    let (high2, low2) = order(a2, *op2, b2);
    // Both false: high1 <= low1 <= high2 <= low2 <= high1
    !is_cross(*op1) && !is_cross(*op2) && !can_be_above(low1, high2) && !can_be_above(low2, high1)
}

/// Rejects rules that contradict each other. `rule` is canonical, so no group is directly in a
/// group of the same kind.
fn check_sense(rule: &Rule) -> Result<()> {
    let (rules, is_all) = match rule {
        Rule::All(rules) => (rules, true),
        Rule::Any(rules) => (rules, false),
        Rule::Is(..) => return Ok(()),
    };
    for (i, rule) in rules.iter().enumerate() {
        check_sense(rule)?;
        let others = &rules[..i];
        if others.contains(rule) {
            let text = rule_text(rule);
            return Err(Error::new(format!("'{text}' is two times in one group")));
        }
    }
    // A comparison of this group decides what the comparisons in its inner groups can still do.
    // Two inner groups can share a comparison: (A or B) and (not A or C) makes sense.
    let mut inner = Vec::new();
    for rule in rules {
        leaves(rule, &mut inner);
    }
    for rule in rules.iter().filter(|r| matches!(r, Rule::Is(..))) {
        for other in inner.iter().filter(|o| !std::ptr::eq(**o, rule)) {
            let problem = if rule == *other {
                "are the same, so one has no effect"
            } else if is_all && contradict(rule, other) {
                "can never be true together"
            } else if !is_all && cover_everything(rule, other) {
                "together are always true"
            } else {
                continue;
            };
            let (a, b) = (rule_text(rule), rule_text(other));
            return Err(Error::new(format!("'{a}' and '{b}' {problem}")));
        }
    }
    Ok(())
}

pub(crate) fn leaves<'a>(rule: &'a Rule, out: &mut Vec<&'a Rule>) {
    match rule {
        Rule::All(rules) | Rule::Any(rules) => rules.iter().for_each(|r| leaves(r, out)),
        Rule::Is(..) => out.push(rule),
    }
}

/// The blocks of one type that the settings permit.
struct Family {
    kind: Kind,
    /// One list per block, for example all the SMAs. Empty for MACD, whose partners are fixed.
    blocks: Vec<Vec<Operand>>,
    /// A pair that is known to be good.
    first: (Operand, Operand),
}

/// The permitted blocks, with their values sorted.
pub struct Catalogue {
    pub(crate) blocks: BlockSettings,
    prices: Vec<PriceField>,
    families: Vec<Family>,
    simplest: Strategy,
}

impl Catalogue {
    pub fn new(blocks: &BlockSettings, has_volume: bool) -> Result<Self> {
        let mut blocks = blocks.clone();
        let prices = check_lists(&mut blocks)?;
        if !has_volume {
            blocks.volume_periods.clear();
        }
        let families = families(&blocks, &prices)?;
        let Some(family) = families.first() else {
            return Err(Error::new(
                "blocks: no entry comparison is possible, because all the condition blocks are off",
            ));
        };

        let (a, b) = family.first;
        let mut stops = Vec::new();
        if let Some(value) = blocks.stop_percents.first() {
            stops.push(Level::Percent { value: *value });
        }
        if let (Some(period), Some(mult)) = (
            blocks.level_atr_periods.first(),
            blocks.stop_atr_mults.first(),
        ) {
            let (period, mult) = (*period, *mult);
            stops.push(Level::Atr { period, mult });
        }
        let Some(stop) = stops.first().copied() else {
            return Err(Error::new(
                "blocks: there are no stop values. Fill stop_percents, or stop_atr_mults and \
                 level_atr_periods",
            ));
        };
        let side = |op| SideRules {
            entry: Rule::Is(a, op, b),
            exit: None,
            stop: Some(stop),
            target: None,
        };
        // Each usable pair has two operators or more, so the sides are different.
        let ops = operators(&a, &b);
        let simplest = Strategy {
            name: String::new(),
            long: (blocks.direction != Direction::Short).then(|| side(ops[0])),
            short: (blocks.direction != Direction::Long).then(|| side(ops[1])),
        };
        let catalogue = Self {
            blocks,
            prices,
            families,
            simplest,
        };
        catalogue.check(&catalogue.simplest)?;
        Ok(catalogue)
    }

    /// Types, sense, limits and permitted blocks. The values do not have to be in the lists.
    pub fn check(&self, strategy: &Strategy) -> Result<()> {
        strategy.validate()?;
        let sides = [
            ("long", &strategy.long, Direction::Short),
            ("short", &strategy.short, Direction::Long),
        ];
        for (name, side, forbidden) in sides {
            let Some(side) = side else { continue };
            let result = if self.blocks.direction == forbidden {
                Err(Error::new("the direction setting does not permit it"))
            } else {
                self.check_side(side)
            };
            result.map_err(|e| {
                Error::new(format!("strategy '{}', {name} side: {e}", strategy.name))
            })?;
        }
        if let (Some(long), Some(short)) = (&strategy.long, &strategy.short) {
            // The engine makes no trade when both entries are true.
            if canonical_rule(&long.entry) == canonical_rule(&short.entry) {
                return Err(Error::new(format!(
                    "strategy '{}': the long and the short entry are the same, so it never trades",
                    strategy.name
                )));
            }
        }
        Ok(())
    }

    fn check_side(&self, side: &SideRules) -> Result<()> {
        let rule = |name: &str, rule: &Rule, limit: usize| {
            self.check_rule(rule, limit)
                .map_err(|e| Error::new(format!("{name}: {e}")))
        };
        rule("entry", &side.entry, self.blocks.max_entry_conditions)?;
        if let Some(exit) = &side.exit {
            rule("exit", exit, self.blocks.max_exit_conditions)?;
        }
        let Some(stop) = &side.stop else {
            return Err(Error::new("it has no stop"));
        };
        let b = &self.blocks;
        for (name, level, percents, mults) in [
            ("stop", Some(stop), &b.stop_percents, &b.stop_atr_mults),
            (
                "target",
                side.target.as_ref(),
                &b.target_percents,
                &b.target_atr_mults,
            ),
        ] {
            let off = match level {
                None => false,
                Some(Level::Percent { .. }) => percents.is_empty(),
                Some(Level::Atr { .. }) => mults.is_empty() || b.level_atr_periods.is_empty(),
            };
            if off {
                let text = format!("this type of {name} is off in the settings");
                return Err(Error::new(text));
            }
        }
        Ok(())
    }

    fn check_rule(&self, rule: &Rule, limit: usize) -> Result<()> {
        let count = comparisons(rule);
        if count > limit {
            let text = format!("the number of conditions is {count}, the limit is {limit}");
            return Err(Error::new(text));
        }
        self.check_shape(rule, 0)?;
        check_sense(&canonical_rule(rule))
    }

    fn check_shape(&self, rule: &Rule, depth: usize) -> Result<()> {
        match rule {
            Rule::Is(a, op, b) => self
                .check_comparison(a, *op, b)
                .map_err(|reason| Error::new(format!("'{}': {reason}", rule_text(rule)))),
            Rule::All(_) | Rule::Any(_) if depth == 2 => {
                Err(Error::new("the groups are more than 2 levels deep"))
            }
            Rule::All(rules) | Rule::Any(rules) if rules.len() < 2 => {
                Err(Error::new("a group needs 2 rules or more"))
            }
            Rule::All(rules) | Rule::Any(rules) => rules
                .iter()
                .try_for_each(|r| self.check_shape(r, depth + 1)),
        }
    }

    fn check_comparison(&self, a: &Operand, op: Op, b: &Operand) -> Result<()> {
        for operand in [a, b] {
            if !self.permits(operand) {
                let text = format!("{} is off in the settings", operand_text(operand));
                return Err(Error::new(text));
            }
            if is_copy(operand) {
                return Err(Error::new("with period 1 it is only a copy of its input"));
            }
        }
        if !same_type(a, b) {
            return Err(Error::new("these two cannot be compared"));
        }
        if let (Some(k), None) | (None, Some(k)) = (kind(a), kind(b)) {
            if k != Kind::Macd && self.levels(k).is_empty() {
                return Err(Error::new("numbers are off for this block in the settings"));
            }
        }
        if !operators(a, b).contains(&op) {
            let text = "the order of the two is fixed, so it is never true or always true";
            return Err(Error::new(text));
        }
        Ok(())
    }

    fn permits(&self, operand: &Operand) -> bool {
        use Indicator::*;
        let b = &self.blocks;
        match operand {
            Operand::Value(_) => true,
            Operand::Price(PriceField::Volume) => !b.volume_periods.is_empty(),
            Operand::Price(field) => self.prices.contains(field),
            Operand::Indicator(indicator) => match indicator {
                Sma { .. } => !b.sma_periods.is_empty(),
                Ema { .. } => !b.ema_periods.is_empty(),
                Rsi { .. } => !b.rsi_periods.is_empty(),
                Atr { .. } => !b.atr_periods.is_empty(),
                Roc { .. } => !b.roc_periods.is_empty(),
                StochK { .. } => !b.stoch_periods.is_empty(),
                BollingerUpper { .. } | BollingerLower { .. } => {
                    !b.bollinger_periods.is_empty() && !b.bollinger_mults.is_empty()
                }
                MacdLine { .. } => !b.macd_periods.is_empty(),
                MacdSignal { .. } => !b.macd_periods.is_empty() && !b.macd_signals.is_empty(),
                DonchianHigh { .. } | DonchianLow { .. } => !b.donchian_periods.is_empty(),
                VolumeSma { .. } => !b.volume_periods.is_empty(),
            },
        }
    }

    /// The numbers that a type can be compared with.
    pub(crate) fn levels(&self, kind: Kind) -> &[f64] {
        match kind {
            Kind::Rsi => &self.blocks.rsi_levels,
            Kind::Stoch => &self.blocks.stoch_levels,
            Kind::Roc => &self.blocks.roc_levels,
            _ => &[],
        }
    }

    /// Always valid: what the generator gives when chance finds nothing.
    pub(crate) fn simplest(&self) -> &Strategy {
        &self.simplest
    }

    /// Chooses the type first, then the block, then its values: long lists do not take over.
    pub(crate) fn comparison(&self, rng: &mut Rng) -> Rule {
        let family = rng.pick(&self.families);
        for _ in 0..TRIES {
            let (a, b) = if family.kind == Kind::Macd {
                let [fast, slow] = *rng.pick(&self.blocks.macd_periods);
                let line = Operand::Indicator(Indicator::MacdLine { fast, slow });
                (line, self.macd_partner(fast, slow, rng))
            } else {
                (family.operand(rng), family.operand(rng))
            };
            let ops = operators(&a, &b);
            if !ops.is_empty() {
                return Rule::Is(a, *rng.pick(ops), b);
            }
        }
        let (a, b) = family.first;
        Rule::Is(a, *rng.pick(operators(&a, &b)), b)
    }

    /// A random block or number of a type. MACD has no free choice: see [`Self::macd_partner`].
    pub(crate) fn operand(&self, kind: Kind, rng: &mut Rng) -> Option<Operand> {
        let family = self.families.iter().find(|f| f.kind == kind)?;
        (!family.blocks.is_empty()).then(|| family.operand(rng))
    }

    /// The signal of this MACD line, or 0.
    pub(crate) fn macd_partner(&self, fast: u32, slow: u32, rng: &mut Rng) -> Operand {
        let signals = &self.blocks.macd_signals;
        if signals.is_empty() || rng.chance(0.5) {
            return Operand::Value(0.0);
        }
        let signal = *rng.pick(signals);
        Operand::Indicator(Indicator::MacdSignal { fast, slow, signal })
    }

    pub(crate) fn stop(&self, rng: &mut Rng) -> Level {
        let b = &self.blocks;
        self.level(&b.stop_percents, &b.stop_atr_mults, rng)
            .expect("Catalogue::new checks that there is a stop")
    }

    /// `None` if the settings have no targets.
    pub(crate) fn target(&self, rng: &mut Rng) -> Option<Level> {
        let b = &self.blocks;
        self.level(&b.target_percents, &b.target_atr_mults, rng)
    }

    fn level(&self, percents: &[f64], mults: &[f64], rng: &mut Rng) -> Option<Level> {
        let periods = &self.blocks.level_atr_periods;
        let atr = !mults.is_empty() && !periods.is_empty();
        if percents.is_empty() && !atr {
            return None;
        }
        Some(if !atr || (!percents.is_empty() && rng.chance(0.5)) {
            let value = *rng.pick(percents);
            Level::Percent { value }
        } else {
            let (period, mult) = (*rng.pick(periods), *rng.pick(mults));
            Level::Atr { period, mult }
        })
    }
}

impl Family {
    fn operand(&self, rng: &mut Rng) -> Operand {
        let block = rng.pick(&self.blocks);
        *rng.pick(block)
    }
}

/// An average of one value is that value.
fn is_copy(operand: &Operand) -> bool {
    use Indicator::*;
    let Operand::Indicator(indicator) = operand else {
        return false;
    };
    matches!(
        indicator,
        Sma { period: 1 }
            | Ema { period: 1 }
            | BollingerUpper { period: 1, .. }
            | BollingerLower { period: 1, .. }
            | VolumeSma { period: 1 }
            | MacdSignal { signal: 1, .. }
    )
}

/// Checks each value, also in the lists of blocks that are off. Sorts the lists and removes copies.
fn check_lists(b: &mut BlockSettings) -> Result<Vec<PriceField>> {
    if b.max_entry_conditions == 0 {
        return Err(Error::new("blocks.max_entry_conditions must be 1 or more"));
    }
    for (name, list, min) in [
        ("sma_periods", &mut b.sma_periods, 2),
        ("ema_periods", &mut b.ema_periods, 2),
        ("bollinger_periods", &mut b.bollinger_periods, 2),
        ("donchian_periods", &mut b.donchian_periods, 1),
        ("rsi_periods", &mut b.rsi_periods, 1),
        ("stoch_periods", &mut b.stoch_periods, 1),
        ("roc_periods", &mut b.roc_periods, 1),
        ("macd_signals", &mut b.macd_signals, 2),
        ("atr_periods", &mut b.atr_periods, 1),
        ("volume_periods", &mut b.volume_periods, 2),
        ("level_atr_periods", &mut b.level_atr_periods, 1),
    ] {
        if let Some(bad) = list.iter().find(|p| !(min..=MAX_PERIOD).contains(p)) {
            return Err(Error::new(format!(
                "blocks.{name}: the period {bad} is not from {min} to {MAX_PERIOD}"
            )));
        }
        list.sort_unstable();
        list.dedup();
    }

    for [fast, slow] in &b.macd_periods {
        if *fast == 0 || fast >= slow || *slow > MAX_PERIOD {
            return Err(Error::new(format!(
                "blocks.macd_periods: [{fast}, {slow}] is not possible. The fast period must be 1 \
                 or more and less than the slow period, and the slow period {MAX_PERIOD} or less"
            )));
        }
    }
    b.macd_periods.sort_unstable();
    b.macd_periods.dedup();

    // A price cannot fall 100 %. Below the entry are the stop of a long and the target of a short.
    let top = |falls: bool| if falls { 100.0 } else { f64::INFINITY };
    let long_stop = top(b.direction != Direction::Short);
    let short_target = top(b.direction != Direction::Long);
    for (name, list, above, below) in [
        ("rsi_levels", &mut b.rsi_levels, 0.0, 100.0),
        ("stoch_levels", &mut b.stoch_levels, 0.0, 100.0),
        ("roc_levels", &mut b.roc_levels, -100.0, f64::INFINITY),
        (
            "bollinger_mults",
            &mut b.bollinger_mults,
            0.0,
            f64::INFINITY,
        ),
        ("stop_percents", &mut b.stop_percents, 0.0, long_stop),
        ("stop_atr_mults", &mut b.stop_atr_mults, 0.0, f64::INFINITY),
        ("target_percents", &mut b.target_percents, 0.0, short_target),
        (
            "target_atr_mults",
            &mut b.target_atr_mults,
            0.0,
            f64::INFINITY,
        ),
    ] {
        // Written so that NaN is bad.
        if let Some(bad) = list.iter().find(|v| !(**v > above && **v < below)) {
            let limit = if below.is_finite() {
                format!(" and less than {below}")
            } else {
                " and finite".into()
            };
            return Err(Error::new(format!(
                "blocks.{name}: {bad} can never be used. A value must be more than {above}{limit}"
            )));
        }
        list.iter_mut().for_each(|v| *v += 0.0); // -0 becomes 0
        list.sort_unstable_by(f64::total_cmp);
        list.dedup();
    }

    let mut prices = Vec::new();
    for name in &b.prices {
        let field = match name.as_str() {
            "open" => PriceField::Open,
            "high" => PriceField::High,
            "low" => PriceField::Low,
            "close" => PriceField::Close,
            _ => {
                return Err(Error::new(format!(
                    "blocks.prices: '{name}' is unknown. Use open, high, low or close"
                )))
            }
        };
        if !prices.contains(&field) {
            prices.push(field);
        }
    }
    Ok(prices)
}

/// The types that the settings permit. Each block in them has a partner, or it is an error.
fn families(b: &BlockSettings, prices: &[PriceField]) -> Result<Vec<Family>> {
    use Indicator::*;
    fn each(periods: &[u32], make: impl Fn(u32) -> Indicator) -> Vec<Operand> {
        let operand = |p: &u32| Operand::Indicator(make(*p));
        periods.iter().map(operand).collect()
    }
    let numbers = |list: &[f64]| list.iter().map(|v| Operand::Value(*v)).collect();

    let mut bollinger = Vec::new();
    for &period in &b.bollinger_periods {
        for &mult in &b.bollinger_mults {
            bollinger.push(Operand::Indicator(BollingerUpper { period, mult }));
            bollinger.push(Operand::Indicator(BollingerLower { period, mult }));
        }
    }
    let mut donchian = each(&b.donchian_periods, |period| DonchianHigh { period });
    donchian.extend(each(&b.donchian_periods, |period| DonchianLow { period }));
    let volume = if b.volume_periods.is_empty() {
        vec![]
    } else {
        vec![Operand::Price(PriceField::Volume)]
    };

    let candidates: [(Kind, Vec<Vec<Operand>>); 6] = [
        (
            Kind::Price,
            vec![
                prices.iter().map(|f| Operand::Price(*f)).collect(),
                each(&b.sma_periods, |period| Sma { period }),
                each(&b.ema_periods, |period| Ema { period }),
                bollinger,
                donchian,
            ],
        ),
        (
            Kind::Rsi,
            vec![
                each(&b.rsi_periods, |period| Rsi { period }),
                numbers(&b.rsi_levels),
            ],
        ),
        (
            Kind::Stoch,
            vec![
                each(&b.stoch_periods, |period| StochK { period }),
                numbers(&b.stoch_levels),
            ],
        ),
        (
            Kind::Roc,
            vec![
                each(&b.roc_periods, |period| Roc { period }),
                numbers(&b.roc_levels),
            ],
        ),
        (
            Kind::Atr,
            vec![each(&b.atr_periods, |period| Atr { period })],
        ),
        (
            Kind::Volume,
            vec![
                volume,
                each(&b.volume_periods, |period| VolumeSma { period }),
            ],
        ),
    ];

    let mut families = Vec::new();
    for (kind, mut blocks) in candidates {
        blocks.retain(|block| !block.is_empty());
        let mut first = None;
        // Numbers alone are the levels of a block that is off.
        for a in blocks.iter().flatten().filter(|a| self::kind(a).is_some()) {
            let partner = blocks
                .iter()
                .flatten()
                .find(|b| !operators(a, b).is_empty());
            let Some(partner) = partner else {
                return Err(Error::new(format!(
                    "blocks: {} can never be used, because no other block or number in the \
                     settings can be compared with it. Remove it or add a partner",
                    operand_text(a)
                )));
            };
            first.get_or_insert((*a, *partner));
        }
        if let Some(first) = first {
            families.push(Family {
                kind,
                blocks,
                first,
            });
        }
    }
    if let Some(&[fast, slow]) = b.macd_periods.first() {
        let line = Operand::Indicator(MacdLine { fast, slow });
        families.push(Family {
            kind: Kind::Macd,
            blocks: vec![],
            first: (line, Operand::Value(0.0)),
        });
    }
    Ok(families)
}
