//! SPEC sections 2, 3 and 4. The rules about impossible comparisons are checked with the engine
//! on real price histories, not with the mathematics that the code uses.
use fvbe_engine::{
    data::synthetic, run_batch, Config, Control, Indicator, Level, Op, Operand, PriceField, Rule,
    SideRules,
};
use std::collections::{BTreeMap, BTreeSet};
use tquimera::blocks::Catalogue;
use tquimera::formula::{canonical, conditions, formula, id};
use tquimera::operators::{crossover, mutate, random};
use tquimera::rng::Rng;
use tquimera::settings::{BlockSettings, Direction};
use tquimera::{Candles, Strategy};
use Indicator::*;
use Op::*;
use PriceField::*;

const OPS: [Op; 4] = [Above, Below, CrossesAbove, CrossesBelow];

fn ind(indicator: Indicator) -> Operand {
    Operand::Indicator(indicator)
}

fn upper(period: u32, mult: f64) -> Operand {
    ind(BollingerUpper { period, mult })
}

fn lower(period: u32, mult: f64) -> Operand {
    ind(BollingerLower { period, mult })
}

fn sma(period: u32) -> Operand {
    ind(Sma { period })
}

fn high(period: u32) -> Operand {
    ind(DonchianHigh { period })
}

fn low(period: u32) -> Operand {
    ind(DonchianLow { period })
}

fn rsi(op: Op, v: f64) -> Rule {
    Rule::Is(ind(Rsi { period: 14 }), op, Operand::Value(v))
}

fn close(op: Op, b: Operand) -> Rule {
    Rule::Is(Operand::Price(Close), op, b)
}

fn side(entry: Rule) -> SideRules {
    SideRules {
        entry,
        exit: None,
        // The low of the entry candle always touches it (margin of the engine: 1e-9), so each
        // trade ends in its first candle and no signal is lost: trades = signals.
        stop: Some(Level::Percent { value: 1e-8 }),
        target: None,
    }
}

fn long(entry: Rule) -> Strategy {
    Strategy {
        name: "test".into(),
        long: Some(side(entry)),
        short: None,
    }
}

fn catalogue(change: impl Fn(&mut BlockSettings)) -> Catalogue {
    let mut blocks = BlockSettings::default();
    change(&mut blocks);
    Catalogue::new(&blocks, true).unwrap()
}

/// Number of candles with a signal, for each rule, on each history.
fn signals(rules: &[Rule], histories: &[Candles]) -> Vec<Vec<u32>> {
    let strategies: Vec<_> = rules.iter().cloned().map(long).collect();
    let mut out = vec![vec![]; rules.len()];
    for candles in histories {
        let control = Control::default();
        let metrics = run_batch(candles, &strategies, &Config::default(), &control).unwrap();
        for (out, m) in out.iter_mut().zip(metrics) {
            out.push(m.trades);
        }
    }
    out
}

/// Candles from closes. `wick` is the part of the price above and below the body.
fn candles(closes: &[f64], wick: f64) -> Candles {
    let n = closes.len();
    // Each fifth candle opens with a gap; without wicks each candle is one single price.
    let open: Vec<_> = (0..n)
        .map(|i| {
            if wick == 0.0 || i == 0 || i % 5 == 0 {
                closes[i]
            } else {
                closes[i - 1]
            }
        })
        .collect();
    let high = (0..n).map(|i| open[i].max(closes[i]) * (1.0 + wick));
    let low = (0..n).map(|i| open[i].min(closes[i]) * (1.0 - wick));
    Candles::new(
        (0..n as i64).map(|i| i * 3_600_000).collect(),
        open.clone(),
        high.collect(),
        low.collect(),
        closes.to_vec(),
        (0..n).map(|i| 100.0 + (i * 7919 % 101) as f64).collect(),
    )
    .unwrap()
}

fn random_walk(seed: u64, step: f64, n: usize) -> Vec<f64> {
    let mut rng = Rng::stream(seed, &[]);
    let mut x = 100.0f64;
    (0..n)
        .map(|_| {
            // The pull keeps the price in a range. A clamp would make flat prices.
            x *= 1.0 + step * (rng.f64() - 0.5 + 0.1 * (100.0 - x) / (100.0 + x));
            x
        })
        .collect()
}

/// Histories with no two equal closes in a row and no candle without a range: the order of two
/// blocks is then strict.
fn moving() -> Vec<Candles> {
    let trend = |up: bool| {
        let walk = random_walk(7, 0.002, 6_000);
        let slope = |i: usize| 1.0 + 0.004 * (i % 1500) as f64;
        let factor = |i| if up { slope(i) } else { 1.0 / slope(i) };
        let closes: Vec<_> = walk
            .iter()
            .enumerate()
            .map(|(i, x)| x * factor(i))
            .collect();
        candles(&closes, 0.001)
    };
    let zigzag: Vec<_> = (0..3_000)
        .map(|i| 100.0 + if i % 2 == 0 { 1.0 } else { -1.0 } + 5.0 * (i as f64 / 40.0).sin())
        .collect();
    vec![
        candles(&random_walk(1, 0.01, 20_000), 0.002),
        candles(&random_walk(2, 0.08, 20_000), 0.0005),
        trend(true),
        trend(false),
        candles(&zigzag, 0.0005),
    ]
}

