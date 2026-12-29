pub mod application;
pub mod cabinet;
pub mod circuit;
pub mod correlation;
pub mod fabrication;
pub mod fan;
pub mod flow_need;
pub mod geometry;
pub mod microchannel;
pub mod model;
pub mod persist;
pub mod rows;
pub mod scene;
pub mod segments;
pub mod shape;
pub mod solid;
pub mod units;

pub use flow_need::FlowNeed;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Invalid input: {0}")]
    Input(String),
    #[error("Unsupported model: {0}")]
    Unsupported(String),
    #[error("Property evaluation: {0}")]
    Property(String),
    #[error("Numerical failure: {0}")]
    Numerical(String),
    #[error("{0}")]
    FlowTooLow(FlowNeed),
    #[error("Simulation cancelled")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn positive(name: &str, value: f64) -> Result<()> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(Error::Input(format!("{name} must be finite and positive")))
    }
}

pub fn nonnegative(name: &str, value: f64) -> Result<()> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        Err(Error::Input(format!(
            "{name} must be finite and nonnegative"
        )))
    }
}
