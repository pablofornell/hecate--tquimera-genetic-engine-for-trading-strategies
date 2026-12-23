//! A run in a folder: create, open, continue, pause, finish (SPEC section 8).
use std::fmt::Display;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::blocks::Catalogue;
use crate::data::{load, Dataset, Split};
use crate::databank::{self, Databank};
use crate::evaluator::Fvbe;
use crate::evolution::{step, Progress, State};
use crate::experiment::Bench;
use crate::{Error, Result, Settings, Strategy};

const SETTINGS: &str = "settings.toml";
/// It is written last by [`Run::create`]: a folder with this file has a complete run.
const RUN: &str = "run.json";
const CHECKPOINT: &str = "checkpoint.json";
/// The ids of all the tested strategies, 8 bytes each, little-endian. New ones go to the end, so
/// a checkpoint stays fast after millions of tests. The file is written before the checkpoint,
/// and the checkpoint has the number of ids: what comes after them is from a crash. After 10
/// million ids the state only estimates their number, and the file is not used any more.
const IDS: &str = "ids.bin";
const ID_BYTES: u64 = 8;
/// Shortest time between two checkpoints of a search that goes on. A checkpoint is some MB, and a
/// generation can be faster than 100 ms: one after each would write some TB in a day. A crash
/// loses this time and one generation of work, and no result: they are made again, the same.
const CHECKPOINT_EVERY: Duration = Duration::from_secs(10);
/// A run with this file is finished.
const DATABANK: &str = "databank.json";
const PAUSE: &str = "pause";
/// It stays in the folder: a stopped run does not continue.
const STOP: &str = "stop";
/// The operating system releases the lock of this file when the process ends in any way.
const LOCK: &str = "lock";

/// `run.json`: what does not change in a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Info {
    pub seed: u64,
    /// Absolute path.
    pub data: PathBuf,
    /// SHA-256 of the training and validation candles.
    pub data_hash: String,
    /// SHA-256 of `settings.toml`.
    pub settings_hash: String,
    pub split: Split,
    /// SHA-256 of the code of this program that can change a result.
    #[serde(default)]
    pub code: String,
    /// SHA-256 of some results of the backtester.
    #[serde(default)]
    pub engine_check: String,
    /// When the run was created, Unix milliseconds.
    pub created: i64,
}

/// Why [`Run::advance`] came back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// All the generations are made, or all the permitted tests: [`Run::finish`] is next.
    Done,
    /// It can continue now or later.
    Paused,
    /// The user ended the evolution early: [`Run::finish`] is next.
    Stopped,
}

/// An open run. No other process can open the folder until it is dropped.
pub struct Run {
    dir: PathBuf,
    info: Info,
    settings: Settings,
    dataset: Dataset,
    catalogue: Catalogue,
    evaluator: Fvbe,
    state: State,
    /// The generation of the checkpoint on the disk.
    saved: u32,
    ids: File,
    interrupt: Arc<AtomicBool>,
    _lock: File,
}