/// Flat prices, then the shape that puts one window as far as possible from a longer one: `p`
/// closes with mean `d` and deviation `x * |d|` (the best case in the proof of `window_above`),
/// then flat again. Gaps and flat pieces come for free.
fn shapes(periods: &[u32], mults: &[f64]) -> Vec<Candles> {
    let mut closes = vec![1000.0; 600];
    for &p in periods {
        for &x in mults.iter().chain(&[0.0]) {
            for d in [1.0, -1.0] {
                let far = x * (p as f64 / 2.0).sqrt();
                let shape = |i| match i {
                    0 => far,
                    1 => -far,
                    _ => 0.0,
                };
                closes.extend((0..p).map(|i| 1000.0 + d + shape(i)));
                closes.extend([1000.0; 250]);
            }
        }
    }
    vec![candles(&closes, 0.0)]
}

fn synthetic_data() -> Vec<Candles> {
    (1..=3).map(|seed| synthetic(20_000, seed)).collect()
}

/// All the operands of the settings, and the numbers of each type.
fn operands(b: &BlockSettings) -> Vec<Operand> {
    let mut out: Vec<_> = [Open, High, Low, Close, Volume].map(Operand::Price).into();
    let mut add = |periods: &[u32], make: fn(u32) -> Indicator| {
        out.extend(periods.iter().map(|p| ind(make(*p))));
    };
    add(&b.sma_periods, |period| Sma { period });
    add(&b.ema_periods, |period| Ema { period });
    add(&b.rsi_periods, |period| Rsi { period });
    add(&b.stoch_periods, |period| StochK { period });
    add(&b.roc_periods, |period| Roc { period });
    add(&b.atr_periods, |period| Atr { period });
    add(&b.volume_periods, |period| VolumeSma { period });
    add(&b.donchian_periods, |period| DonchianHigh { period });
    add(&b.donchian_periods, |period| DonchianLow { period });
    for &p in &b.bollinger_periods {
        out.extend(
            b.bollinger_mults
                .iter()
                .flat_map(|m| [upper(p, *m), lower(p, *m)]),
        );
    }
    for &[fast, slow] in &b.macd_periods {
        out.push(ind(MacdLine { fast, slow }));
        let signal = |s: &u32| {
            ind(MacdSignal {
                fast,
                slow,
                signal: *s,
            })
        };
        out.extend(b.macd_signals.iter().map(signal));
    }
    let numbers: BTreeSet<_> = [&b.rsi_levels, &b.stoch_levels, &b.roc_levels]
        .into_iter()
        .flatten()
        .map(|v| (v * 10.0) as i64)
        .collect();
    out.extend(numbers.iter().map(|v| Operand::Value(*v as f64 / 10.0)));
    out
}

/// Operators that `check` permits for each pair, in one of its two forms.
fn permitted(catalogue: &Catalogue, all: &[Operand]) -> Vec<(Operand, Operand, Vec<Op>)> {
    let mut out = Vec::new();
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            let ok = |a, op, b| catalogue.check(&long(Rule::Is(a, op, b))).is_ok();
            let ops: Vec<_> = OPS.into_iter().filter(|op| ok(*a, *op, *b)).collect();
            // The mirrored form gives the same answer.
            for (op, mirror) in OPS.iter().zip([Below, Above, CrossesBelow, CrossesAbove]) {
                assert_eq!(ops.contains(op), ok(*b, mirror, *a), "{a:?} {op:?} {b:?}");
            }
            out.push((*a, *b, ops));
        }
    }
    out
}

fn is_price(o: &Operand) -> bool {
    match o {
        Operand::Price(f) => *f != Volume,
        Operand::Value(_) => false,
        Operand::Indicator(i) => matches!(
            i,
            Sma { .. }
                | Ema { .. }
                | BollingerUpper { .. }
                | BollingerLower { .. }
                | DonchianHigh { .. }
                | DonchianLow { .. }
        ),
    }
}

fn is_field(o: &Operand) -> bool {
    matches!(o, Operand::Price(_))
}

