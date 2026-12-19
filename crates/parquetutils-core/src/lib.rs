//! Core engine for ParquetUtils (inspection, virtualized viewing, SQL, CSV conversion, merge).

pub mod convert;
pub mod error;
pub mod format;
pub mod inspect;
pub mod merge;
pub mod progress;
pub mod sql;
pub mod viewer;

pub use datafusion::{arrow, parquet};
pub use error::{Error, Result};
pub use progress::HardwareBudget;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