impl Run {
    /// Makes the folder of a new run. Nothing is written if the input has an error.
    ///
    /// `dataset` is what [`load`] gave for this file and these settings. The file is not read
    /// again: it can have grown since the user saw the dates.
    pub fn create(
        dir: &Path,
        data_path: &Path,
        dataset: Dataset,
        settings: Settings,
        provided: Vec<Strategy>,
    ) -> Result<Self> {
        settings.validate()?;
        let data = fs::canonicalize(data_path).map_err(|e| at(data_path, e))?;
        let catalogue = Catalogue::new(&settings.blocks, dataset.has_volume)?;
        let evaluator = Fvbe::new(&settings.costs, &settings.account)?;
        for (i, strategy) in provided.iter().enumerate() {
            // The error of the catalogue has the name, but a name can be empty.
            catalogue
                .check(strategy)
                .map_err(|e| Error::new(format!("provided strategy {}: {e}", i + 1)))?;
        }

        let (code, engine_check) = build_of(&settings, &dataset)?;
        let state = State::new(&provided);
        let (max, count) = (settings.evolution.max_tested, state.waiting());
        if max > 0 && count as u64 > max {
            return Err(Error::new(format!(
                "setting evolution.max_tested: {max} is less than the {count} different provided \
                 strategies"
            )));
        }

        fs::create_dir_all(dir).map_err(|e| at(dir, e))?;
        let lock = lock(dir)?;
        for name in [RUN, DATABANK] {
            if dir.join(name).exists() {
                return Err(at(dir, "the folder already has a run"));
            }
        }
        let text = settings.to_toml()?;
        let path = dir.join(SETTINGS);
        // Not the file of a run: perhaps the user wrote it, with comments.
        if path.exists() && read(&path)? != text.as_bytes() {
            return Err(at(
                &path,
                "the folder already has other settings, use an empty folder",
            ));
        }
        for name in [PAUSE, STOP] {
            remove(&dir.join(name))?;
        }
        let info = Info {
            seed: settings.seed,
            data,
            data_hash: dataset.hash.clone(),
            settings_hash: hash(text.as_bytes()),
            split: dataset.split.clone(),
            code,
            engine_check,
            created: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64),
        };
        write(&path, text.as_bytes())?;
        write(&dir.join(IDS), &[])?;
        write(&dir.join(CHECKPOINT), &json(&state)?)?;
        write(&dir.join(RUN), &json(&info)?)?;
        Ok(Self {
            ids: open_ids(dir)?,
            dir: dir.into(),
            info,
            settings,
            dataset,
            catalogue,
            evaluator,
            saved: state.generation(),
            state,
            interrupt: Arc::default(),
            _lock: lock,
        })
    }

    /// Opens a run at its last checkpoint. A pause request from before is removed.
    pub fn open(dir: &Path) -> Result<Self> {
        check_run(dir)?;
        let lock = lock(dir)?;
        // Before the data is loaded: a request that comes now is for this process.
        remove(&dir.join(PAUSE))?;
        let info: Info = parse(&dir.join(RUN))?;
        let path = dir.join(SETTINGS);
        let text = read(&path)?;
        if hash(&text) != info.settings_hash {
            return Err(at(
                &path,
                "the settings changed after the start of the run: make a new run",
            ));
        }
        let text = String::from_utf8(text).map_err(|e| at(&path, e))?;
        let settings = Settings::from_toml(&text)?;
        settings.validate()?;

        let mut dataset = load(&info.data, &settings)?;
        // The hash does not hold the borders. Candles added to the final test change nothing in
        // evolution, so they are permitted, but the run keeps the test part of its start.
        dataset.split.test = info.split.test;
        if dataset.hash != info.data_hash || dataset.split != info.split {
            return Err(at(
                &info.data,
                "the training or validation candles changed after the start of the run",
            ));
        }
        if build_of(&settings, &dataset)? != (info.code.clone(), info.engine_check.clone()) {
            return Err(at(
                dir,
                "another version of the program or of the backtester made this run, and its \
                 results can be different: continue it with that version, or make a new run",
            ));
        }
        let catalogue = Catalogue::new(&settings.blocks, dataset.has_volume)?;
        let evaluator = Fvbe::new(&settings.costs, &settings.account)?;

        let mut state: State = parse(&dir.join(CHECKPOINT))?;
        let mut ids = open_ids(dir)?;
        let path = dir.join(IDS);
        let mut bytes = Vec::new();
        Read::by_ref(&mut ids)
            .take(state.ids_in_file().unwrap_or(0) * ID_BYTES)
            .read_to_end(&mut bytes)
            .map_err(|e| at(&path, e))?;
        let known = bytes.as_chunks().0.iter();
        state
            .load_ids(known.map(|id| u64::from_le_bytes(*id)))
            .map_err(|e| at(&path, e))?;
        Ok(Self {
            dir: dir.into(),
            info,
            settings,
            dataset,
            catalogue,
            evaluator,
            saved: state.generation(),
            state,
            ids,
            interrupt: Arc::default(),
            _lock: lock,
        })
    }

    pub fn info(&self) -> &Info {
        &self.info
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// Set it to `true` to pause after the current generation, for example at Ctrl+C.
    pub fn interrupt(&self) -> Arc<AtomicBool> {
        self.interrupt.clone()
    }

    /// The databank exists.
    pub fn is_finished(&self) -> bool {
        self.dir.join(DATABANK).exists()
    }

    /// Makes generations until the end, a pause or a stop. `callback` gets the progress of each
    /// one. There is a checkpoint after the first one, then about every 10 seconds, and always
    /// before this function comes back, also with an error.
    pub fn advance(&mut self, callback: &mut dyn FnMut(&Progress)) -> Result<Outcome> {
        if self.is_finished() {
            return Err(at(&self.dir, "the run is finished, it cannot continue"));
        }
        let result = self.generations(callback);
        // After an error of `step` the state is the one of the last complete generation.
        let saved = if self.saved == self.state.generation() {
            Ok(())
        } else {
            self.checkpoint()
        };
        let outcome = result?;
        saved?;
        Ok(outcome)
    }

    fn generations(&mut self, callback: &mut dyn FnMut(&Progress)) -> Result<Outcome> {
        let mut last_checkpoint: Option<Instant> = None;
        let mut first = true;
        loop {
            if self.state.is_over(&self.settings.evolution) {
                return Ok(Outcome::Done);
            }
            if self.dir.join(STOP).exists() {
                return Ok(Outcome::Stopped);
            }
            if !first {
                // Both are read, so that one pause does not leave the other one behind.
                let requested = remove(&self.dir.join(PAUSE))?;
                if self.interrupt.swap(false, Ordering::Relaxed) || requested {
                    return Ok(Outcome::Paused);
                }
            }
            first = false;
            let progress = step(
                &mut self.state,
                &self.dataset.training,
                &self.evaluator,
                &self.catalogue,
                &self.settings,
            )?;
            // The first one at once: a disk that cannot be written must not cost 10 seconds.
            if last_checkpoint.is_none_or(|t| t.elapsed() >= CHECKPOINT_EVERY) {
                self.checkpoint()?;
                last_checkpoint = Some(Instant::now());
            }
            callback(&progress);
        }
    }

    fn checkpoint(&mut self) -> Result<()> {
        if let Some(all) = self.state.ids_in_file() {
            let new = self.state.unsaved_ids();
            let saved = all - new.len() as u64;
            let bytes: Vec<u8> = new.iter().flat_map(|id| id.to_le_bytes()).collect();
            append(&mut self.ids, saved * ID_BYTES, &bytes)
                .map_err(|e| at(&self.dir.join(IDS), e))?;
        }
        write(&self.dir.join(CHECKPOINT), &json(&self.state)?)?;
        self.state.ids_saved();
        self.saved = self.state.generation();
        Ok(())
    }

    /// Validates the archive and writes the databank. This is the first use of the validation
    /// candles, so evolution must be over: done, or stopped by the user.
    pub fn finish(&self) -> Result<Databank> {
        if self.is_finished() {
            return Err(at(&self.dir, "the run is finished already"));
        }
        let (made, all) = (self.state.generation(), self.settings.evolution.generations);
        if !self.state.is_over(&self.settings.evolution) && !self.dir.join(STOP).exists() {
            return Err(at(
                &self.dir,
                format!("evolution is at generation {made} of {all}: continue it or stop it"),
            ));
        }
        let databank = databank::build(
            self.state.archive(),
            self.state.counters(),
            &self.dataset,
            &self.evaluator,
            &self.settings,
        )?;
        let path = self.dir.join(DATABANK);
        let text = serde_json::to_vec_pretty(&databank).map_err(|e| at(&path, e))?;
        write(&path, &text)?;
        Ok(databank)
    }
}

