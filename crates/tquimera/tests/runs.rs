//! SPEC sections 7 and 8 with the real backtester and real folders.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use tquimera::blocks::Catalogue;
use tquimera::data::{load, prepare, Dataset};
use tquimera::databank::Databank;
use tquimera::evaluator::{Evaluator, Fvbe};
use tquimera::evolution::{step, State};
use tquimera::formula::formula;
use tquimera::operators::random;
use tquimera::rng::Rng;
use tquimera::run::{is_running, request_pause, request_stop, Outcome, Run};
use tquimera::settings::Direction;
use tquimera::{Candles, Settings, Strategy};

/// A folder of one test, removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("tquimera-{}-{name}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn save(path: &Path, candles: &Candles) {
    fvbe_engine::data::write_csv(candles, fs::File::create(path).unwrap()).unwrap();
}

/// 200 days of hourly candles: 120 of training (4 periods), 40 of validation, 40 of test.
fn candles() -> Candles {
    fvbe_engine::data::synthetic(4800, 5)
}

/// Small, but with migrations and restarts, and with a databank that is not empty.
fn settings() -> Settings {
    let mut s = Settings {
        seed: 7,
        ..Settings::default()
    };
    s.split.period_months = 1;
    s.score.min_trades_per_period = 5;
    s.training_filter.min_trades = 10;
    s.training_filter.max_drawdown_percent = 60.0;
    s.validation_filter.min_trades = 1;
    s.validation_filter.max_drawdown_percent = 60.0;
    s.evolution.islands = 3;
    s.evolution.population = 30;
    s.evolution.generations = 12;
    s.evolution.elite = 3;
    s.evolution.migration_interval = 2;
    s.evolution.migrants = 2;
    s.evolution.restart_after = 3;
    s.evolution.archive = 60;
    s.databank.size = 10;
    s
}

/// A run of the candles that the file has now.
fn create(
    dir: &Path,
    data: &Path,
    settings: Settings,
    provided: Vec<Strategy>,
) -> tquimera::Result<Run> {
    let dataset = load(data, &settings)?;
    Run::create(dir, data, dataset, settings, provided)
}

/// The files that must be equal for equal runs.
fn results(dir: &Path) -> [Vec<u8>; 3] {
    ["databank.json", "checkpoint.json", "ids.bin"].map(|f| fs::read(dir.join(f)).unwrap())
}

/// A run without pauses.
fn complete(dir: &Path, data: &Path, settings: &Settings) -> [Vec<u8>; 3] {
    let mut run = create(dir, data, settings.clone(), Vec::new()).unwrap();
    assert_eq!(run.advance(&mut |_| ()).unwrap(), Outcome::Done);
    run.finish().unwrap();
    assert!(run.is_finished());
    results(dir)
}

fn error<T>(result: tquimera::Result<T>) -> String {
    result.err().expect("an error").0
}