/// Each permitted comparison is true on some candle and false on another one, and each price
/// pair that is rejected has a fixed order. Returns the number of permitted and rejected pairs.
fn brute_force(settings: &BlockSettings, histories: &[Candles]) -> (usize, usize) {
    let catalogue = Catalogue::new(settings, true).unwrap();
    let pairs = permitted(&catalogue, &operands(settings));

    let good: Vec<_> = pairs
        .iter()
        .flat_map(|(a, b, ops)| ops.iter().map(|op| Rule::Is(*a, *op, *b)))
        .collect();
    // A cross that is true is also a proof that `above` or `below` was false one candle before.
    let counts = signals(&good, histories);
    let silent = |on: std::ops::Range<usize>| -> Vec<_> {
        let is_silent = |counts: &Vec<u32>| counts[on.clone()].iter().all(|n| *n == 0);
        let silent = good.iter().zip(&counts).filter(|(_, c)| is_silent(c));
        silent.map(|(r, _)| formula(&long(r.clone()))).collect()
    };
    let never = silent(0..histories.len());
    assert!(never.is_empty(), "permitted but never true: {never:#?}");
    // Possible, but not on 60,000 candles of an ordinary market. For information.
    for text in silent(0..3).iter().filter(|t| !t.contains("crosses")) {
        println!("rare: {text}");
    }

    let rejected: Vec<_> = pairs
        .iter()
        .filter(|(a, b, ops)| ops.len() < 4 && is_price(a) && is_price(b))
        .collect();
    let rule = |op| move |(a, b, _): &&(Operand, Operand, Vec<Op>)| Rule::Is(*a, op, *b);
    let count = |op, histories: &[Candles]| {
        signals(
            &rejected.iter().map(rule(op)).collect::<Vec<_>>(),
            histories,
        )
    };
    let (above, below) = (count(Above, histories), count(Below, histories));
    let (up, down) = (
        count(CrossesAbove, &moving()),
        count(CrossesBelow, &moving()),
    );
    let sum = |x: &Vec<u32>| x.iter().sum::<u32>();
    for (i, (a, b, ops)) in rejected.iter().enumerate() {
        let one_side = sum(&above[i]) == 0 || sum(&below[i]) == 0;
        assert!(one_side, "rejected, but both orders exist: {a:?} {b:?}");
        if ops.is_empty() && !(is_field(a) && is_field(b)) {
            // No cross: the possible order is true on all the candles, so it says nothing.
            assert_eq!(
                sum(&up[i]) + sum(&down[i]),
                0,
                "not always true: {a:?} {b:?}"
            );
        }
    }
    (
        pairs.iter().filter(|p| !p.2.is_empty()).count(),
        rejected.len(),
    )
}

#[test]
fn trades_count_the_signals() {
    let always = close(Above, sma(2));
    let never_above = close(Below, sma(2));
    let data = moving();
    let counts = signals(&[always, never_above], &data[..1]);
    // Every candle but the first (no SMA) and the last (no next open). No two closes are equal.
    assert_eq!(counts[0][0] + counts[1][0], 20_000 - 2);
}

#[test]
fn default_lists_have_no_impossible_and_no_certain_comparison() {
    let settings = BlockSettings::default();
    let mut histories = [synthetic_data(), moving()].concat();
    histories.extend(shapes(
        &[5, 10, 20, 30, 50, 100, 200],
        &settings.bollinger_mults,
    ));
    let (good, bad) = brute_force(&settings, &histories);
    println!("{good} permitted pairs, {bad} price pairs with fixed operators");
    assert!(good > 1_000 && bad > 200);
}

#[test]
fn short_periods_and_other_mults_have_no_impossible_comparison() {
    let periods = vec![2, 3, 4, 5, 7, 12];
    let settings = BlockSettings {
        sma_periods: periods.clone(),
        ema_periods: periods.clone(),
        bollinger_periods: periods.clone(),
        bollinger_mults: vec![0.3, 0.7, 1.2, 1.8, 3.1],
        donchian_periods: vec![1, 2, 3, 5, 8],
        rsi_periods: vec![1, 2, 3],
        stoch_periods: vec![1, 2, 3],
        roc_periods: vec![1, 2, 3],
        macd_periods: vec![[1, 2], [2, 3]],
        macd_signals: vec![2, 3],
        atr_periods: vec![1, 2, 3],
        volume_periods: vec![2, 3],
        ..Default::default()
    };
    let mut histories = [synthetic_data(), moving()].concat();
    histories.extend(shapes(
        &[1, 2, 3, 4, 5, 7, 8, 12],
        &settings.bollinger_mults,
    ));
    brute_force(&settings, &histories);
}

