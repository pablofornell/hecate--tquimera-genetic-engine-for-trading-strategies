//! TQuimera: evolves typed trading strategies. The rules are in `docs/SPEC.md`.

pub mod blocks;
pub mod data;
pub mod databank;
mod error;
pub mod evaluator;
pub mod evolution;
pub mod experiment;
pub mod formula;
pub mod operators;
pub mod rng;
pub mod run;
pub mod score;
mod seen;
pub mod settings;
pub mod types;

pub use error::{Error, Result};
pub use fvbe_engine::{Candles, Metrics, Strategy};
pub use settings::Settings;