#[test]
fn threads_and_pauses_do_not_change_a_byte() {
    let folder = Folder::new("same");
    let data = folder.path("data.csv");
    save(&data, &candles());
    let with_threads = |threads: usize, name: &str| {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| complete(&folder.path(name), &data, &settings()))
    };
    let expected = with_threads(1, "one");
    assert!(expected == with_threads(4, "four"));

    let databank: Databank = serde_json::from_slice(&expected[0]).unwrap();
    assert!(databank.strategies.len() >= 2, "a databank to compare");
    assert_eq!(
        databank.skipped_similar, 0,
        "the archive has no near copies"
    );
    let state: serde_json::Value = serde_json::from_slice(&expected[1]).unwrap();
    assert!(state["restart"].as_u64().unwrap() > 0, "a restart");

    // Each kind of pause after different generations, some with a new start from the disk.
    let dir = folder.path("paused");
    let mut run = create(&dir, &data, settings(), Vec::new()).unwrap();
    let mut generations = Vec::new();
    let mut pauses = 0;
    loop {
        let flag = run.interrupt();
        let outcome = run
            .advance(&mut |p| {
                generations.push(p.generation);
                match p.generation {
                    1 | 4 | 6 => request_pause(&dir).unwrap(),
                    5 | 9 => flag.store(true, Ordering::Relaxed),
                    _ => (),
                }
            })
            .unwrap();
        if outcome == Outcome::Done {
            break;
        }
        assert_eq!(outcome, Outcome::Paused);
        assert!(!dir.join("pause").exists(), "the request was obeyed");
        pauses += 1;
        if pauses != 2 {
            drop(run);
            run = Run::open(&dir).unwrap();
        }
    }
    assert_eq!(pauses, 5);
    assert_eq!(generations, (1..=12).collect::<Vec<_>>());
    drop(run);
    // The end of evolution is also a place to come back to.
    let run = Run::open(&dir).unwrap();
    run.finish().unwrap();
    assert!(expected == results(&dir));

    // A new start from the disk after each generation.
    let dir = folder.path("each");
    drop(create(&dir, &data, settings(), Vec::new()).unwrap());
    loop {
        let mut run = Run::open(&dir).unwrap();
        run.interrupt().store(true, Ordering::Relaxed);
        if run.advance(&mut |_| ()).unwrap() == Outcome::Done {
            run.finish().unwrap();
            break;
        }
    }
    assert!(expected == results(&dir));

    let other = Settings {
        seed: 8,
        ..settings()
    };
    let other = complete(&folder.path("other"), &data, &other);
    let other: Databank = serde_json::from_slice(&other[0]).unwrap();
    assert_ne!(other.strategies, databank.strategies);
}

/// The limit falls into generation 6, and the run is paused before and in it.
#[test]
fn a_limit_of_tests_is_exact_also_with_pauses() {
    let folder = Folder::new("limit");
    let data = folder.path("data.csv");
    save(&data, &candles());
    let mut settings = settings();
    settings.evolution.max_tested = 460;
    let with_threads = |threads: usize, name: &str| {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| complete(&folder.path(name), &data, &settings))
    };
    let expected = with_threads(1, "one");
    assert!(expected == with_threads(4, "four"));
    let databank: Databank = serde_json::from_slice(&expected[0]).unwrap();
    assert_eq!(databank.counters.tested, 460);
    let counters = databank.counters;
    assert!(0 < counters.passed && counters.passed < counters.distinct);

    let dir = folder.path("paused");
    drop(create(&dir, &data, settings.clone(), Vec::new()).unwrap());
    let mut last = 0;
    loop {
        let mut run = Run::open(&dir).unwrap();
        run.interrupt().store(true, Ordering::Relaxed);
        let outcome = run.advance(&mut |p| last = p.generation).unwrap();
        if outcome == Outcome::Done {
            run.finish().unwrap();
            break;
        }
        if run.state().counters().tested < 460 {
            assert!(error(run.finish()).contains("continue it or stop it"));
        }
    }
    assert_eq!(last, 6);
    assert!(expected == results(&dir));

    settings.evolution.max_tested = 1;
    let catalogue = Catalogue::new(&settings.blocks, true).unwrap();
    let two: Vec<Strategy> = (0..2)
        .map(|i| random(&catalogue, &mut Rng::stream(3, &[i])))
        .collect();
    let bad = folder.path("bad");
    let text = error(create(&bad, &data, settings.clone(), two.clone()));
    assert!(text.contains("max_tested") && !bad.exists(), "{text}");
    // Two equal strategies are one test.
    let same = vec![two[0].clone(), two[0].clone()];
    let mut run = create(&folder.path("equal"), &data, settings, same).unwrap();
    assert_eq!(run.advance(&mut |_| ()).unwrap(), Outcome::Done);
    assert_eq!(run.state().counters().tested, 1);
    assert_eq!(run.state().provided().len(), 1);
}

