//! The command-line tool. Each command is one function; `report` makes the text.
mod experiment;
mod report;

use std::collections::HashSet;
use std::fs;
use std::io::{self, ErrorKind, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Instant;

use clap::{Parser, Subcommand};
use tquimera::blocks::Catalogue;
use tquimera::data::load;
use tquimera::databank::Databank;
use tquimera::evaluator::Fvbe;
use tquimera::evolution::{Progress, State};
use tquimera::formula;
use tquimera::run::{is_running, request_pause, request_stop, Info, Outcome, Run};
use tquimera::{Error, Result, Settings, Strategy};

/// Evolves trading strategies on a part of the data and checks them on another part.
#[derive(Parser)]
#[command(name = "tquimera", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print a settings file with all the defaults, ready to edit.
    Settings,
    /// Show the parts of the data: training, validation and final test.
    Split {
        /// CSV file of candles.
        #[arg(long)]
        data: PathBuf,
        /// Settings file. Without it, the defaults.
        #[arg(long)]
        settings: Option<PathBuf>,
    },
    /// Start a new run.
    Run(RunArgs),
    /// Ask a running run to save and end after its current generation.
    Pause {
        /// Run folder.
        dir: PathBuf,
    },
    /// End the search of a run for good and write its databank.
    Stop {
        /// Run folder.
        dir: PathBuf,
    },
    /// Continue a paused run.
    Resume {
        /// Run folder.
        dir: PathBuf,
    },
    /// Show the results of a run, or its state if it is not finished.
    Show {
        /// Run folder.
        dir: PathBuf,
        /// Only the best N strategies.
        #[arg(long, value_name = "N")]
        top: Option<usize>,
        /// All about one strategy.
        #[arg(long, conflicts_with = "top")]
        id: Option<String>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// The proof experiments: evolution against random, and prices with nothing to find.
    #[command(subcommand)]
    Experiment(experiment::Command),
}

#[derive(clap::Args)]
struct RunArgs {
    /// CSV file of candles.
    #[arg(long)]
    data: PathBuf,
    /// Run folder to make.
    #[arg(long)]
    out: PathBuf,
    /// Settings file. Without it, the defaults.
    #[arg(long)]
    settings: Option<PathBuf>,
    /// JSON file with one strategy or a list, to add to the first generation.
    #[arg(long)]
    strategies: Option<PathBuf>,
    /// Use this seed, not the one of the settings.
    #[arg(long)]
    seed: Option<u64>,
    /// Start without the question.
    #[arg(long)]
    yes: bool,
}

fn main() -> ExitCode {
    // A usage error ends here, with code 2.
    let result = match Cli::parse().command {
        Command::Settings => settings(),
        Command::Split { data, settings } => split(&data, settings.as_deref()),
        Command::Run(args) => start(args),
        Command::Pause { dir } => pause(&dir),
        Command::Stop { dir } => stop(&dir),
        Command::Resume { dir } => resume(&dir),
        Command::Show { dir, top, id, json } => show(&dir, top, id.as_deref(), json),
        Command::Experiment(command) => experiment::experiment(command),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // Not `eprintln!`, which panics if stderr is closed.
            let _ = writeln!(io::stderr(), "error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn settings() -> Result<()> {
    print(&report::settings_file()?)
}

fn split(data: &Path, settings: Option<&Path>) -> Result<()> {
    let settings = read_settings(settings)?;
    settings.validate()?;
    let dataset = load(data, &settings)?;
    print(&report::split(data, &dataset))
}

/// The command `run`. Everything that can be wrong is checked before the question.
fn start(args: RunArgs) -> Result<()> {
    let mut settings = read_settings(args.settings.as_deref())?;
    if let Some(seed) = args.seed {
        settings.seed = seed;
    }
    settings.validate()?;
    let provided = match &args.strategies {
        Some(path) => read_strategies(path)?,
        None => Vec::new(),
    };
    let out = &args.out;
    if ["run.json", "databank.json"]
        .iter()
        .any(|f| out.join(f).exists())
    {
        return Err(at(
            out,
            "the folder already has a run: use resume or show, or another folder",
        ));
    }
    // As `Run::create` does, but before the question. Two equal strategies count as one.
    let max = settings.evolution.max_tested;
    let count = provided
        .iter()
        .map(formula::id)
        .collect::<HashSet<_>>()
        .len();
    if max > 0 && count as u64 > max {
        return Err(Error::new(format!(
            "setting evolution.max_tested: {max} is less than the {count} different provided \
             strategies"
        )));
    }
    let dataset = load(&args.data, &settings)?;
    let catalogue = Catalogue::new(&settings.blocks, dataset.has_volume)?;
    Fvbe::new(&settings.costs, &settings.account)?;
    for (i, strategy) in provided.iter().enumerate() {
        catalogue
            .check(strategy)
            .map_err(|e| Error::new(format!("provided strategy {}: {e}", i + 1)))?;
    }

    print(&report::split(&args.data, &dataset))?;
    print(&report::main_settings(&settings, provided.len()))?;
    print(&format!("Run folder: {}\n", out.display()))?;
    if !args.yes && !confirmed()? {
        return print("Nothing started.\n");
    }
    // The data that was shown, not the file again: it can grow while the question is open.
    drive(
        Run::create(out, &args.data, dataset, settings, provided)?,
        out,
    )
}

/// The message says what happens in the state of the run: a request alone does not tell it.
fn pause(dir: &Path) -> Result<()> {
    // Before the request: a fast process can obey it and end at once.
    let running = is_running(dir)?;
    request_pause(dir)?;
    let stopped = dir.join("stop").exists();
    let over = stopped || search_is_over(dir)?;
    let resume = command("resume", dir);
    print(&match (running, over) {
        (true, false) => "Pause requested. The run saves and ends after its current generation; \
                          after the last one it writes the databank.\n"
            .into(),
        (true, true) => "There is nothing to pause: the search is over, and the run writes its \
                         databank.\n"
            .into(),
        (false, false) => {
            format!("No process runs this run: it is saved already.\nContinue with: {resume}\n")
        }
        (false, true) => format!(
            "No process runs this run, and its search is over: it cannot continue.\n\
             Write the databank with: {resume}\n"
        ),
    })
}

/// A run without a process is finished here, so that a stop never waits for a `resume`.
fn stop(dir: &Path) -> Result<()> {
    // First the request: a process that runs now or starts now obeys it.
    request_stop(dir)?;
    print("Stop requested.\n")?;
    if is_running(dir)? {
        // True also while it loads its data or validates, when no generation runs.
        return print("The running process writes the databank when its current step is done.\n");
    }
    let run = Run::open(dir).map_err(|e| {
        Error::new(format!(
            "{e}\nThe stop is recorded. After the problem is solved, `{}` writes the databank.",
            command("resume", dir)
        ))
    })?;
    if run.is_finished() {
        return print(&format!(
            "The run is finished. See: {}\n",
            command("show", dir)
        ));
    }
    print("No process runs this run: the databank is made now.\n")?;
    finish(&run, dir, &AtomicU8::new(SEARCHING))
}

fn resume(dir: &Path) -> Result<()> {
    let run = Run::open(dir)?;
    if run.is_finished() {
        return Err(at(
            dir,
            format!(
                "the run is finished already, see `{}`",
                command("show", dir)
            ),
        ));
    }
    print(&format!(
        "Resuming at generation {} of {}.\n",
        run.state().generation(),
        run.settings().evolution.generations
    ))?;
    drive(run, dir)
}

fn show(dir: &Path, top: Option<usize>, id: Option<&str>, json: bool) -> Result<()> {
    let path = dir.join("databank.json");
    if !path.exists() {
        let Some(id) = id else {
            return show_state(dir, json);
        };
        if !dir.join("run.json").exists() {
            return Err(at(dir, "there is no run in this folder"));
        }
        return Err(at(
            dir,
            format!(
                "strategy {id}: the run is not finished, so there is no strategy to show yet. \
                 See `{}`",
                command("show", dir)
            ),
        ));
    }
    let bytes = fs::read(&path).map_err(|e| at(&path, e))?;
    let mut databank: Databank = serde_json::from_slice(&bytes).map_err(|e| at(&path, e))?;

    if let Some(id) = id {
        let Some(record) = databank.strategies.iter().find(|r| r.id == id) else {
            let why = databank.failed_validation.iter().find(|r| r.id == id);
            let why = why.map_or(String::new(), |r| {
                format!(": it failed validation. {}", r.reasons.join(" "))
            });
            return Err(at(
                dir,
                format!("strategy {id} is not in the databank{why}"),
            ));
        };
        return if json {
            print_json(record)
        } else {
            print(&report::record(record))
        };
    }
    if json {
        return match top {
            // The file as it is.
            None => print(&String::from_utf8_lossy(&bytes)).and_then(|()| print("\n")),
            Some(n) => {
                databank.strategies.truncate(n);
                print_json(&databank)
            }
        };
    }
    print(&report::ranking(&databank, top))?;
    let state: State = read_json(&dir.join("checkpoint.json"))?;
    print(&report::provided(state.provided()))?;
    print(&details_hint(dir))
}

/// Reads the files of the run without the lock, so it also works while the run works.
fn show_state(dir: &Path, json: bool) -> Result<()> {
    let info = dir.join("run.json");
    if !info.exists() {
        return Err(at(dir, "there is no run in this folder"));
    }
    let info: Info = read_json(&info)?;
    let (settings, state) = saved(dir)?;

    let generations = settings.evolution.generations;
    // A process has the lock; else the files tell why nobody works.
    let status = if is_running(dir)? {
        "running"
    } else if dir.join("stop").exists() {
        "stopped"
    } else if state.is_over(&settings.evolution) {
        "evolution done"
    } else {
        "paused"
    };
    let best = state.archive().first().map(|i| i.score);
    if json {
        return print_json(&serde_json::json!({
            "state": status,
            "generation": state.generation(),
            "generations": generations,
            "counters": state.counters(),
            "archive": state.archive().len(),
            "best_score": best,
            "provided": state.provided(),
            "data": info.data,
        }));
    }
    let next = match status {
        "running" => format!(
            "Pause it with: {}\nEnd it with:   {}\n",
            command("pause", dir),
            command("stop", dir)
        ),
        "paused" => format!(
            "Continue with: {}\nEnd it with:   {}\n",
            command("resume", dir),
            command("stop", dir)
        ),
        _ => format!("Write the databank with: {}\n", command("resume", dir)),
    };
    let counters = state.counters();
    print(&format!(
        "Run folder: {}\nData: {}\nState: {status}, generation {} of {generations}. Not finished: \
         there are no results yet.\nTested {} strategies ({} different, {} passed the \
         training filter).\nArchive: {}, best training score {}.\n{}{next}",
        dir.display(),
        info.data.display(),
        state.generation(),
        counters.tested,
        counters.distinct,
        counters.passed,
        state.archive().len(),
        report::number(best, 3),
        report::provided(state.provided()),
    ))
}

/// The settings and the last checkpoint of a run, read without the lock.
fn saved(dir: &Path) -> Result<(Settings, State)> {
    let path = dir.join("settings.toml");
    let text = fs::read_to_string(&path).map_err(|e| at(&path, e))?;
    Ok((
        Settings::from_toml(&text)?,
        read_json(&dir.join("checkpoint.json"))?,
    ))
}

fn search_is_over(dir: &Path) -> Result<bool> {
    let (settings, state) = saved(dir)?;
    Ok(state.is_over(&settings.evolution))
}

/// What the process of a run does now, for the message of Ctrl+C.
const SEARCHING: u8 = 0;
const VALIDATING: u8 = 1;
/// All is on the disk; only text is left to print.
const SAVED: u8 = 2;

/// Makes the generations of an open run, then its databank, unless it pauses.
fn drive(mut run: Run, dir: &Path) -> Result<()> {
    let phase = Arc::new(AtomicU8::new(SEARCHING));
    on_ctrl_c(run.interrupt(), phase.clone(), command("resume", dir))?;
    let mut meter = Meter::new(run.state().counters().tested);
    let outcome = run.advance(&mut |progress| meter.show(progress));
    meter.end();
    let outcome = outcome?;
    let at_generation = format!(
        "at generation {} of {}",
        run.state().generation(),
        run.settings().evolution.generations
    );
    match outcome {
        Outcome::Paused => {
            phase.store(SAVED, Ordering::Relaxed);
            print(&format!(
                "Paused {at_generation}. The run is saved.\nContinue with: {}\n",
                command("resume", dir)
            ))
        }
        Outcome::Stopped => {
            print(&format!("Stopped {at_generation}.\n"))?;
            finish(&run, dir, &phase)
        }
        Outcome::Done => finish(&run, dir, &phase),
    }
}

fn finish(run: &Run, dir: &Path, phase: &AtomicU8) -> Result<()> {
    phase.store(VALIDATING, Ordering::Relaxed);
    // A Ctrl+C that no pause used: its message spoke of a save, not of this.
    if run.interrupt().load(Ordering::Relaxed) {
        print("The search is over: there is nothing to pause.\n")?;
    }
    print("Validating the best strategies.\n")?;
    let databank = run.finish()?;
    phase.store(SAVED, Ordering::Relaxed);
    print(&report::ranking(&databank, None))?;
    print(&report::provided(run.state().provided()))?;
    print(&details_hint(dir))
}

/// The first Ctrl+C pauses the search. The second one quits now: that is safe, because each file
/// of the run is replaced in one step.
fn on_ctrl_c(interrupt: Arc<AtomicBool>, phase: Arc<AtomicU8>, resume: String) -> Result<()> {
    let pressed = AtomicBool::new(false);
    ctrlc::set_handler(move || {
        if pressed.swap(true, Ordering::Relaxed) {
            let _ = writeln!(io::stderr(), "\nQuit. To go on with this run: {resume}");
            std::process::exit(1);
        }
        interrupt.store(true, Ordering::Relaxed);
        let now = match phase.load(Ordering::Relaxed) {
            SEARCHING => "the run saves after this generation.",
            VALIDATING => {
                "the search is over, so there is nothing to pause: the databank is being made."
            }
            _ => "the run is saved already.",
        };
        let _ = writeln!(
            io::stderr(),
            "\nCtrl+C: {now} Press Ctrl+C again to quit now."
        );
    })
    .map_err(|e| Error::new(format!("Ctrl+C handler: {e}")))
}

/// One progress line for each generation, rewritten in place on a terminal.
struct Meter {
    live: bool,
    /// Time and number of tests at the line before, for the speed.
    last: Instant,
    tested: u64,
    /// Length of the line on the screen.
    width: usize,
}

impl Meter {
    fn new(tested: u64) -> Self {
        Self {
            live: io::stdout().is_terminal(),
            last: Instant::now(),
            tested,
            width: 0,
        }
    }

    fn show(&mut self, p: &Progress) {
        let seconds = self.last.elapsed().as_secs_f64().max(1e-6);
        let speed = (p.counters.tested - self.tested) as f64 / seconds;
        self.last = Instant::now();
        self.tested = p.counters.tested;
        let line = format!(
            "generation {}/{}  tested {}  best {:.3}  archive {} (best {})  restart {}  {speed:.0} tests/s",
            p.generation,
            p.generations,
            p.counters.tested,
            p.best,
            p.archive,
            report::number(p.archive_best, 3),
            p.restarts,
        );
        // A reader that is gone must not end the run: errors are ignored.
        let mut out = io::stdout().lock();
        let _ = if self.live {
            write!(out, "\r{line:<width$}", width = self.width).and_then(|()| out.flush())
        } else {
            writeln!(out, "{line}")
        };
        self.width = line.len();
    }

    fn end(&self) {
        if self.live && self.width > 0 {
            let _ = writeln!(io::stdout());
        }
    }
}

fn confirmed() -> Result<bool> {
    if !io::stdin().is_terminal() {
        return Err(Error::new(
            "there is no terminal to confirm the start: use --yes. Nothing started.",
        ));
    }
    // On stderr, so that it shows also when the output goes to a file.
    let _ = write!(io::stderr(), "Start the run? [y/N] ");
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|e| Error::new(format!("input: {e}")))?;
    let answer = answer.trim().to_ascii_lowercase();
    Ok(answer == "y" || answer == "yes")
}

fn read_settings(path: Option<&Path>) -> Result<Settings> {
    let Some(path) = path else {
        return Ok(Settings::default());
    };
    let text = fs::read_to_string(path).map_err(|e| at(path, e))?;
    Settings::from_toml(&text).map_err(|e| at(path, e))
}

/// One strategy or a list, in the JSON format of the engine.
fn read_strategies(path: &Path) -> Result<Vec<Strategy>> {
    let text = fs::read_to_string(path).map_err(|e| at(path, e))?;
    let text = text.trim_start_matches('\u{feff}');
    // Not an untagged enum: its error would not say what is wrong.
    if text.trim_start().starts_with('[') {
        serde_json::from_str(text)
    } else {
        serde_json::from_str(text).map(|one| vec![one])
    }
    .map_err(|e| at(path, e))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = fs::read(path).map_err(|e| at(path, e))?;
    serde_json::from_slice(&bytes).map_err(|e| at(path, e))
}

/// `println!` panics when the reader is gone, for example with `| head`.
fn print(text: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => Err(Error::new(format!("output: {e}"))),
        _ => Ok(()),
    }
}

fn print_json(value: &impl serde::Serialize) -> Result<()> {
    let text = serde_json::to_string_pretty(value).map_err(|e| Error::new(e.to_string()))?;
    print(&(text + "\n"))
}

fn details_hint(dir: &Path) -> String {
    format!(
        "\nAll about one strategy: {} --id <id>\n",
        command("show", dir)
    )
}

/// A command that the user can copy into a shell.
fn command(name: &str, dir: &Path) -> String {
    let dir = dir.display().to_string();
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+".contains(c);
    if !dir.is_empty() && dir.chars().all(plain) {
        format!("tquimera {name} {dir}")
    } else {
        format!("tquimera {name} '{}'", dir.replace('\'', r"'\''"))
    }
}

fn at(path: &Path, problem: impl std::fmt::Display) -> Error {
    Error::new(format!("{}: {problem}", path.display()))
}
