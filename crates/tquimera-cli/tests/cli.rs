//! The real binary on small synthetic data.
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdout, Command, Output, Stdio};

use serde_json::Value;
use tquimera::databank::{Databank, Record};
use tquimera::types::Method;
use tquimera::Settings;

const BINARY: &str = env!("CARGO_BIN_EXE_tquimera");

/// Small, but with migrations and restarts, and with a databank that is not empty.
const SETTINGS: &str = "
seed = 7
[split]
period_months = 1
[score]
min_trades_per_period = 5
[training_filter]
min_trades = 10
max_drawdown_percent = 60.0
[validation_filter]
min_trades = 1
max_drawdown_percent = 60.0
[evolution]
islands = 3
population = 30
generations = 150
elite = 3
migration_interval = 2
migrants = 2
restart_after = 3
archive = 60
[databank]
size = 5
";

/// The folder of one test, with the data and the settings; removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("tquimera-cli-{}-{name}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let folder = Self(path);
        // 200 days of hourly candles: 120 of training (4 periods), 40 of validation, 40 of test.
        folder.write_candles(4800);
        folder.write("settings.toml", SETTINGS);
        folder
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.join(name), text).unwrap();
    }

    fn write_candles(&self, count: usize) {
        let candles = fvbe_engine::data::synthetic(count, 5);
        let file = fs::File::create(self.0.join("data.csv")).unwrap();
        fvbe_engine::data::write_csv(&candles, file).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).unwrap()
    }

    fn exists(&self, name: &str) -> bool {
        self.0.join(name).exists()
    }

    fn databank(&self, run: &str) -> Databank {
        serde_json::from_str(&self.read(&format!("{run}/databank.json"))).unwrap()
    }

    /// The binary with this folder as the current one, and without a terminal.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(BINARY);
        command.args(args).current_dir(&self.0).stdin(Stdio::null());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        let output = self.command(args).output().unwrap();
        assert!(!text(&output.stderr).contains("panicked"), "{output:?}");
        output
    }

    /// Exit code 0; gives the output.
    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        text(&output.stdout)
    }

    /// Exit code 1; gives the message.
    fn refused(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        let message = text(&output.stderr);
        assert!(message.starts_with("error: "), "{message}");
        message
    }

    fn start(&self, out: &str, settings: &str) -> String {
        self.ok(&[
            "run",
            "--data",
            "data.csv",
            "--out",
            out,
            "--settings",
            settings,
            "--yes",
        ])
    }

    /// A process that works while the test goes on.
    fn process(&self, args: &[&str]) -> Running {
        let mut child = self
            .command(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let stderr = BufReader::new(child.stderr.take().unwrap());
        Running {
            child,
            stdout,
            stderr,
        }
    }

    /// A run that works now: it has made at least one generation.
    fn spawn(&self, out: &str, settings: &str) -> Running {
        let mut running = self.process(&[
            "run",
            "--data",
            "data.csv",
            "--out",
            out,
            "--settings",
            settings,
            "--yes",
        ]);
        running.wait_for("generation 1/");
        running
    }

    #[cfg(unix)]
    fn fifo(&self, name: &str) {
        let status = Command::new("mkfifo")
            .arg(self.0.join(name))
            .status()
            .unwrap();
        assert!(status.success());
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Running {
    child: Child,
    stdout: BufReader<ChildStdout>,
    stderr: BufReader<ChildStderr>,
}

impl Running {
    #[cfg(unix)]
    fn ctrl_c(&self) {
        let status = Command::new("kill")
            .args(["-INT", &self.child.id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// Reads the output up to a line that has `text`.
    fn wait_for(&mut self, text: &str) {
        wait_for(&mut self.stdout, text);
    }

    /// Ctrl+C, and the message about it.
    #[cfg(unix)]
    fn ctrl_c_message(&mut self) -> String {
        self.ctrl_c();
        wait_for(&mut self.stderr, "Press Ctrl+C again")
    }

    /// Exit code, the rest of the output and of the errors.
    fn end(mut self) -> (Option<i32>, String, String) {
        let (mut out, mut errors) = (String::new(), String::new());
        self.stdout.read_to_string(&mut out).unwrap();
        self.stderr.read_to_string(&mut errors).unwrap();
        let code = self.child.wait().unwrap().code();
        assert!(!errors.contains("panicked"), "{errors}");
        (code, out, errors)
    }
}

/// The first line that has `text`.
fn wait_for(lines: &mut impl BufRead, text: &str) -> String {
    loop {
        let mut line = String::new();
        assert!(lines.read_line(&mut line).unwrap() > 0, "no \"{text}\"");
        if line.contains(text) {
            return line;
        }
    }
}

impl Drop for Running {
    /// Only for a test that fails: the process must not stay.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn assert_narrow(output: &str) {
    for line in output.lines() {
        // Paths of the test folder can be long.
        assert!(line.len() <= 120 || line.contains("tquimera"), "{line}");
    }
}

fn money(value: f64) -> String {
    format!("{value:.2}")
}

/// The text without its line breaks and columns.
fn words(output: &str) -> String {
    output.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The words of the first line that starts with `start`.
fn fields(output: &str, start: &str) -> Vec<String> {
    let line = output.lines().find(|l| l.starts_with(start)).unwrap();
    line.split_whitespace().map(String::from).collect()
}

#[test]
fn a_complete_flow() {
    let folder = Folder::new("flow");

    let settings = folder.ok(&["settings"]);
    assert_eq!(Settings::from_toml(&settings).unwrap(), Settings::default());
    assert!(settings.contains("# The costs of your broker"));
    assert_narrow(&settings);

    let split = folder.ok(&["split", "--data", "data.csv", "--settings", "settings.toml"]);
    // The candles are hourly from 2020-01-01.
    for part in [
        "training        2020-01-01  2020-04-29       2880",
        "  period 4      2020-04-01  2020-04-29",
        "validation      2020-04-30  2020-06-08        960",
        "final test      2020-06-09  2020-07-18        960",
        "The final test is not used",
    ] {
        assert!(split.contains(part), "{part}\n{split}");
    }
    assert_narrow(&split);

    let out = folder.start("run", "settings.toml");
    for part in [
        &split[split.find("part").unwrap()..],
        "ALL COSTS ARE 0",
        "3 islands x 30 strategies, 150 generations",
        "generation 150/150  tested ",
        "Databank: ",
    ] {
        assert!(out.contains(part), "{part}\n{out}");
    }
    let databank = folder.databank("run");
    assert!(databank.strategies.len() >= 2, "a databank to show");

    let show = folder.ok(&["show", "run"]);
    assert!(out.contains(show.trim()), "the run ends with the table");
    assert!(show.contains(&format!("Tested {} strategies", databank.counters.tested)));
    for record in &databank.strategies {
        assert!(show.contains(&record.id), "{show}");
    }
    assert_narrow(&show);
    let top = folder.ok(&["show", "run", "--top", "1"]);
    assert!(top.contains(&databank.strategies[0].id));
    assert!(!top.contains(&databank.strategies[1].id), "{top}");

    let best = &databank.strategies[0];
    let one = folder.ok(&["show", "run", "--id", &best.id]);
    for part in [
        "Rules:",
        "ENTRY",
        "SL ",
        "Formula:",
        "Origin: ",
        "buy and hold",
        "period 4 ",
        "validation 2020-04-30 2020-06-08",
    ] {
        assert!(one.contains(part), "{part}\n{one}");
    }
    // Each number in its column.
    let v = &best.validation;
    let row = fields(&one, "validation");
    assert_eq!(row[3], money(v.metrics.net_profit), "{row:?}");
    let expected = [
        v.metrics.trades.to_string(),
        v.long.trades.to_string(),
        money(v.long.net_profit),
        v.short.trades.to_string(),
        money(v.short.net_profit),
        money(v.buy_and_hold.net_profit),
    ];
    assert_eq!(row[7..13], expected, "{row:?}");
    let row = fields(&show, "   1  ");
    let trades: u32 = best.training.iter().map(|p| p.metrics.trades).sum();
    let net: f64 = best.training.iter().map(|p| p.metrics.net_profit).sum();
    assert_eq!(row[1], best.id);
    assert_eq!(
        [&row[3], &row[4], &row[6], &row[7]],
        [
            &trades.to_string(),
            &money(net),
            &v.metrics.trades.to_string(),
            &money(v.metrics.net_profit)
        ],
        "{row:?}"
    );
    assert_narrow(&one);

    let json = folder.ok(&["show", "run", "--json"]);
    assert_eq!(json.trim_end(), folder.read("run/databank.json").trim_end());
    let json = folder.ok(&["show", "run", "--json", "--top", "1"]);
    let cut: Databank = serde_json::from_str(&json).unwrap();
    assert_eq!(cut.strategies, databank.strategies[..1]);
    let json = folder.ok(&["show", "run", "--json", "--id", &best.id]);
    assert_eq!(&serde_json::from_str::<Record>(&json).unwrap(), best);
    let message = folder.refused(&["show", "run", "--id", "nothing"]);
    assert!(message.contains("not in the databank"), "{message}");

    // The best one as a provided strategy, alone and in a list, with another seed.
    folder.write(
        "short.toml",
        &SETTINGS.replace("generations = 150", "generations = 1"),
    );
    let one = serde_json::to_string(&best.strategy).unwrap();
    for (name, strategies) in [("one", one.clone()), ("list", format!("[{one}]"))] {
        folder.write("strategies.json", &strategies);
        let out = folder.ok(&[
            "run",
            "--data",
            "data.csv",
            "--out",
            name,
            "--settings",
            "short.toml",
            "--strategies",
            "strategies.json",
            "--seed",
            "99",
            "--yes",
        ]);
        assert!(out.contains("provided           1 strategies"), "{out}");
        for output in [out, folder.ok(&["show", name])] {
            let output = words(&output);
            let line = format!("Provided strategies: {} score ", best.id);
            assert!(output.contains(&line), "{output}");
            assert!(output.contains("| passed the training filter"), "{output}");
        }
        let databank = folder.databank(name);
        assert_eq!(databank.seed, 99);
        let first = &databank.strategies[0];
        assert_eq!(first.id, best.id);
        assert_eq!(first.origin.method, Method::Provided);
    }
}

/// The limit of tests ends a run before its generations, also after a pause.
#[test]
fn max_tested_ends_a_run() {
    let folder = Folder::new("max");
    folder.write(
        "max.toml",
        &SETTINGS.replace("islands = 3", "islands = 3\nmax_tested = 500"),
    );
    let out = folder.start("run", "max.toml");
    assert!(out.contains("150 generations, at most 500 tested"), "{out}");
    assert!(out.contains("Tested 500 strategies"), "{out}");
    assert_eq!(folder.databank("run").counters.tested, 500);
}

#[test]
fn a_pause_does_not_change_the_databank() {
    let folder = Folder::new("pause");
    folder.start("whole", "settings.toml");

    let running = folder.spawn("paused", "settings.toml");
    let message = folder.ok(&["pause", "paused"]);
    assert!(message.contains("Pause requested"), "{message}");
    let (code, out, _) = running.end();
    assert_eq!(code, Some(0));
    assert!(out.contains("Paused at generation "), "{out}");
    assert!(out.contains("Continue with: tquimera resume paused"));
    assert!(!folder.exists("paused/databank.json"));

    let state = folder.ok(&["show", "paused"]);
    assert!(state.contains("State: paused, generation "), "{state}");
    assert!(state.contains("tquimera resume paused"), "{state}");
    let state: Value = serde_json::from_str(&folder.ok(&["show", "paused", "--json"])).unwrap();
    assert_eq!(state["state"], "paused");
    assert!(state["generation"].as_u64().unwrap() < 150, "{state}");

    for args in [
        &["show", "paused", "--id", "abc"][..],
        &["show", "paused", "--id", "abc", "--json"],
    ] {
        let message = folder.refused(args);
        assert!(message.contains("the run is not finished"), "{message}");
    }

    let message = folder.ok(&["pause", "paused"]);
    assert!(message.contains("No process runs this run"), "{message}");
    assert!(message.contains("tquimera resume paused"), "{message}");

    let out = folder.ok(&["resume", "paused"]);
    assert!(out.contains("Resuming at generation "), "{out}");
    assert!(out.contains("generation 150/150"), "{out}");
    assert_eq!(
        folder.read("paused/databank.json"),
        folder.read("whole/databank.json")
    );
}

#[test]
#[cfg(unix)]
fn ctrl_c_saves_the_run() {
    let folder = Folder::new("interrupt");
    folder.start("whole", "settings.toml");

    let running = folder.spawn("cut", "settings.toml");
    running.ctrl_c();
    let (code, out, errors) = running.end();
    assert_eq!(code, Some(0), "{errors}");
    assert!(errors.contains("Ctrl+C"), "{errors}");
    assert!(out.contains("Paused at generation "), "{out}");
    assert!(out.contains("Continue with: tquimera resume cut"), "{out}");
    assert!(!folder.exists("cut/databank.json"));

    folder.ok(&["resume", "cut"]);
    assert_eq!(
        folder.read("cut/databank.json"),
        folder.read("whole/databank.json")
    );
}

#[test]
#[cfg(unix)]
fn a_second_ctrl_c_quits_at_once_and_loses_nothing() {
    let folder = Folder::new("quit");
    // Each generation takes long enough for the second signal to arrive in it.
    let slow = SETTINGS
        .replace("population = 30", "population = 4000")
        .replace("generations = 150", "generations = 1000");
    folder.write("slow.toml", &slow);

    let mut running = folder.spawn("run", "slow.toml");
    let message = running.ctrl_c_message();
    assert!(message.contains("saves after this generation"), "{message}");
    running.ctrl_c();
    let (code, out, errors) = running.end();
    assert_eq!(code, Some(1), "{out}");
    assert!(errors.contains("tquimera resume run"), "{errors}");
    assert!(!out.contains("Paused"), "{out}");

    let state = folder.ok(&["show", "run"]);
    assert!(state.contains("State: paused"), "{state}");
    let out = folder.ok(&["stop", "run"]);
    assert!(out.contains("Databank: "), "{out}");
}

#[test]
fn stop_ends_a_run_with_and_without_a_process() {
    let folder = Folder::new("stop");
    let long = SETTINGS.replace("generations = 150", "generations = 3000");
    folder.write("long.toml", &long);

    let running = folder.spawn("running", "long.toml");
    let state = folder.ok(&["show", "running"]);
    assert!(state.contains("State: running"), "{state}");
    let message = folder.ok(&["stop", "running"]);
    assert!(message.contains("Stop requested"), "{message}");
    let (code, out, _) = running.end();
    assert_eq!(code, Some(0));
    assert!(out.contains("Stopped at generation "), "{out}");
    assert!(out.contains("Databank: "), "{out}");
    assert!(folder.exists("running/databank.json"));

    let running = folder.spawn("paused", "long.toml");
    folder.ok(&["pause", "paused"]);
    assert_eq!(running.end().0, Some(0));
    assert!(!folder.exists("paused/databank.json"));

    // With a problem in the data the request stays, and `resume` finishes later.
    let data = folder.read("data.csv");
    fs::remove_file(folder.0.join("data.csv")).unwrap();
    let message = folder.refused(&["stop", "paused"]);
    assert!(message.contains("The stop is recorded"), "{message}");
    let state = folder.ok(&["show", "paused"]);
    assert!(state.contains("State: stopped"), "{state}");
    folder.write("data.csv", &data);
    let out = folder.ok(&["resume", "paused"]);
    assert!(out.contains("Stopped at generation "), "{out}");
    assert!(folder.exists("paused/databank.json"));

    let running = folder.spawn("third", "long.toml");
    folder.ok(&["pause", "third"]);
    assert_eq!(running.end().0, Some(0));
    let out = folder.ok(&["stop", "third"]);
    assert!(out.contains("No process runs this run"), "{out}");
    assert!(out.contains("Databank: "), "{out}");
    assert!(folder.exists("third/databank.json"));

    for command in ["resume", "pause", "stop"] {
        let message = folder.refused(&[command, "third"]);
        assert!(message.contains("finished"), "{message}");
    }
}

#[test]
fn refusals() {
    let folder = Folder::new("refusals");
    let run = |extra: &[&str]| {
        let mut args = vec!["run", "--data", "data.csv", "--out", "run"];
        args.extend(extra);
        folder.refused(&args)
    };

    // No terminal and no --yes.
    let message = run(&["--settings", "settings.toml"]);
    assert!(message.contains("use --yes"), "{message}");

    folder.write("unknown.toml", "sead = 1");
    folder.write("range.toml", "[evolution]\nislands = 0");
    folder.write("spread.toml", "[costs]\nspread = -0.3");
    for (file, problem) in [
        ("unknown.toml", "sead"),
        ("range.toml", "islands"),
        ("spread.toml", "costs.spread"),
        ("absent.toml", "absent.toml"),
    ] {
        let message = run(&["--settings", file, "--yes"]);
        assert!(message.contains(problem), "{message}");
    }

    folder.write("broken.json", "[{\"name\": ");
    folder.write(
        "open.json",
        r#"{"name":"mine","long":{"entry":{"is":[{"price":"close"},"above",{"price":"open"}]}}}"#,
    );
    for (file, problem) in [("broken.json", "line 1"), ("open.json", "mine")] {
        let message = run(&["--strategies", file, "--yes"]);
        assert!(message.contains(problem), "{message}");
    }
    let message = folder.refused(&["split", "--data", "absent.csv"]);
    assert!(message.contains("absent.csv"), "{message}");
    // Nothing of this made a run folder.
    assert!(!folder.exists("run"));

    for command in ["pause", "stop", "resume", "show"] {
        let message = folder.refused(&[command, "run"]);
        assert!(message.contains("no run"), "{message}");
    }
    let message = folder.refused(&["show", "run", "--id", "abc"]);
    assert!(message.contains("no run"), "{message}");

    let one = r#"{"name":"","long":{"entry":{"is":[{"price":"close"},"above",{"price":"open"}]},
                  "stop":{"type":"percent","value":1.0}}}"#;
    folder.write(
        "two.json",
        &format!("[{one},{}]", one.replace("\"value\":1.0", "\"value\":2.0")),
    );
    folder.write("max.toml", "[evolution]\nmax_tested = 1");
    let message = run(&[
        "--settings",
        "max.toml",
        "--strategies",
        "two.json",
        "--yes",
    ]);
    assert!(message.contains("max_tested"), "{message}");

    folder.write(
        "costs.toml",
        &format!("{SETTINGS}\n[costs]\ncommission_bps = 1.5")
            .replace("generations = 150", "generations = 2"),
    );
    let out = folder.start("run", "costs.toml");
    assert!(
        out.contains("costs              commission_bps 1.5"),
        "{out}"
    );
    assert!(!out.contains("ALL COSTS ARE 0"), "{out}");
    let message = run(&["--yes"]);
    assert!(message.contains("already has a run"), "{message}");

    for usage in [
        &[][..],
        &["run", "--data", "data.csv"],
        &["show", "run", "--top", "1", "--id", "x"],
        &["nothing"],
    ] {
        assert_eq!(folder.run(usage).status.code(), Some(2), "{usage:?}");
    }
}

/// The question needs a terminal: `script` gives one. The file grows while the question is open.
#[test]
#[cfg(target_os = "linux")]
fn a_run_uses_the_data_that_it_showed() {
    let folder = Folder::new("grows");
    folder.write(
        "short.toml",
        &SETTINGS.replace("generations = 150", "generations = 2"),
    );
    let command = format!("'{BINARY}' run --data data.csv --out run --settings short.toml");
    let mut child = Command::new("script")
        .args(["-qec", &command, "/dev/null"])
        .current_dir(&folder.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // The question has no end of line.
    let mut stdout = child.stdout.take().unwrap();
    let (mut shown, mut byte) = (Vec::new(), [0]);
    while !shown.ends_with(b"[y/N] ") {
        assert!(stdout.read(&mut byte).unwrap() > 0, "{}", text(&shown));
        shown.push(byte[0]);
    }
    let shown = words(&text(&shown));
    for part in [
        "training 2020-01-01 2020-04-29 2880",
        "final test 2020-06-09 2020-07-18 960",
    ] {
        assert!(shown.contains(part), "{shown}");
    }

    // Twice as many candles: a second load would have other borders.
    folder.write_candles(9600);
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"y\n").unwrap();
    let mut rest = String::new();
    stdout.read_to_string(&mut rest).unwrap();
    assert!(child.wait().unwrap().success(), "{rest}");
    drop(stdin);
    let split = folder.databank("run").split;
    assert_eq!(
        [split.training, split.validation, split.test].map(|p| p.candles),
        [2880, 960, 960]
    );
}

#[test]
fn a_provided_strategy_that_fails_is_reported() {
    let folder = Folder::new("provided");
    // It never trades.
    folder.write(
        "never.json",
        r#"{"name":"never","long":{"entry":{"is":[{"indicator":{"type":"rsi","period":14}},"below",
           {"value":0.001}]},"stop":{"type":"percent","value":1.0}}}"#,
    );
    let mut running = folder.process(&[
        "run",
        "--data",
        "data.csv",
        "--out",
        "run",
        "--settings",
        "settings.toml",
        "--strategies",
        "never.json",
        "--yes",
    ]);
    running.wait_for("generation 1/");
    folder.ok(&["pause", "run"]);
    assert_eq!(running.end().0, Some(0));

    let check = |output: String| {
        let output = words(&output);
        for part in [
            "Provided strategies: ",
            " score -",
            "LONG RSI(14) < 0.001 | SL 1% | did not pass the training filter. Trades in training: \
             0, at least 10 are necessary.",
        ] {
            assert!(output.contains(part), "{part}\n{output}");
        }
    };
    check(folder.ok(&["show", "run"]));
    let state: Value = serde_json::from_str(&folder.ok(&["show", "run", "--json"])).unwrap();
    assert_eq!(
        state["provided"][0]["formula"],
        "LONG RSI(14) < 0.001 | SL 1%"
    );
    check(folder.ok(&["resume", "run"]));
    check(folder.ok(&["show", "run"]));
}

