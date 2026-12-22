//! The experiments with the real backtester and synthetic data. The rules and the prices have
//! their own tests in `src/experiment/`.
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tquimera::blocks::Catalogue;
use tquimera::data::{load, Dataset};
use tquimera::databank;
use tquimera::evaluator::{Evaluator, Fvbe};
use tquimera::evolution::{step, State};
use tquimera::experiment::{prices, report, run, Experiment};
use tquimera::score::{period, validation_failures};
use tquimera::types::Method;
use tquimera::{Candles, Settings};

const ALL: [Experiment; 4] = [
    Experiment::Versus,
    Experiment::Planted,
    Experiment::Walk,
    Experiment::Shuffle,
];

/// A folder of one test, removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("tquimera-{}-ex-{name}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn data(&self, name: &str, candles: &Candles) -> PathBuf {
        let path = self.0.join(name);
        fvbe_engine::data::write_csv(candles, fs::File::create(&path).unwrap()).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Small runs with filters that a few strategies pass.
fn settings() -> Settings {
    let mut s = Settings::default();
    s.split.period_months = 1;
    s.score.min_trades_per_period = 5;
    s.training_filter.min_trades = 10;
    s.evolution.islands = 2;
    s.evolution.population = 30;
    s.evolution.elite = 3;
    s.evolution.migrants = 2;
    s.evolution.archive = 60;
    s.evolution.max_tested = 250;
    // The experiments may not use it: more strategies pass.
    s.databank.size = 5;
    s
}

/// What a result file must have for one search, made again without the code of the experiments.
/// The databank has the real filter here, and a place for all.
fn expected(data: &Dataset, seed: u64, random_only: bool) -> Value {
    let mut s = settings();
    s.seed = seed;
    s.evolution.random_only = random_only;
    let catalogue = Catalogue::new(&s.blocks, data.has_volume).unwrap();
    let engine = Fvbe::new(&s.costs, &s.account).unwrap();
    let mut state = State::new(&[]);
    while state.counters().tested < s.evolution.max_tested {
        step(&mut state, &data.training, &engine, &catalogue, &s).unwrap();
    }
    let archive = state.archive();
    let random = archive.iter().all(|i| i.origin.method == Method::Random);
    assert_eq!(random, random_only);
    let mut all = s.clone();
    all.databank.size = archive.len().max(1);
    let bank = databank::build(archive, state.counters(), data, &engine, &all).unwrap();
    assert_eq!(bank.skipped_similar, 0, "the archive is the list");
    let (candles, window) = (&data.validation.candles, &data.validation.window);
    let top = archive.iter().take(20).map(|i| {
        let detail = engine.detail(candles, &i.strategy, window.clone()).unwrap();
        json!({
            "id": i.id,
            "formula": tquimera::formula::formula(&i.strategy),
            "training": i.score,
            "validation": period(&detail.metrics, &s.score),
            "passes_validation":
                validation_failures(&detail.metrics, &s.validation_filter).is_empty(),
            "validation_metrics": detail.metrics,
        })
    });
    json!({
        "counters": state.counters(),
        "archive": archive.len(),
        "best": archive.first().map(|i| i.score),
        "passed_validation": bank.strategies.len(),
        "top": top.collect::<Vec<_>>(),
    })
}

fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .map(|p| {
            let name = p.file_name().unwrap().to_str().unwrap().to_string();
            (name, fs::read(&p).unwrap())
        })
        .collect()
}

