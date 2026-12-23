//! Deterministic worker behavior. Callers supply time and qualified evidence, and execute effects.

pub mod gate;
pub mod progress;
pub mod recovery;
pub mod steering;
pub mod timing;
pub mod turn;