/// A pipe in the place of the temporary file of the databank holds the run in `finish`.
#[test]
#[cfg(unix)]
fn messages_while_the_databank_is_made() {
    let folder = Folder::new("validating");
    folder.write(
        "short.toml",
        &SETTINGS.replace("generations = 150", "generations = 2"),
    );
    fs::create_dir(folder.0.join("run")).unwrap();
    folder.fifo("run/databank.json.tmp");

    let mut running = folder.spawn("run", "short.toml");
    running.wait_for("Validating");
    let message = folder.ok(&["pause", "run"]);
    assert!(message.contains("nothing to pause"), "{message}");
    assert!(!message.contains("current generation"), "{message}");
    let message = running.ctrl_c_message();
    assert!(message.contains("nothing to pause"), "{message}");
    assert!(!message.contains("generation"), "{message}");
    running.ctrl_c();
    let (code, _, errors) = running.end();
    assert_eq!(code, Some(1));
    assert!(errors.contains("tquimera resume run"), "{errors}");

    // No process, and the search is over.
    let state = folder.ok(&["show", "run"]);
    assert!(state.contains("State: evolution done"), "{state}");
    let message = folder.ok(&["pause", "run"]);
    assert!(message.contains("its search is over"), "{message}");
    assert!(message.contains("Write the databank with: tquimera resume run"));

    // A stop while the databank is made.
    let mut running = folder.process(&["resume", "run"]);
    running.wait_for("Validating");
    let message = folder.ok(&["stop", "run"]);
    assert!(
        message.contains("writes the databank when its current step is done"),
        "{message}"
    );
    assert!(!message.contains("generation"), "{message}");
    drop(running);

    // Stopped, and no process.
    let message = folder.ok(&["pause", "run"]);
    assert!(message.contains("it cannot continue"), "{message}");
    fs::remove_file(folder.0.join("run/databank.json.tmp")).unwrap();
    let out = folder.ok(&["stop", "run"]);
    assert!(out.contains("the databank is made now"), "{out}");
    assert!(folder.exists("run/databank.json"));
}