#[test]
fn all_the_experiments_and_their_report() {
    let folder = Folder::new("all");
    let data = folder.data("data.csv", &fvbe_engine::data::synthetic(4800, 5));
    let out = folder.0.join("out");
    let settings = settings();
    let go = |e, settings: &Settings, data: &Path, seeds, out: &Path| {
        let mut lines = Vec::new();
        run(e, data, settings, seeds, out, &mut |l| {
            lines.push(l.to_string())
        })
        .map(|()| lines)
    };
    for experiment in ALL {
        // In two parts, as two processes would do it.
        go(experiment, &settings, &data, 4..=10, &out).unwrap();
        go(experiment, &settings, &data, 1..=3, &out).unwrap();
    }
    let made = files(&out);
    assert_eq!(made.len(), 40);
    let mut failed_in_top = 0;
    for (name, bytes) in &made {
        let r: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        let versus = name.starts_with("versus") || name.starts_with("planted");
        assert_eq!(r["random"].is_object(), versus, "{name}");
        for method in ["evolution", "random"] {
            if let Some(search) = r[method].as_object() {
                assert_eq!(search["counters"]["tested"], 250, "{name}");
                let top = search["top"].as_array().unwrap();
                assert!(top.len() <= 20);
                let score = |t: &serde_json::Value| t["training"].as_f64().unwrap();
                assert!(top.is_sorted_by(|a, b| score(a) >= score(b)));
                assert_eq!(top.first().map(score), search["best"].as_f64());
                failed_in_top += top
                    .iter()
                    .filter(|t| t["passes_validation"] == false)
                    .count();
            }
        }
    }
    assert!(
        failed_in_top > 20,
        "validation removes nothing: {failed_in_top}"
    );

    // The prices, the seed, the method and each number of some files.
    let source = load(&data, &settings).unwrap();
    let mut databanks = Vec::new();
    for seed in [1, 10] {
        for (name, own) in [
            ("versus", source.clone()),
            ("planted", prices::planted(&source).unwrap()),
            ("null-walk", prices::walk(&source, seed).unwrap()),
            ("null-shuffle", prices::shuffle(&source, seed).unwrap()),
        ] {
            let name = format!("{name}-{seed:02}.json");
            let r: Value = serde_json::from_slice(&made[&name]).unwrap();
            assert_eq!(r["prices"], own.hash, "{name}");
            assert_eq!(r["evolution"], expected(&own, seed, false), "{name}");
            if r["random"].is_object() {
                assert_eq!(r["random"], expected(&own, seed, true), "{name}");
            }
            let count = |key: &str| r["evolution"][key].as_u64().unwrap();
            databanks.push(["archive", "passed_validation"].map(count));
        }
    }
    // More than the size of the databank pass in some, and validation removed something.
    println!("{databanks:?}");
    assert!(databanks.iter().any(|[_, passed]| *passed > 5));
    assert!(databanks.iter().any(|[all, passed]| passed < all));

    let text = report(&out).unwrap();
    println!("{text}");
    assert!(text.contains("These are not the proof runs"));
    assert!(!text.contains("No decision yet") && !text.contains("without a result"));
    assert_eq!(text.matches("Training: evolution is").count(), 2);
    assert_eq!(text.matches("Validation: evolution is").count(), 2);
    assert!(text.contains("LONG RSI(14) < 30 | EXIT RSI(14) > 30 | SL 5%"));
    assert!(text.contains("better than luck.**"));

    // Finished seeds are not made again.
    for experiment in ALL {
        let lines = go(experiment, &settings, &data, 1..=10, &out).unwrap();
        assert_eq!(lines.len(), 10);
        assert!(lines.iter().all(|l| l.ends_with("finished before")));
    }
    assert!(files(&out) == made);

    // Another process gives the same bytes. The settings that the experiment sets do not count.
    let again = folder.0.join("again");
    let mut same = settings.clone();
    same.seed = 99;
    same.evolution.random_only = true;
    same.evolution.generations = 1;
    for experiment in ALL {
        go(experiment, &same, &data, 7..=7, &again).unwrap();
    }
    let again = files(&again);
    assert_eq!(again.len(), 4);
    assert!(again.iter().all(|(name, bytes)| made[name] == *bytes));

    // Nothing else can come into the folder.
    let refused = |result: tquimera::Result<Vec<String>>| {
        let error = result.unwrap_err().0;
        assert!(
            error.contains("another code, other settings or other data"),
            "{error}"
        );
        assert!(files(&out) == made);
    };
    let mut other = settings.clone();
    other.costs.slippage_bps = 1.0;
    refused(go(Experiment::Versus, &other, &data, 1..=1, &out));
    let other = folder.data("other.csv", &fvbe_engine::data::synthetic(4800, 6));
    refused(go(Experiment::Walk, &settings, &other, 1..=1, &out));

    // A copy is not another seed, and an edited setup is found.
    fs::copy(out.join("versus-01.json"), out.join("versus-11.json")).unwrap();
    assert!(report(&out).unwrap_err().0.contains("versus-11.json"));
    fs::remove_file(out.join("versus-11.json")).unwrap();
    let text = String::from_utf8(made["versus-02.json"].clone()).unwrap();
    let edited = text.replace("\"max_tested\": 250", "\"max_tested\": 251");
    assert_ne!(text, edited);
    fs::write(out.join("versus-02.json"), edited).unwrap();
    assert!(report(&out).unwrap_err().0.contains("versus-02.json"));
}