/// `true` if a process has this run open.
pub fn is_running(dir: &Path) -> Result<bool> {
    check_run(dir)?;
    let path = dir.join(LOCK);
    let file = match File::open(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        file => file.map_err(|e| at(&path, e))?,
    };
    // Shared: two checks at the same time do not take each other for the run.
    match file.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(at(&path, e)),
    }
}

/// Asks the process of this run to pause after its current generation.
pub fn request_pause(dir: &Path) -> Result<()> {
    request(dir, PAUSE)
}

/// Ends the evolution of this run after its current generation. It cannot continue after this,
/// only finish.
pub fn request_stop(dir: &Path) -> Result<()> {
    request(dir, STOP)
}

fn request(dir: &Path, name: &str) -> Result<()> {
    check_run(dir)?;
    if dir.join(DATABANK).exists() {
        return Err(at(dir, "the run is finished already"));
    }
    write(&dir.join(name), &[])
}

/// `code` and `engine_check` of [`Info`], the same as in the results of the experiments.
fn build_of(settings: &Settings, dataset: &Dataset) -> Result<(String, String)> {
    let bench = Bench {
        settings: settings.clone(),
        catalogue: Catalogue::new(&settings.blocks, dataset.has_volume)?,
        evaluator: Fvbe::new(&settings.costs, &settings.account)?,
    };
    let setup = bench.setup(dataset)?;
    Ok((setup.code, setup.engine_check))
}