#[test]
fn the_limits_of_the_fixed_orders() {
    let c = catalogue(|_| {});
    let field = Operand::Price;
    let usable = |a, b| {
        let ok = |op: &Op| c.check(&long(Rule::Is(a, *op, b))).is_ok();
        OPS.into_iter().filter(ok).collect::<Vec<_>>()
    };
    let all = OPS.to_vec();
    for (a, b, expected) in [
        (field(Open), field(Close), all.clone()),
        (field(High), field(Close), vec![]),
        (field(Low), field(Open), vec![]),
        (high(10), low(50), vec![]),
        (high(10), high(20), vec![Below, CrossesBelow]),
        (low(10), low(20), vec![Above, CrossesAbove]),
        // sqrt(10 - 1) = 3
        (field(Close), upper(10, 2.99), all.clone()),
        (field(Close), upper(10, 3.0), vec![]),
        (field(Close), lower(3, 2f64.sqrt()), vec![]),
        // The low is not above the close, but it can be below everything.
        (field(Low), upper(10, 3.0), vec![]),
        (field(Low), lower(10, 3.0), all.clone()),
        (field(High), lower(10, 3.0), vec![]),
        (field(High), upper(10, 3.0), all.clone()),
        (field(Open), upper(10, 3.0), all.clone()),
        // sqrt(20 / 10 - 1) = 1
        (sma(10), upper(20, 1.0), vec![]),
        (sma(10), upper(20, 0.99), all.clone()),
        (sma(20), upper(10, 9.0), all.clone()),
        (sma(20), upper(20, 1.0), vec![]),
        // 30 (2^2 + 1) = 150 > 20 (2.5^2 + 1) = 145
        (upper(20, 2.0), upper(30, 2.5), all.clone()),
        (upper(20, 1.9), upper(30, 2.5), vec![]),
        (upper(20, 2.0), upper(20, 2.5), vec![]),
        (upper(20, 2.0), lower(20, 2.0), vec![]),
        // 10 of the 50 closes are above the low: sqrt(50 / 10 - 1) = 2
        (upper(50, 1.99), low(10), all.clone()),
        (upper(50, 2.0), low(10), vec![]),
        (lower(50, 2.0), high(10), vec![]),
        (lower(50, 2.0), low(10), all.clone()),
        (sma(50), low(10), all.clone()),
        (ind(Ema { period: 10 }), upper(20, 3.0), all.clone()),
        // Types
        (sma(20), Operand::Value(100.0), vec![]),
        (sma(20), ind(Rsi { period: 14 }), vec![]),
        (sma(1), field(Open), vec![]),
        (field(Volume), ind(VolumeSma { period: 1 }), vec![]),
        (field(Volume), field(Close), vec![]),
        (ind(Rsi { period: 14 }), Operand::Value(100.0), vec![]),
        (ind(StochK { period: 14 }), Operand::Value(0.0), vec![]),
        (ind(Roc { period: 14 }), Operand::Value(-100.0), vec![]),
        (ind(Roc { period: 14 }), Operand::Value(150.0), all.clone()),
        (ind(Atr { period: 14 }), Operand::Value(1.0), vec![]),
        (Operand::Value(1.0), Operand::Value(2.0), vec![]),
    ] {
        assert_eq!(usable(a, b), expected, "{a:?} {b:?}");
    }
    let line = ind(MacdLine { fast: 12, slow: 26 });
    let signal = |fast, signal| {
        ind(MacdSignal {
            fast,
            slow: 26,
            signal,
        })
    };
    assert_eq!(usable(line, signal(12, 9)), all);
    assert_eq!(usable(line, Operand::Value(0.0)), all);
    assert_eq!(usable(line, Operand::Value(1.0)), []);
    assert_eq!(usable(line, signal(12, 1)), []);
    assert_eq!(usable(line, signal(13, 9)), []);
    assert_eq!(usable(signal(12, 9), Operand::Value(0.0)), []);
    for a in operands(&BlockSettings::default()) {
        assert_eq!(usable(a, a), [], "{a:?}");
    }
}

#[test]
fn groups_make_sense() {
    let c = catalogue(|_| {});
    let any = |rules: &[Rule]| Rule::Any(rules.to_vec());
    let all = |rules: &[Rule]| Rule::All(rules.to_vec());
    let field = |f, op, b| Rule::Is(Operand::Price(f), op, b);
    let mirrored = Rule::Is(sma(20), Below, Operand::Price(Close));
    let (a, b, d) = (rsi(Above, 60.0), rsi(Below, 60.0), close(Above, sma(50)));
    let bad = [
        all(&[rsi(Above, 70.0), rsi(Below, 30.0)]),
        all(&[rsi(Above, 70.0), rsi(Below, 70.0)]),
        all(&[rsi(CrossesAbove, 70.0), rsi(Below, 70.0)]),
        all(&[rsi(CrossesAbove, 30.0), rsi(CrossesBelow, 70.0)]),
        all(&[close(Above, sma(20)), mirrored.clone()]),
        any(&[close(Above, sma(20)), mirrored.clone()]),
        all(&[close(Below, sma(20)), mirrored]),
        // The upper band is never below its average.
        all(&[close(Above, upper(20, 2.0)), close(Below, sma(20))]),
        // The high is never below the close.
        all(&[close(Above, high(10)), field(High, Below, high(10))]),
        any(&[close(Below, high(10)), field(High, Above, high(10))]),
        any(&[rsi(Above, 30.0), rsi(Below, 70.0)]),
        any(&[rsi(Above, 60.0), rsi(Below, 60.0)]),
        // A comparison of the outer group decides one of the inner group.
        all(&[a.clone(), any(&[b.clone(), d.clone()])]),
        any(&[a.clone(), all(&[b.clone(), d.clone()])]),
        all(&[a.clone(), any(&[a.clone(), d.clone()])]),
        all(&[any(&[a.clone(), d.clone()]), any(&[d.clone(), a.clone()])]),
        // Shape
        all(&[a.clone(), all(&[b.clone(), d.clone()])]),
        all(std::slice::from_ref(&a)),
        all(&[]),
        all(&[
            a.clone(),
            any(&[d.clone(), all(&[rsi(Above, 20.0), rsi(Below, 90.0)])]),
        ]),
        all(&[
            a.clone(),
            d.clone(),
            close(Above, sma(20)),
            close(Above, sma(100)),
        ]),
    ];
    for rule in bad {
        assert!(c.check(&long(rule.clone())).is_err(), "{rule:?}");
    }
    let good = [
        all(&[rsi(Above, 30.0), rsi(Below, 70.0)]),
        any(&[rsi(Above, 70.0), rsi(Below, 30.0)]),
        any(&[rsi(CrossesAbove, 60.0), rsi(CrossesBelow, 60.0)]),
        any(&[rsi(CrossesAbove, 30.0), rsi(Below, 70.0)]),
        all(&[rsi(CrossesAbove, 30.0), rsi(Below, 70.0)]),
        all(&[close(Above, sma(20)), close(Below, sma(50))]),
        all(&[close(Above, high(10)), close(Below, high(20))]),
        all(&[a.clone(), any(&[d.clone(), rsi(Above, 90.0)])]),
        all(&[a.clone(), all(&[rsi(Below, 90.0), d.clone()])]),
    ];
    for rule in good {
        c.check(&long(rule)).unwrap();
    }
    // Two inner groups can share a comparison and its opposite.
    let choice = all(&[any(&[a, d]), any(&[b, close(Above, sma(20))])]);
    assert!(
        c.check(&long(choice.clone())).is_err(),
        "over the limit of 3"
    );
    catalogue(|b| b.max_entry_conditions = 4)
        .check(&long(choice))
        .unwrap();
}