/// The same candles, with other prices and volumes from `from` on.
fn changed_from(c: &Candles, from: usize) -> Candles {
    let edit = |column: &[f64], factor: f64| {
        let new = |(i, &v): (usize, &f64)| if i < from { v } else { v * factor };
        column.iter().enumerate().map(new).collect::<Vec<_>>()
    };
    Candles::new(
        c.time().to_vec(),
        edit(c.open(), 1.3),
        edit(c.high(), 1.5),
        edit(c.low(), 1.1),
        edit(c.close(), 1.2),
        edit(c.volume(), 3.0),
    )
    .unwrap()
}

#[test]
fn evolution_does_not_see_the_candles_after_training() {
    let folder = Folder::new("blind");
    let settings = settings();
    let normal = candles();
    let end = prepare(normal.clone(), &settings)
        .unwrap()
        .split
        .training
        .candles;
    let run = |name: &str, candles: &Candles| {
        let data = folder.path(&format!("{name}.csv"));
        save(&data, candles);
        complete(&folder.path(name), &data, &settings)
    };
    let expected = run("normal", &normal);
    let future = run("future", &changed_from(&normal, end));
    assert!(expected[1..] == future[1..]);
    assert!(expected[0] != future[0], "validation sees them");
    // The last training candle is enough for another result.
    let past = run("past", &changed_from(&normal, end - 1));
    assert!(expected[1] != past[1]);
}