fn check_run(dir: &Path) -> Result<()> {
    if dir.join(RUN).exists() {
        Ok(())
    } else {
        Err(at(dir, "there is no run in this folder"))
    }
}

pub(crate) fn at(path: &Path, problem: impl Display) -> Error {
    Error::new(format!("{}: {problem}", path.display()))
}

pub(crate) fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn lock(dir: &Path) -> Result<File> {
    let path = dir.join(LOCK);
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| at(&path, e))?;
    // [`is_running`] has the lock for a moment: that is not another run. About 100 ms.
    for _ in 0..20 {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => sleep(Duration::from_millis(5)),
            Err(TryLockError::Error(e)) => return Err(at(&path, e)),
        }
    }
    Err(at(dir, "another process uses this run"))
}

pub(crate) fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|e| at(path, e))
}

fn json(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|e| Error::new(format!("run folder: {e}")))
}

fn parse<T: for<'a> Deserialize<'a>>(path: &Path) -> Result<T> {
    serde_json::from_slice(&read(path)?).map_err(|e| at(path, e))
}

/// `true` if the file was there.
fn remove(path: &Path) -> Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(at(path, e)),
    }
}

/// The file has the old content or the new content after a crash, never a part of it.
pub(crate) fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let replace = || {
        let mut file = File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        // The new name must be on the disk too. Only Unix can sync a folder.
        #[cfg(unix)]
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            File::open(dir)?.sync_all()?;
        }
        Ok(())
    };
    replace().map_err(|e: std::io::Error| at(path, e))
}

fn open_ids(dir: &Path) -> Result<File> {
    let path = dir.join(IDS);
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|e| at(&path, e))
}

/// Writes the bytes at `position`. What comes after them stays: the checkpoint on the disk can
/// need it, and if not, nobody reads it.
fn append(file: &mut File, position: u64, bytes: &[u8]) -> std::io::Result<()> {
    file.seek(SeekFrom::Start(position))?;
    file.write_all(bytes)?;
    file.sync_data()
}

#[cfg(test)]
mod tests {
    use std::ops::Range;
    use std::sync::Mutex;

    use super::*;
    use crate::evaluator::Evaluator;
    use crate::{Candles, Metrics};

    /// The real evaluator with a clock.
    struct Timed(Fvbe, Mutex<Duration>);

    impl Evaluator for Timed {
        fn metrics(
            &self,
            candles: &Candles,
            strategies: &[Strategy],
            windows: &[Range<usize>],
        ) -> Result<Vec<Vec<Metrics>>> {
            let start = Instant::now();
            let result = self.0.metrics(candles, strategies, windows);
            *self.1.lock().unwrap() += start.elapsed();
            result
        }

        fn detail(
            &self,
            candles: &Candles,
            strategy: &Strategy,
            window: Range<usize>,
        ) -> Result<fvbe_engine::Detail> {
            self.0.detail(candles, strategy, window)
        }
    }

