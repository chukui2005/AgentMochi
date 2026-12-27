//! Explicitly configured read-only endpoints, separate from built-in accounts.
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

pub const MAX_SITES: usize = 24;
pub const RELAY_MARK: &str = "RX";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Auto,
    NewApi,
    Sub2Api,
    OneApi,
    Custom,
}
impl Kind {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::NewApi,
        Self::Sub2Api,
        Self::OneApi,
        Self::Custom,
    ];
    pub fn label(self, en: bool) -> &'static str {
        match self {
            Self::Auto => {
                if en {
                    "Detect automatically"
                } else {
                    "自动识别"
                }
            }
            Self::NewApi => "New API",
            Self::Sub2Api => "Sub2API",
            Self::OneApi => "One API",
            Self::Custom => {
                if en {
                    "Custom"
                } else {
                    "自定义"
                }
            }
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub alias: String,
    pub endpoint: String,
    pub kind: Kind,
    pub header: String,
    pub selector: String,
    pub unit: String,
}
impl Default for Site {
    fn default() -> Self {
        Self {
            alias: String::new(),
            endpoint: String::new(),
            kind: Kind::Auto,
            header: "Bearer".into(),
            selector: "data.balance".into(),
            unit: "USD".into(),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    pub kind: Kind,
    pub value: Option<Decimal>,
    pub unit: String,
    pub unlimited: bool,
}
impl Reading {
    pub fn display(&self, en: bool) -> String {
        if self.unlimited {
            return (if en { "Unlimited" } else { "不限额" }).into();
        }
        let Some(v) = self.value else {
            return "—".into();
        };
        let unit = match (self.unit.as_str(), en) {
            ("quota", false) => "额度单位",
            ("units", false) => "站点单位",
            (u, _) => u,
        };
        format!("{} {unit}", v.normalize())
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: u64,
    pub site: Site,
    pub reading: Reading,
    pub sampled: i64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Address,
    Name,
    Header,
    Key,
    Path,
    Type,
    Unit,
    Unsupported,
    Auth,
    Network,
    Redirect,
    Limit,
    BadResponse,
    Storage,
    Changed,
    Busy,
}
impl Problem {
    pub fn label(self, en: bool) -> &'static str {
        use Problem::*;
        let (zh, eng) = match self {
            Address => (
                "请输入公开 HTTPS 地址，不含参数、账号或片段。",
                "Enter an HTTPS domain without credentials, query or fragment.",
            ),
            Name => ("请输入有效的站点名称。", "Enter a valid site name."),
            Header => (
                "请求头须为 Bearer、Authorization 或 X- 开头的名称。",
                "Use Bearer, Authorization or an X- header name.",
            ),
            Key => ("请检查此站点的专用密钥。", "Check the key for this site."),
            Path => (
                "找不到字段，请核对 JSON 路径。",
                "Field not found. Check the JSON path.",
            ),
            Type => (
                "字段类型错误，请选择数值字段。",
                "Wrong field type. Select a numeric value.",
            ),
            Unit => ("请填写有效的单位。", "Enter a valid unit."),
            Unsupported => (
                "未识别接口（unsupported），请改用自定义映射。",
                "Unsupported response. Try a custom mapping.",
            ),
            Auth => (
                "认证失败，请检查密钥与权限。",
                "Check the key and access rights.",
            ),
            Network => (
                "站点不可达或请求超时。",
                "Site unavailable or request timed out.",
            ),
            Redirect => (
                "已拦截重定向，请确认最终地址。",
                "Redirect blocked. Verify the final address.",
            ),
            Limit => ("站点限流，请稍后再试。", "Rate limited. Try again later."),
            BadResponse => (
                "响应异常、过大或缺少额度。",
                "Invalid, incomplete or oversized response.",
            ),
            Storage => (
                "无法访问本地记录或加密凭据。",
                "Cannot access local data or protected credentials.",
            ),
            Changed => ("记录已变更，请重新预览。", "Entry changed. Preview again."),
            Busy => (
                "站点数量已达上限或文件正忙。",
                "Site limit reached or file busy.",
            ),
        };
        if en { eng } else { zh }
    }
}