#[test]
fn files_of_a_crash_do_no_harm() {
    let folder = Folder::new("crash");
    let data = folder.path("data.csv");
    save(&data, &candles());
    let expected = complete(&folder.path("normal"), &data, &settings());

    let dir = folder.path("crash");
    let mut run = create(&dir, &data, settings(), Vec::new()).unwrap();
    run.interrupt().store(true, Ordering::Relaxed);
    assert_eq!(run.advance(&mut |_| ()).unwrap(), Outcome::Paused);
    assert_eq!(run.state().generation(), 1);
    drop(run);
    // The process died while it wrote: a cut checkpoint, and ids of a generation without one.
    let checkpoint = fs::read(dir.join("checkpoint.json")).unwrap();
    fs::write(
        dir.join("checkpoint.json.tmp"),
        &checkpoint[..checkpoint.len() / 2],
    )
    .unwrap();
    let mut ids = fs::read(dir.join("ids.bin")).unwrap();
    ids.extend([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
    fs::write(dir.join("ids.bin"), &ids).unwrap();
    // A request that nobody obeyed. The user wants to continue now.
    request_pause(&dir).unwrap();

    let mut run = Run::open(&dir).unwrap();
    assert_eq!(run.state().generation(), 1);
    assert_eq!(run.advance(&mut |_| ()).unwrap(), Outcome::Done);
    drop(run);
    // It died between the end of evolution and the end of `finish`.
    fs::write(dir.join("databank.json.tmp"), &expected[0][..100]).unwrap();
    let mut run = Run::open(&dir).unwrap();
    assert!(!run.is_finished());
    assert_eq!(run.advance(&mut |_| ()).unwrap(), Outcome::Done);
    run.finish().unwrap();
    assert!(expected == results(&dir));

    // Ids that are missing cannot be repaired.
    drop(run);
    fs::write(dir.join("ids.bin"), &expected[2][..expected[2].len() - 8]).unwrap();
    let text = error(Run::open(&dir));
    assert!(text.contains("ids.bin"), "{text}");
}

#[test]
fn a_folder_has_one_run_and_one_process() {
    let folder = Folder::new("one");
    let data = folder.path("data.csv");
    save(&data, &candles());
    let dir = folder.path("run");
    let text = error(Run::open(&dir));
    assert!(text.contains("no run"), "{text}");
    assert!(error(request_pause(&dir)).contains("no run"));
    assert!(!dir.exists());

    // An error in the input makes no folder.
    let mut bad = settings();
    bad.evolution.islands = 0;
    assert!(error(create(&dir, &data, bad, Vec::new())).contains("islands"));
    assert!(error(create(&dir, &folder.path("absent"), settings(), Vec::new())).contains("absent"));
    assert!(!dir.exists());

    let run = create(&dir, &data, settings(), Vec::new()).unwrap();
    assert_eq!(run.info().data, fs::canonicalize(&data).unwrap());
    let text = error(Run::open(&dir));
    assert!(text.contains("another process"), "{text}");
    drop(run);
    let text = error(create(&dir, &data, settings(), Vec::new()));
    assert!(text.contains("already has a run"), "{text}");

    // The settings that the user wrote are not lost.
    let own = folder.path("own");
    fs::create_dir(&own).unwrap();
    fs::write(own.join("settings.toml"), "seed = 7 # mine").unwrap();
    assert!(error(create(&own, &data, settings(), Vec::new())).contains("other settings"));
    assert_eq!(
        fs::read_to_string(own.join("settings.toml")).unwrap(),
        "seed = 7 # mine"
    );
}

#[test]
fn a_run_uses_the_candles_that_the_user_saw() {
    let folder = Folder::new("seen");
    let data = folder.path("data.csv");
    save(&data, &candles());
    let mut settings = settings();
    settings.evolution.generations = 1;
    let seen = load(&data, &settings).unwrap();
    // The file grows while the user reads the dates.
    save(&data, &fvbe_engine::data::synthetic(6000, 5));
    assert_ne!(load(&data, &settings).unwrap().split, seen.split);
    let split = seen.split.clone();
    let dir = folder.path("run");
    let mut run = Run::create(&dir, &data, seen, settings, Vec::new()).unwrap();
    run.advance(&mut |_| ()).unwrap();
    assert_eq!(run.info().split, split);
    assert_eq!(run.finish().unwrap().split, split);
}

#[test]
fn a_run_refuses_another_build() {
    let folder = Folder::new("build");
    let data = folder.path("data.csv");
    save(&data, &candles());
    let dir = folder.path("run");
    let run = create(&dir, &data, settings(), Vec::new()).unwrap();
    let info = run.info().clone();
    drop(run);
    let path = dir.join("run.json");
    let text = fs::read_to_string(&path).unwrap();
    for hash in [&info.code, &info.engine_check] {
        assert_eq!(hash.len(), 64);
        fs::write(&path, text.replace(hash.as_str(), "0")).unwrap();
        let message = error(Run::open(&dir));
        assert!(message.contains("another version"), "{message}");
    }
    // A run from before the hashes existed.
    let old = text.replace("\"code\"", "\"x\"");
    fs::write(&path, old.replace("\"engine_check\"", "\"y\"")).unwrap();
    assert!(error(Run::open(&dir)).contains("another version"));
    fs::write(&path, text).unwrap();
    Run::open(&dir).unwrap();
}

#[test]
fn a_check_does_not_disturb_a_start() {
    let folder = Folder::new("check");
    let data = folder.path("data.csv");
    save(&data, &candles());
    let dir = folder.path("run");
    assert!(error(is_running(&dir)).contains("no run"));
    let run = create(&dir, &data, settings(), Vec::new()).unwrap();
    assert!(is_running(&dir).unwrap());
    drop(run);
    assert!(!is_running(&dir).unwrap());

    // Checks all the time, while the run opens many times.
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                is_running(&dir).unwrap();
                std::thread::sleep(std::time::Duration::from_micros(50));
            }
        });
        let results: Vec<_> = (0..50).map(|_| Run::open(&dir).map(drop)).collect();
        done.store(true, Ordering::Relaxed);
        assert!(results.iter().all(|r| r.is_ok()), "{results:?}");
    });
    // A lock that goes away soon is waited for.
    let lock = fs::File::open(dir.join("lock")).unwrap();
    lock.lock_shared().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(30));
            lock.unlock().unwrap();
        });
        Run::open(&dir).unwrap();
    });
}

