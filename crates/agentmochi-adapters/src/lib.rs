//! 服务数据适配器：把官方余额接口的响应转换为领域数据。
//!
//! 传输与解析分离，便于离线模拟；请求地址固定在 [`endpoint`] 内，不接受外部输入。

pub mod endpoint;
pub mod error;
pub mod fetch;
pub mod parse;
pub mod transport;

pub use endpoint::{BalanceTarget, Scope};
pub use error::{BalanceError, TransportError};
pub use fetch::fetch_balance;
pub use parse::{
    BalanceAmount, BalanceMetric, BalanceReport, CreditsInfo, Currency, KeyLimitInfo, KeyLimitState,
};
pub use transport::{HttpTransport, Transport, TransportRequest, TransportResponse};