#[test]
fn an_experiment_needs_a_limit_and_the_seeds_of_the_rules() {
    let folder = Folder::new("limits");
    let data = folder.data("data.csv", &fvbe_engine::data::synthetic(4800, 5));
    let out = folder.0.join("out");
    let error = |settings: &Settings, seeds| {
        run(
            Experiment::Versus,
            &data,
            settings,
            seeds,
            &out,
            &mut |_| (),
        )
        .unwrap_err()
        .0
    };
    for seeds in [0..=3, 1..=11, std::ops::RangeInclusive::new(3, 1)] {
        assert!(error(&settings(), seeds).contains("1 to 10"));
    }
    let shuffles = |seeds| {
        run(
            Experiment::Shuffle,
            &data,
            &settings(),
            seeds,
            &out,
            &mut |_| (),
        )
    };
    assert!(shuffles(99..=100).unwrap_err().0.contains("1 to 99"));
    let mut free = settings();
    free.evolution.max_tested = 0;
    assert!(error(&free, 1..=1).contains("max_tested"));
    assert!(!out.exists());
    fs::create_dir(&out).unwrap();
    assert!(report(&out).unwrap_err().0.contains("no results"));
}

/// Hourly candles from Monday to Friday, 23 hours each day, with the prices and about the
/// volatility of gold. They are synthetic.
fn like_gold(count: usize) -> Candles {
    const HOUR: i64 = 3_600_000;
    // 2016-05-16, a Monday.
    let times = (0..).filter(|h| h / 24 % 7 < 5 && h % 24 != 22);
    let time = times
        .map(|h| 1_463_356_800_000 + h * HOUR)
        .take(count)
        .collect();
    let c = fvbe_engine::data::synthetic(count, 11);
    let price = |v: &[f64]| v.iter().map(|p| 1300.0 * (p / 100.0).powf(0.4)).collect();
    Candles::new(
        time,
        price(c.open()),
        price(c.high()),
        price(c.low()),
        price(c.close()),
        vec![0.0; count],
    )
    .unwrap()
}

/// `cargo test --release -p tquimera --test experiments -- --ignored --nocapture time_of`
#[test]
#[ignore = "a measurement"]
fn time_of_a_complete_run() {
    let folder = Folder::new("time");
    let data = folder.data("data.csv", &like_gold(47_000));
    let mut settings = Settings::default();
    settings.evolution.max_tested = 100_000;
    // About the complete costs of `experiments/xauusd.toml` for one fill.
    settings.costs.slippage_bps = 2.0;
    let out = folder.0.join("out");
    for experiment in [Experiment::Planted, Experiment::Shuffle] {
        let start = std::time::Instant::now();
        run(experiment, &data, &settings, 1..=1, &out, &mut |l| {
            println!("{l}")
        })
        .unwrap();
        println!("complete: {:.1?}", start.elapsed());
    }
    println!("{}", report(&out).unwrap());
}