/// The data file is a pipe, so the test decides when the loading ends.
#[cfg(unix)]
#[test]
fn a_pause_that_comes_while_the_data_loads_is_obeyed() {
    let folder = Folder::new("loading");
    let data = folder.path("data.csv");
    save(&data, &candles());
    let dir = folder.path("run");
    drop(create(&dir, &data, settings(), Vec::new()).unwrap());
    // A request that nobody obeyed: it is not for the next process.
    request_pause(&dir).unwrap();
    let bytes = fs::read(&data).unwrap();
    fs::remove_file(&data).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&data).status();
    assert!(made.unwrap().success());
    std::thread::scope(|scope| {
        let run = scope.spawn(|| {
            let mut run = Run::open(&dir).unwrap();
            let outcome = run.advance(&mut |_| ()).unwrap();
            (outcome, run.state().generation())
        });
        // This waits until the other thread reads the data.
        let mut pipe = fs::OpenOptions::new().write(true).open(&data).unwrap();
        assert!(!dir.join("pause").exists());
        request_pause(&dir).unwrap();
        std::io::Write::write_all(&mut pipe, &bytes).unwrap();
        drop(pipe);
        assert_eq!(run.join().unwrap(), (Outcome::Paused, 1));
    });
    assert!(!dir.join("pause").exists());
}

#[test]
fn a_run_refuses_other_settings_and_other_candles() {
    let folder = Folder::new("changed");
    let data = folder.path("data.csv");
    let normal = candles();
    // Without the last 10 days, so that the final test can grow.
    let days = |n: usize| {
        let cut = |c: &[f64]| c[..n * 24].to_vec();
        Candles::new(
            normal.time()[..n * 24].to_vec(),
            cut(normal.open()),
            cut(normal.high()),
            cut(normal.low()),
            cut(normal.close()),
            cut(normal.volume()),
        )
        .unwrap()
    };
    let mut settings = settings();
    settings.evolution.generations = 3;
    // The candles start on 2020-01-01.
    settings.split.validation_from = Some("2020-05-01".into());
    settings.split.test_from = Some("2020-06-10".into());
    save(&data, &days(190));
    let dir = folder.path("run");
    let mut run = create(&dir, &data, settings.clone(), Vec::new()).unwrap();
    run.advance(&mut |_| ()).unwrap();
    let test = run.info().split.test;
    drop(run);

    let text = fs::read_to_string(dir.join("settings.toml")).unwrap();
    fs::write(
        dir.join("settings.toml"),
        text.replace("seed = 7", "seed = 8"),
    )
    .unwrap();
    let message = error(Run::open(&dir));
    assert!(message.contains("settings changed"), "{message}");
    fs::write(dir.join("settings.toml"), text).unwrap();

    // One validation candle.
    let validation_end = 161 * 24;
    save(&data, &changed_from(&days(190), validation_end - 1));
    let message = error(Run::open(&dir));
    assert!(message.contains("candles changed"), "{message}");

    // New candles after the end do not touch the run.
    save(&data, &normal);
    let run = Run::open(&dir).unwrap();
    assert_eq!(run.finish().unwrap().split.test, test);
}

/// With percentages, new candles can move the start of validation while the end of validation
/// moves inside a gap of the data: the same candles, and the same hash, but another training part.
#[test]
fn a_run_refuses_moved_borders() {
    let folder = Folder::new("borders");
    let data = folder.path("data.csv");
    let all = fvbe_engine::data::synthetic(202 * 24, 5);
    // No candles from day 155 to day 164. The borders of 60 % and 80 % are day 120 and day 160;
    // with 2 more days they are day 122 and day 162.
    let days = |n: usize| {
        let cut = |c: &[f64]| [&c[..155 * 24], &c[165 * 24..n * 24]].concat();
        let time = all.time();
        Candles::new(
            [&time[..155 * 24], &time[165 * 24..n * 24]].concat(),
            cut(all.open()),
            cut(all.high()),
            cut(all.low()),
            cut(all.close()),
            cut(all.volume()),
        )
        .unwrap()
    };
    let (before, after) = (days(200), days(202));
    let [a, b] = [&before, &after].map(|c| prepare(c.clone(), &settings()).unwrap());
    assert_eq!(a.hash, b.hash);
    assert_ne!(a.split.training, b.split.training);

    save(&data, &before);
    let dir = folder.path("run");
    drop(create(&dir, &data, settings(), Vec::new()).unwrap());
    save(&data, &after);
    let message = error(Run::open(&dir));
    assert!(message.contains("candles changed"), "{message}");
}