/// Random pairs in a group: what `check` calls a contradiction never happens on the data.
#[test]
fn contradictions_are_real() {
    let blocks = |b: &mut BlockSettings| {
        // Few values, so that many pairs touch the same operands.
        b.max_entry_conditions = 1;
        b.sma_periods = vec![10, 20];
        b.ema_periods = vec![10];
        b.bollinger_periods = vec![10, 20];
        b.donchian_periods = vec![10, 20];
        b.rsi_periods = vec![14];
        b.stoch_periods = vec![14];
        b.rsi_levels = vec![30.0, 50.0, 70.0];
        b.stoch_levels = vec![30.0, 50.0, 70.0];
    };
    let single = catalogue(blocks);
    let pair = catalogue(|b| {
        blocks(b);
        b.max_entry_conditions = 2;
    });
    let mut rng = Rng::stream(5, &[]);
    let (mut never, mut opposite, mut good) = (Vec::new(), Vec::new(), 0);
    for _ in 0..60_000 {
        let entry = |rng: &mut Rng| random(&single, rng).long.unwrap().entry;
        let (a, b) = (entry(&mut rng), entry(&mut rng));
        if a == b {
            continue;
        }
        let both = Rule::All(vec![a.clone(), b.clone()]);
        if pair.check(&long(both.clone())).is_ok() {
            good += 1;
        } else {
            never.push(both);
        }
        if pair
            .check(&long(Rule::Any(vec![a.clone(), b.clone()])))
            .is_err()
        {
            // `a or b` is certain if `not a and not b` is impossible. "Not above" is "below"
            // when no two values are equal.
            let not = |r| match r {
                Rule::Is(a, Above, b) => Rule::Is(a, Below, b),
                Rule::Is(a, Below, b) => Rule::Is(a, Above, b),
                _ => panic!("a cross is never certain: {r:?}"),
            };
            opposite.push(Rule::All(vec![not(a), not(b)]));
        }
    }
    println!(
        "{good} good, {} contradict, {} certain",
        never.len(),
        opposite.len()
    );
    assert!(never.len() > 500 && opposite.len() > 100 && good > 20_000);
    let histories = [
        synthetic_data(),
        moving(),
        shapes(&[10, 20], &[1.5, 2.0, 2.5]),
    ]
    .concat();
    for rules in [never, opposite] {
        for (rule, counts) in rules.iter().zip(signals(&rules, &histories)) {
            assert!(
                counts.iter().all(|n| *n == 0),
                "{}",
                formula(&long(rule.clone()))
            );
        }
    }
}

fn depth(rule: &Rule) -> usize {
    match rule {
        Rule::All(rules) | Rule::Any(rules) => 1 + rules.iter().map(depth).max().unwrap(),
        Rule::Is(..) => 0,
    }
}

/// Checks a generated strategy without the code of `Catalogue`, where that is simple.
fn check(c: &Catalogue, b: &BlockSettings, s: &Strategy) {
    c.check(s).unwrap_or_else(|e| panic!("{e}: {}", formula(s)));
    s.validate().unwrap();
    assert_eq!(s.name, id(s));
    assert_eq!(s.long.is_some(), b.direction != Direction::Short);
    assert_eq!(s.short.is_some(), b.direction != Direction::Long);
    let mut total = 0;
    for side in [&s.long, &s.short].into_iter().flatten() {
        let one = |rule: &Rule| conditions(&long(rule.clone()));
        let (entry, exit) = (one(&side.entry), side.exit.as_ref().map_or(0, one));
        assert!((1..=b.max_entry_conditions).contains(&entry));
        assert!(exit <= b.max_exit_conditions);
        assert!(depth(&side.entry) <= 2 && side.stop.is_some());
        total += entry + exit;
    }
    assert_eq!(conditions(s), total);
}

