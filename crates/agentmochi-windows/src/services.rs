//! Settings-only operations. Raw credentials stay in this process.
use agentmochi_core::relay::{Problem, Reading, Record, Site};
use std::sync::Arc;
use zeroize::Zeroizing;

pub struct Services {
    pub connector: crate::connections::Connector,
    pub relays: Relays,
}

pub enum RelayJob {
    List,
    Preview(Site, Zeroizing<String>),
    Save(Site, Reading),
    Refresh(Record),
    Remove(Record),
}
pub enum RelayResult {
    List(Vec<Record>),
    Preview(Site, Reading),
}
pub type Relays = Arc<dyn Fn(RelayJob) -> Result<RelayResult, Problem> + Send + Sync>;