#[test]
fn a_stopped_run_only_finishes() {
    let folder = Folder::new("stop");
    let data = folder.path("data.csv");
    save(&data, &candles());
    let dir = folder.path("run");
    let mut run = create(&dir, &data, settings(), Vec::new()).unwrap();
    let outcome = run.advance(&mut |p| {
        if p.generation == 2 {
            request_pause(&dir).unwrap();
        }
    });
    assert_eq!(outcome.unwrap(), Outcome::Paused);
    // Validation is not for a run that can continue.
    let text = error(run.finish());
    assert!(text.contains("generation 2 of 12"), "{text}");
    let outcome = run.advance(&mut |p| {
        if p.generation == 5 {
            request_stop(&dir).unwrap();
        }
    });
    assert_eq!(outcome.unwrap(), Outcome::Stopped);
    drop(run);
    // Also after a new start.
    let mut run = Run::open(&dir).unwrap();
    assert_eq!(run.advance(&mut |_| ()).unwrap(), Outcome::Stopped);
    assert_eq!(run.state().generation(), 5);
    let databank = run.finish().unwrap();
    assert_eq!(databank.counters, run.state().counters());

    for text in [
        error(run.advance(&mut |_| ())),
        error(run.finish()),
        error(request_pause(&dir)),
        error(request_stop(&dir)),
    ] {
        assert!(text.contains("finished"), "{text}");
    }
}

#[test]
fn provided_strategies_wait_in_the_checkpoint() {
    let folder = Folder::new("provided");
    let data = folder.path("data.csv");
    save(&data, &candles());
    let mut settings = settings();
    settings.evolution.generations = 1;
    let catalogue = Catalogue::new(&settings.blocks, true).unwrap();
    let mut provided: Vec<Strategy> = (0..4)
        .map(|i| random(&catalogue, &mut Rng::stream(3, &[i])))
        .collect();
    let ids: Vec<String> = provided.iter().map(|s| s.name.clone()).collect();
    provided[2].name = "my favourite".into();

    let dir = folder.path("run");
    drop(create(&dir, &data, settings.clone(), provided.clone()).unwrap());
    let mut run = Run::open(&dir).unwrap();
    run.advance(&mut |_| ()).unwrap();
    let first = run.state().islands().iter().flatten();
    let mut found: Vec<&str> = first
        .filter(|i| i.origin.method == tquimera::types::Method::Provided)
        .map(|i| &i.id[..])
        .collect();
    // One that behaves like a better one is tested too, but it does not stay.
    found.sort();
    let mut expected: Vec<&str> = ids.iter().map(|i| &i[..]).collect();
    expected.sort();
    assert_eq!(found, expected);

    // The results are in the checkpoint, in the order of the user.
    let results = run.state().provided().to_vec();
    assert!(results.iter().map(|r| &r.id).eq(&ids));
    drop(run);
    let run = Run::open(&dir).unwrap();
    assert_eq!(run.state().provided(), results);

    provided[2].long.as_mut().unwrap().stop = None;
    let bad = folder.path("bad");
    let text = error(create(&bad, &data, settings, provided));
    assert!(text.contains("my favourite"), "{text}");
    assert!(!bad.exists());
}

fn generation_on_disk(dir: &Path) -> u64 {
    let state = fs::read(dir.join("checkpoint.json")).unwrap();
    let state: serde_json::Value = serde_json::from_slice(&state).unwrap();
    state["generation"].as_u64().unwrap()
}