fn visit(rule: &Rule, seen: &mut BTreeMap<String, usize>) {
    let mut add = |name: String| *seen.entry(name).or_default() += 1;
    match rule {
        Rule::All(rules) | Rule::Any(rules) => {
            let kind = if matches!(rule, Rule::All(_)) {
                "all"
            } else {
                "any"
            };
            add(format!("{kind} depth {}", depth(rule)));
            rules.iter().for_each(|r| visit(r, seen));
        }
        Rule::Is(a, op, b) => {
            add(format!("{op:?}"));
            for o in [a, b] {
                add(match o {
                    Operand::Value(_) => "number".into(),
                    Operand::Price(f) => format!("{f:?}"),
                    // Name and values: each value of each list must appear.
                    Operand::Indicator(i) => format!("{i:?}"),
                });
            }
        }
    }
}

/// Runs a small evolution with no score: each new strategy can be the parent of later ones.
/// Returns the share of the mutations and of the crossovers that changed the id.
fn evolve(b: &BlockSettings, count: usize, seen: &mut BTreeMap<String, usize>) -> (f64, f64) {
    let c = Catalogue::new(b, true).unwrap();
    let mut pool: Vec<_> = (0..200)
        .map(|i| random(&c, &mut Rng::stream(1, &[i])))
        .collect();
    let (mut mutated, mut changed, mut crossed, mut new) = (0, 0, 0, 0);
    for i in 0..count {
        let mut rng = Rng::stream(2, &[i as u64]);
        let slot = rng.below(pool.len());
        let (x, y) = (&pool[slot], &pool[rng.below(pool.len())]);
        let child = match i % 10 {
            0 => random(&c, &mut rng),
            1..=4 => {
                let child = crossover(&c, x, y, &mut rng);
                crossed += 1;
                new += (child.name != x.name && child.name != y.name) as usize;
                child
            }
            _ => {
                let child = mutate(&c, x, &mut rng);
                mutated += 1;
                changed += (child.name != x.name) as usize;
                child
            }
        };
        check(&c, b, &child);
        for side in [&child.long, &child.short].into_iter().flatten() {
            visit(&side.entry, seen);
            side.exit.iter().for_each(|r| visit(r, seen));
            for (name, level) in [("stop", side.stop), ("target", side.target)] {
                *seen.entry(format!("{name} {level:?}")).or_default() += 1;
            }
        }
        pool[slot] = child;
    }
    let share = |part, all| part as f64 / all as f64;
    (share(changed, mutated), share(new, crossed))
}

#[test]
fn a_hundred_thousand_strategies_are_valid() {
    let b = BlockSettings::default();
    let mut seen = BTreeMap::new();
    let (mutation, cross) = evolve(&b, 100_000, &mut seen);
    println!("new id: mutation {mutation:.5}, crossover {cross:.5}");
    assert!(mutation > 0.999, "{mutation}");
    assert!(cross > 0.95, "{cross}");

    // Each block with each of its values, each operator, each group and each level.
    let mut expected: Vec<_> = operands(&b)
        .iter()
        .filter_map(|o| match o {
            Operand::Indicator(i) => Some(format!("{i:?}")),
            Operand::Price(f) => Some(format!("{f:?}")),
            Operand::Value(_) => None,
        })
        .collect();
    expected.extend(OPS.iter().map(|op| format!("{op:?}")));
    expected.extend(
        [
            "number",
            "all depth 1",
            "any depth 1",
            "all depth 2",
            "any depth 2",
        ]
        .map(String::from),
    );
    expected.push("target None".into());
    for (name, percents, mults) in [
        ("stop", &b.stop_percents, &b.stop_atr_mults),
        ("target", &b.target_percents, &b.target_atr_mults),
    ] {
        let mut level = |level: Level| expected.push(format!("{name} {:?}", Some(level)));
        percents
            .iter()
            .for_each(|value| level(Level::Percent { value: *value }));
        for &period in &b.level_atr_periods {
            mults.iter().for_each(|mult| {
                level(Level::Atr {
                    period,
                    mult: *mult,
                })
            });
        }
    }
    for name in expected {
        let n = seen.get(&name).copied().unwrap_or(0);
        assert!(n >= 20, "{name} appears {n} times");
    }
}

/// Everything off but the RSI.
fn only_rsi(b: &mut BlockSettings) {
    b.prices.clear();
    for list in [
        &mut b.sma_periods,
        &mut b.ema_periods,
        &mut b.bollinger_periods,
        &mut b.donchian_periods,
        &mut b.stoch_periods,
        &mut b.roc_periods,
        &mut b.atr_periods,
        &mut b.volume_periods,
    ] {
        list.clear();
    }
    b.macd_periods.clear();
}