/// A pipe in the place of the data holds `resume` while it loads.
#[test]
#[cfg(unix)]
fn requests_while_a_run_loads_its_data() {
    let folder = Folder::new("loading");
    let running = folder.spawn("run", "settings.toml");
    folder.ok(&["pause", "run"]);
    assert_eq!(running.end().0, Some(0));
    let generation = || -> u64 {
        let state: Value = serde_json::from_str(&folder.ok(&["show", "run", "--json"])).unwrap();
        state["generation"].as_u64().unwrap()
    };
    let start = generation();
    let data = folder.read("data.csv");
    fs::remove_file(folder.0.join("data.csv")).unwrap();
    folder.fifo("data.csv");

    // `open` removes an old pause request before it loads: then the process is in the load.
    let load = || {
        folder.write("run/pause", "");
        let running = folder.process(&["resume", "run"]);
        while folder.exists("run/pause") {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        running
    };

    let running = load();
    let message = folder.ok(&["pause", "run"]);
    assert!(message.contains("Pause requested"), "{message}");
    folder.write("data.csv", &data);
    let (code, out, _) = running.end();
    assert_eq!(code, Some(0));
    assert!(out.contains("Paused at generation "), "{out}");
    assert_eq!(generation(), start + 1);

    let running = load();
    let message = folder.ok(&["stop", "run"]);
    assert!(
        message.contains("writes the databank when its current step is done"),
        "{message}"
    );
    folder.write("data.csv", &data);
    let (code, out, _) = running.end();
    assert_eq!(code, Some(0));
    assert!(out.contains("Stopped at generation "), "{out}");
    assert!(folder.exists("run/databank.json"));
    assert_eq!(generation_of_checkpoint(&folder), start + 1);
}

/// The folder of a version without the estimates of the counts can still be shown.
#[test]
fn an_older_run_can_be_shown() {
    let folder = Folder::new("older");
    folder.start("run", "settings.toml");
    let mut state: Value = serde_json::from_str(&folder.read("run/checkpoint.json")).unwrap();
    state.as_object_mut().unwrap().remove("sketches").unwrap();
    folder.write("run/checkpoint.json", &state.to_string());
    assert!(folder.ok(&["show", "run"]).contains("Databank: "));
    fs::remove_file(folder.0.join("run/databank.json")).unwrap();
    assert!(folder.ok(&["show", "run"]).contains("State: "));
}

fn generation_of_checkpoint(folder: &Folder) -> u64 {
    let state: Value = serde_json::from_str(&folder.read("run/checkpoint.json")).unwrap();
    state["generation"].as_u64().unwrap()
}

/// Its message of the save is followed by one that there is nothing to pause.
#[test]
#[cfg(unix)]
fn ctrl_c_in_the_last_generation() {
    let folder = Folder::new("last");
    let slow = SETTINGS
        .replace("population = 30", "population = 4000")
        .replace("generations = 150", "generations = 2");
    folder.write("slow.toml", &slow);
    let mut running = folder.spawn("run", "slow.toml");
    running.ctrl_c_message();
    let (code, out, _) = running.end();
    assert_eq!(code, Some(0));
    assert!(out.contains("there is nothing to pause"), "{out}");
    assert!(folder.exists("run/databank.json"));
}

/// `tquimera show run | head` closes the pipe early.
#[test]
fn a_closed_pipe_is_not_an_error() {
    let folder = Folder::new("pipe");
    folder.write(
        "short.toml",
        &SETTINGS.replace("generations = 150", "generations = 5"),
    );
    folder.start("run", "short.toml");
    let id = folder.databank("run").strategies[0].id.clone();
    let commands: [&[&str]; 7] = [
        &["settings"],
        &["split", "--data", "data.csv"],
        &["show", "run"],
        &["show", "run", "--json"],
        &["show", "run", "--id", &id],
        &["--help"],
        &[
            "run",
            "--data",
            "data.csv",
            "--out",
            "quiet",
            "--settings",
            "short.toml",
            "--yes",
        ],
    ];
    for args in commands {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let output = folder.command(args).stdout(writer).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert_eq!(text(&output.stderr), "", "{args:?}");
    }
    // The run without a reader is complete.
    assert!(folder.exists("quiet/databank.json"));
}