/// A checkpoint is some MB. One after each generation was measured at 1.8 GB in 45 s, more than
/// 3 TB for each day of a long run: enough to wear out a disk.
#[test]
fn a_run_does_not_write_a_checkpoint_after_each_generation() {
    let folder = Folder::new("writes");
    let data = folder.path("data.csv");
    save(&data, &candles());
    let dir = folder.path("run");
    let mut run = create(&dir, &data, settings(), Vec::new()).unwrap();
    let start = std::time::Instant::now();
    let mut saved = std::collections::BTreeSet::new();
    let outcome = run.advance(&mut |_| {
        saved.insert(generation_on_disk(&dir));
    });
    assert_eq!(outcome.unwrap(), Outcome::Done);
    let most = 2 + start.elapsed().as_secs() / 10;
    assert!(saved.len() as u64 <= most, "{saved:?}, at most {most}");
    // The end is always saved.
    assert_eq!(generation_on_disk(&dir), 12);
}

/// The process dies between two checkpoints: the lost generations are made again, the same.
#[test]
fn a_crash_between_two_checkpoints_changes_nothing() {
    let folder = Folder::new("between");
    let data = folder.path("data.csv");
    save(&data, &candles());
    let expected = complete(&folder.path("normal"), &data, &settings());

    let (dir, copy) = (folder.path("run"), folder.path("copy"));
    let mut run = create(&dir, &data, settings(), Vec::new()).unwrap();
    run.advance(&mut |p| {
        if p.generation == 7 {
            fs::create_dir(&copy).unwrap();
            for file in ["settings.toml", "run.json", "checkpoint.json", "ids.bin"] {
                fs::copy(dir.join(file), copy.join(file)).unwrap();
            }
        }
    })
    .unwrap();
    assert!(generation_on_disk(&copy) < 7, "generations are lost");
    let mut run = Run::open(&copy).unwrap();
    assert_eq!(run.advance(&mut |_| ()).unwrap(), Outcome::Done);
    run.finish().unwrap();
    assert!(expected == results(&copy));
}

/// The id of each tested strategy stayed in memory for ever: 1.7 GB at 60 million tests, which a
/// fast search makes in 2 hours. After 10 million the count is an estimate, and nothing grows.
#[test]
fn the_ids_of_a_long_run_do_not_grow_for_ever() {
    const TESTED: u64 = 10_000_000;
    let folder = Folder::new("ids");
    let data = folder.path("data.csv");
    save(&data, &candles());
    let dir = folder.path("run");
    let one = |run: &mut Run| {
        run.interrupt().store(true, Ordering::Relaxed);
        assert_eq!(run.advance(&mut |_| ()).unwrap(), Outcome::Paused);
        fs::metadata(dir.join("ids.bin")).unwrap().len()
    };
    let mut run = create(&dir, &data, settings(), Vec::new()).unwrap();
    one(&mut run);
    drop(run);

    // As if this run had tested 10 million strategies before.
    let mut rng = Rng::stream(1, &[]);
    let ids: Vec<u8> = (0..TESTED)
        .flat_map(|_| rng.next_u64().to_le_bytes())
        .collect();
    fs::write(dir.join("ids.bin"), ids).unwrap();
    let path = dir.join("checkpoint.json");
    let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["counters"]["tested"] = (TESTED + 1000).into();
    state["counters"]["distinct"] = TESTED.into();
    fs::write(&path, state.to_string()).unwrap();

    let mut run = Run::open(&dir).unwrap();
    let first = one(&mut run);
    let second = one(&mut run);
    assert_eq!(first, second, "bytes of ids.bin after each generation");
    let counters = run.state().counters();
    drop(run);
    let mut run = Run::open(&dir).unwrap();
    assert_eq!(run.state().counters(), counters);
    assert_eq!(one(&mut run), first);
    let c = run.state().counters();
    assert!(TESTED <= c.distinct && c.distinct <= c.tested, "{c:?}");
}