#[test]
fn narrow_settings_work() {
    type Change = fn(&mut BlockSettings);
    let cases: [(&str, Change); 9] = [
        ("only RSI", only_rsi),
        ("long only", |b| b.direction = Direction::Long),
        ("short only", |b| b.direction = Direction::Short),
        ("one condition", |b| b.max_entry_conditions = 1),
        ("no exit", |b| b.max_exit_conditions = 0),
        ("no targets", |b| {
            b.target_percents.clear();
            b.target_atr_mults.clear();
        }),
        ("many conditions", |b| {
            b.max_entry_conditions = 8;
            b.max_exit_conditions = 4;
        }),
        ("only MACD", |b| {
            only_rsi(b);
            b.rsi_periods.clear();
            b.macd_periods = vec![[12, 26]];
        }),
        ("almost nothing", |b| {
            only_rsi(b);
            b.rsi_periods = vec![14];
            b.rsi_levels = vec![50.0];
            b.max_exit_conditions = 0;
            b.stop_atr_mults.clear();
            b.stop_percents = vec![1.0];
            b.target_percents.clear();
            b.target_atr_mults.clear();
        }),
    ];
    for (name, change) in cases {
        let mut b = BlockSettings::default();
        change(&mut b);
        let mut seen = BTreeMap::new();
        let (mutation, cross) = evolve(&b, 20_000, &mut seen);
        let c = Catalogue::new(&b, true).unwrap();
        let mean = (0..2_000)
            .map(|i| conditions(&random(&c, &mut Rng::stream(6, &[i]))))
            .sum::<usize>();
        println!(
            "{name}: {} conditions per random strategy",
            mean as f64 / 2_000.0
        );
        println!("{name}: new id: mutation {mutation:.4}, crossover {cross:.4}");
        assert!(mutation > 0.99, "{name}: {mutation}");
        let has = |text: &str| seen.keys().any(|k| k.starts_with(text));
        assert!(has("Rsi") || name == "only MACD");
        assert_eq!(
            has("Sma"),
            !["only RSI", "only MACD", "almost nothing"].contains(&name)
        );
        assert_eq!(
            has("target Some"),
            !["no targets", "almost nothing"].contains(&name)
        );
    }
}

#[test]
fn the_same_stream_gives_the_same_strategy() {
    let c = catalogue(|_| {});
    let make = |i| {
        let mut rng = Rng::stream(3, &[i]);
        let (a, b) = (random(&c, &mut rng), random(&c, &mut rng));
        let child = crossover(&c, &a, &b, &mut rng);
        [mutate(&c, &child, &mut rng), child, a, b]
    };
    let ids: BTreeSet<_> = (0..500).flat_map(make).map(|s| s.name).collect();
    assert!(ids.len() > 1_950, "{}", ids.len());
    for i in 0..500 {
        assert_eq!(make(i), make(i));
    }
    let first = random(&c, &mut Rng::stream(1, &[]));
    assert_eq!(canonical(&first).long, first.long);
}

#[test]
fn a_strategy_of_the_user_keeps_its_own_values() {
    let c = catalogue(|_| {});
    let user = long(Rule::All(vec![
        close(Above, sma(37)),
        rsi(Below, 61.5),
        close(Below, upper(33, 2.2)),
    ]));
    // One side with direction `both`, and values that are not in the lists.
    c.check(&user).unwrap();
    for i in 0..5_000 {
        let mut rng = Rng::stream(9, &[i]);
        let mutant = mutate(&c, &user, &mut rng);
        c.check(&mutant).unwrap();
        assert!(mutant.long.is_some() && mutant.name != id(&user));
        let other = random(&c, &mut rng);
        c.check(&crossover(&c, &user, &other, &mut rng)).unwrap();
        c.check(&crossover(&c, &other, &user, &mut rng)).unwrap();
    }
}

#[test]
fn check_reads_the_settings() {
    let fails = |c: &Catalogue, s: &Strategy, text: &str| {
        let error = c.check(s).unwrap_err().to_string();
        assert!(error.contains(text), "{error}");
    };
    let entry = || close(Above, sma(20));
    let both = Strategy {
        short: Some(side(close(Below, sma(20)))),
        ..long(entry())
    };
    let c = catalogue(|_| {});
    c.check(&both).unwrap();
    fails(
        &catalogue(|b| b.direction = Direction::Long),
        &both,
        "short side: the direction",
    );
    fails(
        &catalogue(|b| b.direction = Direction::Short),
        &both,
        "long side: the direction",
    );
    fails(
        &catalogue(|b| b.sma_periods.clear()),
        &both,
        "SMA(20) is off",
    );
    fails(
        &catalogue(|b| b.prices.retain(|p| p != "close")),
        &both,
        "Close is off",
    );
    fails(
        &catalogue(|b| b.stop_percents.clear()),
        &both,
        "this type of stop is off",
    );
    fails(
        &catalogue(|b| b.rsi_levels.clear()),
        &long(rsi(Above, 50.0)),
        "numbers are off",
    );

    let change = |f: fn(&mut SideRules)| {
        let mut s = long(entry());
        f(s.long.as_mut().unwrap());
        s
    };
    let no_stop = change(|s| s.target = s.stop.take());
    fails(&c, &no_stop, "no stop");
    let exit = change(|s| s.exit = Some(rsi(Above, 70.0)));
    c.check(&exit).unwrap();
    fails(
        &catalogue(|b| b.max_exit_conditions = 0),
        &exit,
        "exit: the number of conditions is 1",
    );
    let same = Strategy {
        short: Some(side(Rule::Is(sma(20), Below, Operand::Price(Close)))),
        ..long(entry())
    };
    fails(&c, &same, "never trades");
    let volume = Rule::Is(Operand::Price(Volume), Above, ind(VolumeSma { period: 20 }));
    c.check(&long(volume.clone())).unwrap();
    let no_volume = Catalogue::new(&BlockSettings::default(), false).unwrap();
    fails(&no_volume, &long(volume), "Volume is off");
}

