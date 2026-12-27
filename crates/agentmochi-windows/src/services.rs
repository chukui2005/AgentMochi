//! Settings-only operations. Raw credentials stay in this process.
use agentmochi_core::relay::{Problem, Reading, Record, Site};
use std::sync::Arc;
use zeroize::Zeroizing;

pub struct Services {
    pub connector: crate::connections::Connector,
    pub relays: Relays,
    pub plans: Plans,
    pub statistics: Statistics,
    pub updates: Updates,
    pub sprites: Sprites,
}

use agentmochi_core::subscriptions::{Overview, Result as PlanResult, Task};
pub type Plans = Arc<dyn Fn(Task) -> PlanResult<Overview> + Send + Sync>;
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

use agentmochi_core::{
    model::Account,
    summary::DataState,
    usage::{Report, Result as UsageResult, SiteUsage},
};
#[derive(Default)]
pub struct StatisticsBook {
    pub report: Option<Report>,
    pub sources: Vec<Record>,
    pub accounts: Vec<(Account, DataState)>,
    pub sites_unavailable: bool,
}
pub enum StatisticsJob {
    Load,
    Preview(std::path::PathBuf),
    Replace {
        old: Option<Report>,
        new: Option<Report>,
    },
    Site(Box<Record>),
}
pub enum StatisticsReply {
    Loaded(StatisticsBook),
    Preview(Report),
    Site(u64, SiteUsage),
}
pub type Statistics = Arc<dyn Fn(StatisticsJob) -> UsageResult<StatisticsReply> + Send + Sync>;

use agentmochi_core::sprites::{self, Pack, Transfer, store::Local};
use agentmochi_core::update;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpriteJob {
    Inspect { verify: bool },
    Install,
    Remove,
    Dismiss,
    Seen,
}

pub type Sprites = Arc<dyn Fn(SpriteJob, Pack, &Transfer) -> sprites::Result<Local> + Send + Sync>;

pub type Updates = Arc<
    dyn Fn(update::Job, Arc<std::sync::atomic::AtomicBool>) -> update::Result<update::Info>
        + Send
        + Sync,
>;