/// Noise, with one effect: in an uptrend (close above its average of 100 candles), after a fall
/// of more than 1 % in 5 candles, the next candle has a drift of half its volatility.
fn planted(count: usize, seed: u64) -> Candles {
    const SIGMA: f64 = 0.004;
    let mut rng = Rng::stream(seed, &[1000]);
    // Nearly normal, with variance 1.
    let mut normal = move || (0..12).map(|_| rng.f64()).sum::<f64>() - 6.0;
    let mut closes: Vec<f64> = Vec::new();
    let (mut open, mut high, mut low) = (Vec::new(), Vec::new(), Vec::new());
    let mut last = 100.0;
    for i in 0..count {
        let effect = i >= 100
            && last > closes[i - 100..].iter().sum::<f64>() / 100.0
            && last / closes[i - 6] < 0.99;
        let drift = if effect { 0.5 * SIGMA } else { 0.0 };
        let close = last * (drift + SIGMA * normal()).exp();
        open.push(last);
        high.push(last.max(close) * (0.3 * SIGMA * normal().abs()).exp());
        low.push(last.min(close) * (-0.3 * SIGMA * normal().abs()).exp());
        closes.push(close);
        last = close;
    }
    let time = (0..count as i64).map(|i| 1_577_836_800_000 + i * 3_600_000);
    Candles::new(time.collect(), open, high, low, closes, vec![0.0; count]).unwrap()
}

/// Long only, periods of 3 months, the defaults for the rest.
fn long_only(seed: u64) -> Settings {
    let mut s = Settings {
        seed,
        ..Settings::default()
    };
    s.blocks.direction = Direction::Long;
    s.split.period_months = 3;
    s
}

/// Ends after the generations of the settings, or later, when `tests` strategies are tested.
fn search(data: &Dataset, settings: &Settings, tests: u64) -> State {
    let catalogue = Catalogue::new(&settings.blocks, data.has_volume).unwrap();
    let evaluator = Fvbe::new(&settings.costs, &settings.account).unwrap();
    let mut state = State::new(&[]);
    while state.generation() < settings.evolution.generations || state.counters().tested < tests {
        step(&mut state, &data.training, &evaluator, &catalogue, settings).unwrap();
    }
    state
}

/// This is about the search only. A better training score is not a proof of an effect: with so
/// few tests evolution is also better than random on pure noise, and it often misses the rule.
#[test]
fn evolution_reaches_a_better_score_than_random_with_as_many_tests() {
    for seed in 1..=6 {
        let mut settings = long_only(seed);
        settings.evolution.islands = 2;
        settings.evolution.population = 100;
        settings.evolution.elite = 5;
        settings.evolution.generations = 25;
        let data = prepare(planted(15_000, seed), &settings).unwrap();
        let evolved = search(&data, &settings, 0);
        settings.evolution.random_only = true;
        let random = search(&data, &settings, evolved.counters().tested);
        let [(evolved, tests), (random, random_tests)] =
            [&evolved, &random].map(|s| (s.archive()[0].score, s.counters().tested));
        println!(
            "seed {seed}: evolution {evolved:.3} ({tests}), random {random:.3} ({random_tests})"
        );
        assert!(random_tests >= tests);
        assert!(evolved > random);
    }
}

/// The default search (100,000 tests) finds the rule itself. When this test was written, 4 of
/// the first 5 seeds had the fall of the rule in the best strategy; two are enough here.
#[test]
fn the_default_search_finds_a_planted_rule() {
    for seed in 1..=2 {
        let settings = long_only(seed);
        let data = prepare(planted(15_000, seed), &settings).unwrap();
        let state = search(&data, &settings, 0);
        let best = &state.archive()[0];
        let text = formula(&best.strategy);
        println!("seed {seed}: {:.3} {text}", best.score);
        assert!(text.contains("ROC(5) < -1 "), "{text}");
        // The effect is also in the candles that evolution did not see.
        let evaluator = Fvbe::new(&settings.costs, &settings.account).unwrap();
        let (candles, window) = (&data.validation.candles, data.validation.window.clone());
        let unseen = evaluator.detail(candles, &best.strategy, window).unwrap();
        assert!(unseen.metrics.net_profit > 0.0, "{:?}", unseen.metrics);
    }
}