#[test]
fn a_bad_block_list_gives_a_clear_error() {
    type Change = fn(&mut BlockSettings);
    let cases: [(Change, &str); 21] = [
        (
            |b| b.prices.push("typical".into()),
            "blocks.prices: 'typical' is unknown",
        ),
        (
            |b| b.sma_periods.push(0),
            "blocks.sma_periods: the period 0",
        ),
        (
            |b| b.ema_periods.push(1),
            "blocks.ema_periods: the period 1",
        ),
        (
            |b| b.roc_periods.push(10_001),
            "blocks.roc_periods: the period 10001",
        ),
        (
            |b| b.macd_signals.push(1),
            "blocks.macd_signals: the period 1",
        ),
        (
            |b| b.level_atr_periods.push(0),
            "blocks.level_atr_periods: the period 0",
        ),
        (
            |b| b.macd_periods.push([26, 26]),
            "blocks.macd_periods: [26, 26]",
        ),
        (
            |b| b.macd_periods.push([0, 26]),
            "blocks.macd_periods: [0, 26]",
        ),
        (|b| b.rsi_levels.push(100.0), "blocks.rsi_levels: 100"),
        (|b| b.stoch_levels.push(0.0), "blocks.stoch_levels: 0"),
        (|b| b.roc_levels.push(-100.0), "blocks.roc_levels: -100"),
        (
            |b| b.bollinger_mults.push(f64::NAN),
            "blocks.bollinger_mults: NaN",
        ),
        (
            |b| b.stop_atr_mults.push(f64::INFINITY),
            "blocks.stop_atr_mults: inf",
        ),
        (|b| b.stop_percents.push(100.0), "blocks.stop_percents: 100"),
        (
            |b| b.max_entry_conditions = 0,
            "blocks.max_entry_conditions",
        ),
        (
            |b| {
                only_rsi(b);
                b.rsi_periods.clear();
            },
            "no entry comparison is possible",
        ),
        (
            |b| {
                b.stop_percents.clear();
                b.level_atr_periods.clear();
            },
            "no stop values",
        ),
        (|b| b.atr_periods = vec![14], "ATR(14) can never be used"),
        (
            |b| {
                b.rsi_periods = vec![14];
                b.rsi_levels.clear();
            },
            "RSI(14) can never be used",
        ),
        (
            |b| {
                only_rsi(b);
                b.prices = ["high", "close"].map(String::from).into();
            },
            "High can never be used",
        ),
        (
            |b| {
                only_rsi(b);
                b.prices = vec!["close".into()];
                b.bollinger_periods = vec![5];
                b.bollinger_mults = vec![1.0, 2.0];
            },
            "Bollinger upper(5, 2) can never be used",
        ),
    ];
    for (change, expected) in cases {
        let mut b = BlockSettings::default();
        change(&mut b);
        let error = Catalogue::new(&b, true).err().expect(expected).to_string();
        assert!(error.contains(expected), "{error}");
    }
    let mut b = BlockSettings::default();
    only_rsi(&mut b);
    b.rsi_periods.clear();
    b.volume_periods = vec![20];
    Catalogue::new(&b, true).unwrap();
    assert!(
        Catalogue::new(&b, false).is_err(),
        "only volume, and no volume"
    );
    // A long target of 150 % is possible if there are no shorts.
    let mut b = BlockSettings::default();
    b.target_percents.push(150.0);
    assert!(Catalogue::new(&b, true).is_err());
    b.direction = Direction::Long;
    Catalogue::new(&b, true).unwrap();
}

/// `cargo nextest run --release --run-ignored only speed --no-capture`
#[test]
#[ignore = "measures time"]
fn speed() {
    let c = catalogue(|_| {});
    let n = 200_000;
    let parents: Vec<_> = (0..n)
        .map(|i| random(&c, &mut Rng::stream(4, &[i])))
        .collect();
    let time = |name: &str, make: &dyn Fn(usize, &mut Rng) -> Strategy| {
        let start = std::time::Instant::now();
        for i in 0..n as usize {
            std::hint::black_box(make(i, &mut Rng::stream(5, &[i as u64])));
        }
        let rate = n as f64 / start.elapsed().as_secs_f64();
        println!("{name}: {rate:.0} strategies per second");
        rate
    };
    let next = |i: usize| &parents[(i + 1) % parents.len()];
    let rates = [
        time("random", &|_, rng| random(&c, rng)),
        time("crossover", &|i, rng| {
            crossover(&c, &parents[i], next(i), rng)
        }),
        time("mutate", &|i, rng| mutate(&c, &parents[i], rng)),
    ];
    assert!(rates.iter().all(|r| *r > 100_000.0));
}
