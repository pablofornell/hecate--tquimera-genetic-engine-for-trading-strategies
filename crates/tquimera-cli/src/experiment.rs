//! The command `experiment`: the proof experiments of `docs/EXPERIMENTS.md`.
use std::fs;
use std::io::{self, Write};
use std::ops::RangeInclusive;
use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};
use tquimera::experiment::{report, run, Experiment};
use tquimera::Result;

use crate::{at, print, read_settings};

#[derive(Subcommand)]
pub enum Command {
    /// Evolution against random generation, on the data.
    Versus(RunArgs),
    /// Evolution against random generation, on prices with a planted effect.
    Planted(RunArgs),
    /// Evolution on prices with nothing to find.
    Null {
        /// Random walks, or the candles of the data in another order.
        #[arg(long)]
        kind: Kind,
        #[command(flatten)]
        args: RunArgs,
    },
    /// Write `report.md` from all the results of a folder, and print it.
    Report {
        /// Folder of the results.
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Kind {
    Walk,
    Shuffle,
}

#[derive(clap::Args)]
pub struct RunArgs {
    /// CSV file of candles.
    #[arg(long)]
    data: PathBuf,
    /// Settings file. It needs `evolution.max_tested`.
    #[arg(long)]
    settings: PathBuf,
    /// One seed or a range, for example 1-10. Several processes can share the seeds.
    #[arg(long, value_parser = seeds)]
    seeds: RangeInclusive<u64>,
    /// Folder of the results, the same one for all the experiments. Finished seeds stay.
    #[arg(long)]
    out: PathBuf,
}

fn seeds(text: &str) -> std::result::Result<RangeInclusive<u64>, String> {
    let (first, last) = text.split_once('-').unwrap_or((text, text));
    match (first.trim().parse(), last.trim().parse()) {
        (Ok(first), Ok(last)) => Ok(first..=last),
        _ => Err("use a number or a range, for example 1-10".into()),
    }
}

pub fn experiment(command: Command) -> Result<()> {
    let (experiment, args) = match command {
        Command::Versus(args) => (Experiment::Versus, args),
        Command::Planted(args) => (Experiment::Planted, args),
        Command::Null { kind, args } => match kind {
            Kind::Walk => (Experiment::Walk, args),
            Kind::Shuffle => (Experiment::Shuffle, args),
        },
        Command::Report { out } => {
            let text = report(&out)?;
            let path = out.join("report.md");
            fs::write(&path, &text).map_err(|e| at(&path, e))?;
            return print(&text);
        }
    };
    let settings = read_settings(Some(&args.settings))?;
    run(
        experiment,
        &args.data,
        &settings,
        args.seeds,
        &args.out,
        // A closed stderr must not end a long run.
        &mut |line| drop(writeln!(io::stderr(), "{line}")),
    )
}
