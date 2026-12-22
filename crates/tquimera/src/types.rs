//! Data that more than one module uses.
use fvbe_engine::{Metrics, Strategy};
use serde::{Deserialize, Serialize};

/// How a strategy was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    /// Given by the user.
    Provided,
    Random,
    Crossover,
    Mutation,
    /// Crossover, then mutation.
    CrossoverMutation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Origin {
    pub method: Method,
    /// Id and formula of each parent.
    pub parents: Vec<Parent>,
    pub restart: u32,
    pub island: u32,
    pub generation: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Parent {
    pub id: String,
    pub formula: String,
}

/// A strategy with its training results. It never holds a validation result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Individual {
    /// From [`crate::formula::id`]. Also the name of the strategy.
    pub id: String,
    pub strategy: Strategy,
    /// One result per training period.
    pub periods: Vec<Metrics>,
    pub score: f64,
    pub origin: Origin,
}