    /// The checkpoint must not be newer than the ids: the run could not be opened.
    #[test]
    fn without_the_ids_there_is_no_new_checkpoint() {
        let folder = std::env::temp_dir().join(format!("tquimera-order-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let (data, dir) = (folder.join("data.csv"), folder.join("run"));
        let candles = fvbe_engine::data::synthetic(2400, 3);
        fvbe_engine::data::write_csv(&candles, File::create(&data).unwrap()).unwrap();
        let mut settings = Settings::default();
        settings.split.period_months = 1;
        settings.evolution.generations = 3;
        let dataset = load(&data, &settings).unwrap();
        let mut run = Run::create(&dir, &data, dataset, settings, Vec::new()).unwrap();
        run.interrupt.store(true, Ordering::Relaxed);
        assert_eq!(run.advance(&mut |_| ()).unwrap(), Outcome::Paused);

        // Open only to read, so that the write fails.
        run.ids = File::open(dir.join(IDS)).unwrap();
        let error = run.advance(&mut |_| ()).unwrap_err().0;
        assert!(error.contains(IDS), "{error}");
        drop(run);
        let run = Run::open(&dir).unwrap();
        assert_eq!(run.state.generation(), 1);
        drop(run);
        fs::remove_dir_all(&folder).unwrap();
    }

    /// If the sync of the folder fails after the rename, the checkpoint on the disk is the new one,
    /// but the next try writes the same ids again: until then the file must keep them.
    #[test]
    fn the_file_of_the_ids_never_gets_shorter() {
        let path = std::env::temp_dir().join(format!("tquimera-ids-{}", std::process::id()));
        fs::write(&path, [1; 24]).unwrap();
        let mut file = OpenOptions::new().write(true).open(&path).unwrap();
        append(&mut file, 8, &[2; 8]).unwrap();
        let mut expected = [1; 24];
        expected[8..16].fill(2);
        assert_eq!(fs::read(&path).unwrap(), expected);
        append(&mut file, 16, &[3; 16]).unwrap();
        assert_eq!(fs::read(&path).unwrap().len(), 32);
        fs::remove_file(&path).unwrap();
    }

    /// `cargo test --release -p tquimera --lib -- --ignored --nocapture time_of`
    #[test]
    #[ignore = "a measurement"]
    fn time_of_a_generation_and_of_a_checkpoint() {
        let folder = std::env::temp_dir().join(format!("tquimera-time-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let data = folder.join("data.csv");
        // 35,000 candles in training.
        let candles = fvbe_engine::data::synthetic(58_334, 3);
        fvbe_engine::data::write_csv(&candles, File::create(&data).unwrap()).unwrap();
        let settings = Settings::default();
        let dataset = load(&data, &settings).unwrap();
        let mut run =
            Run::create(&folder.join("run"), &data, dataset, settings, Vec::new()).unwrap();
        println!("training candles: {}", run.dataset.training.candles.len());
        println!("periods: {}", run.dataset.training.windows.len());
        let timed = Timed(run.evaluator, Mutex::default());
        let mut generation = || {
            *timed.1.lock().unwrap() = Duration::ZERO;
            let start = Instant::now();
            step(
                &mut run.state,
                &run.dataset.training,
                &timed,
                &run.catalogue,
                &run.settings,
            )
            .unwrap();
            let (all, evaluation) = (start.elapsed(), *timed.1.lock().unwrap());
            let start = Instant::now();
            run.checkpoint().unwrap();
            let checkpoint = start.elapsed();
            println!(
                "generation {}: tested {}, evaluation {evaluation:.1?}, other {:.1?}, \
                 checkpoint {checkpoint:.1?}",
                run.state.generation(),
                run.state.counters().tested,
                all - evaluation,
            );
        };
        for _ in 0..12 {
            generation();
        }

        // 1,000,000 ids that are on the disk already.
        let ids = (1..=1_000_000u64).map(|i| i.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let bytes: Vec<u8> = ids.clone().flat_map(u64::to_le_bytes).collect();
        let mut state = serde_json::to_value(&run.state).unwrap();
        state["counters"]["distinct"] = 1_000_000.into();
        run.state = serde_json::from_value(state).unwrap();
        run.state.load_ids(ids).unwrap();
        append(&mut run.ids, 0, &bytes).unwrap();
        println!("with 1,000,000 ids:");
        for _ in 0..5 {
            let timed = Timed(run.evaluator, Mutex::default());
            step(
                &mut run.state,
                &run.dataset.training,
                &timed,
                &run.catalogue,
                &run.settings,
            )
            .unwrap();
            let start = Instant::now();
            let size = json(&run.state).unwrap().len();
            let text = start.elapsed();
            let start = Instant::now();
            run.checkpoint().unwrap();
            println!(
                "checkpoint {:.1?}, of it {text:.1?} for {size} bytes of JSON",
                start.elapsed()
            );
        }
        let dir = run.dir.clone();
        drop(run);
        let start = Instant::now();
        Run::open(&dir).unwrap();
        println!("open {:.1?}", start.elapsed());
        fs::remove_dir_all(&folder).unwrap();
    }
}
