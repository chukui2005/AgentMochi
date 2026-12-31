//! On-demand dashboard. No handles, network access or persistence.
use chrono::{DateTime, Local};
#[cfg(test)]
use egui::Color32 as C;
use egui::*;
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};

pub use egui;
mod brand_geometry;
pub mod dashboard;
pub mod palette;
pub mod surface;
#[cfg(windows)]
mod system_fonts;
fn context() -> Context {
    let ctx = Context::default();
    ctx.set_theme(Theme::Light);
    ctx.global_style_mut(|s| {
        s.animation_time = 0.;
        s.interaction.interact_radius = 0.;
    });
    #[cfg(windows)]
    ctx.set_fonts(system_fonts::definitions());
    ctx
}
pub type Loader = Box<dyn Fn() -> Board + Send>;
#[derive(Default)]
pub struct Board {
    pub update_ready: bool,
    pub entries: Vec<Entry>,
}
#[derive(Default)]
pub struct Entry {
    pub id: u64,
    pub provider: &'static str,
    pub mark: &'static str,
    pub alias: String,
    pub updated: Option<i64>,
    pub stale: bool,
    pub urgent: bool,
    pub history_error: bool,
    pub renewal_days: Option<i64>,
    pub series: Vec<Series>,
}
/// Derived from local samples. Never a promise about the provider's next reset.
pub struct RecentUsage {
    pub points_per_hour: String,
    pub valid_through: i64,
    pub exhaustion: Option<i64>,
}

#[derive(Default)]
pub struct Series {
    pub key: String,
    pub label: String,
    pub unit: String,
    pub value: Option<String>,
    pub used: Option<String>,
    pub unlimited: bool,
    pub reset: Option<i64>,
    pub points: Vec<(i64, f64)>,
    /// Ordered by expiry so a cached panel can advance without reading history.
    pub recent: Vec<RecentUsage>,
}
impl Series {
    pub fn trend_title(&self, en: bool) -> String {
        if en && self.unit == "%" {
            return format!("Remaining quota · {}", self.period(true));
        }
        let mut label = self.title(en);
        if self.unit == "raw %" {
            label.push_str(if en { " reported %" } else { "原始比例" });
        }
        let name = if en {
            format!("{label} trend")
        } else {
            format!("{label}趋势")
        };
        if self.is_percentage() || self.unit.is_empty() {
            name
        } else {
            format!("{name} ({})", self.unit)
        }
    }
    pub fn is_percentage(&self) -> bool {
        matches!(self.unit.as_str(), "%" | "raw %")
    }

    // Currency values can differ by less than one cent. Share a precision
    // between min, max and axis, without silently turning a small balance into zero.
    fn ticks(&self, lo: f64, hi: f64) -> [String; 3] {
        let step = (hi - lo) * 0.5;
        let resolution = [lo.abs(), hi.abs(), step]
            .into_iter()
            .filter(|&v| v > 0.)
            .fold(1., f64::min);
        let digits = (2..=6)
            .find(|&n| resolution * 10_f64.powi(n) >= 0.999999)
            .unwrap_or(6) as usize;
        [lo, lo + step, hi].map(|v| {
            let mut text = if v != 0. && v.abs() < 0.000001 || v.abs() >= 1e7 {
                format!("{v:.2e}")
            } else {
                let n = format!("{v:.digits$}");
                if self.is_percentage() {
                    n.trim_end_matches('0').trim_end_matches('.').to_owned()
                } else {
                    n
                }
            };
            if self.is_percentage() {
                text.push('%');
            }
            text
        })
    }

    pub fn number(&self) -> Option<f64> {
        self.value
            .as_ref()?
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
    }
    pub fn period(&self, en: bool) -> String {
        let named = match (self.unit.as_str(), self.label.as_str()) {
            ("%", "premium_interactions") => Some(("高级请求", "Premium")),
            ("%", "completions") => Some(("代码补全", "Completions")),
            ("%", "chat") => Some(("对话", "Chat")),
            ("raw %", "TokensLimit") => Some(("Token", "Tokens")),
            ("raw %", "TimeLimit") => Some(("时间", "Time")),
            _ => None,
        };
        if let Some((zh, eng)) = named {
            return if en { eng } else { zh }.into();
        }
        for (suffix, label) in [(" h", "小时"), (" d", "天"), (" min", "分钟")] {
            if let Some(n) = self.label.strip_suffix(suffix)
                && !n.is_empty()
                && n.bytes().all(|c| c.is_ascii_digit())
            {
                return if en {
                    format!("{n}{}", suffix.trim())
                } else {
                    format!("{n} {label}")
                };
            }
        }
        self.label.clone()
    }
    pub fn title(&self, en: bool) -> String {
        match (self.label.as_str(), en) {
            ("Private", false) => "隐私模式".into(),
            ("Private", true) => "Privacy mode".into(),
            ("Relay", false) => "站点剩余".into(),
            ("Relay", true) => "Remaining".into(),
            ("Balance", false) => "可用余额".into(),
            ("API unavailable", false) => "账面余额 · API 不可用".into(),
            ("API unavailable", true) => "Balance · API unavailable".into(),
            ("Balance unconfirmed", false) => "余额待确认".into(),
            ("Credits", false) => "积分".into(),
            ("Key", false) => "Key 余额".into(),
            _ if self.unit == "raw %" || self.unlimited => self.period(en),
            ("premium_interactions" | "completions" | "chat", true) if self.unit == "%" => {
                format!("{} left", self.period(true))
            }
            (_, false) if self.unit == "%" => format!("{}剩余", self.period(false)),
            (_, true) if self.unit == "%" => format!("{} quota left", self.period(true)),
            _ => self.label.clone(),
        }
    }
}
pub const EMPTY_HEIGHT: f32 = 218.;
pub const NO_READINGS_HEIGHT: f32 = 296.;
pub const FULL_HEIGHT: f32 = 526.;

/// Keep a stable position when switching accounts on a mixed board.
impl Board {
    pub fn height(&self) -> f32 {
        if self.entries.is_empty() {
            EMPTY_HEIGHT
        } else if self.entries.iter().all(|e| e.series.is_empty()) {
            NO_READINGS_HEIGHT
        } else {
            FULL_HEIGHT
        }
    }
    pub fn has_metrics(&self) -> bool {
        self.entries.iter().any(|e| !e.series.is_empty())
    }

    pub fn resets(&self, at: i64) -> Vec<(i64, &Entry, &Series)> {
        let mut events = vec![];
        for e in &self.entries {
            for s in &e.series {
                if let Some(t) = s.reset.filter(|&t| t > at && t <= at.saturating_add(86400)) {
                    events.push((t, e, s))
                }
            }
        }
        events.sort_by_key(|v| v.0);
        events
    }
}
/// Shared by the passive taskbar tip, dashboard and reset timeline. Do not
/// announce zero minutes while the current window still has time left.
pub fn reset_after(seconds: i64, en: bool) -> String {
    match (seconds, en) {
        (..=0, true) => return "Awaiting sample".into(),
        (..=0, false) => return "等待新读数".into(),
        (1..60, true) => return "Resets in <1m".into(),
        (1..60, false) => return "不到 1 分钟后重置".into(),
        _ => {}
    }
    let minutes = seconds.saturating_add(59) / 60;
    if minutes < 1440 {
        return reset_in(minutes, en);
    }
    let days = minutes / 1440;
    let hours = minutes / 60 % 24;
    match (en, hours) {
        (true, 0) => format!("Resets in {days}d"),
        (true, _) => format!("Resets in {days}d {hours}h"),
        (false, 0) => format!("{days} 天后重置"),
        (false, _) => format!("{days} 天 {hours} 小时后重置"),
    }
}

pub fn reset_in(minutes: i64, en: bool) -> String {
    let length = hours_minutes(minutes, en);
    if en {
        format!("Resets in {length}")
    } else {
        format!("{length}后重置")
    }
}

fn hours_minutes(minutes: i64, en: bool) -> impl std::fmt::Display {
    let h = minutes / 60;
    let m = minutes % 60;
    std::fmt::from_fn(move |f| match (en, h, m) {
        (true, 0, _) => write!(f, "{m}m"),
        (true, _, 0) => write!(f, "{h}h"),
        (true, _, _) => write!(f, "{h}h {m}m"),
        (false, 0, _) => write!(f, "{m} 分钟"),
        (false, _, 0) => write!(f, "{h} 小时"),
        (false, _, _) => write!(f, "{h} 小时 {m} 分钟"),
    })
}

#[test]
fn reset_countdown_boundaries() {
    for (seconds, zh, en) in [
        (-1, "等待新读数", "Awaiting sample"),
        (0, "等待新读数", "Awaiting sample"),
        (59, "不到 1 分钟后重置", "Resets in <1m"),
        (60, "1 分钟后重置", "Resets in 1m"),
        (61, "2 分钟后重置", "Resets in 2m"),
        (3599, "1 小时后重置", "Resets in 1h"),
        (86_400, "1 天后重置", "Resets in 1d"),
        (183_600, "2 天 3 小时后重置", "Resets in 2d 3h"),
    ] {
        assert_eq!(reset_after(seconds, false), zh);
        assert_eq!(reset_after(seconds, true), en);
    }
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
pub fn time(t: i64) -> String {
    local_time(t, &Local, "%m/%d %H:%M")
}
pub fn time_with_seconds(t: i64) -> String {
    local_time(t, &Local, "%m/%d %H:%M:%S")
}
fn local_time<T: chrono::TimeZone>(t: i64, zone: &T, pattern: &str) -> String
where
    T::Offset: std::fmt::Display,
{
    DateTime::from_timestamp(t, 0)
        .map(|d| d.with_timezone(zone).format(pattern).to_string())
        .unwrap_or_else(|| "—".into())
}
fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
#[derive(Default, Copy, Clone, Debug, PartialEq)]
pub enum Action {
    #[default]
    None,
    Close,
    Settings,
    AddAccount,
    Relay(u64),
    Details(u64),
}
/// Shared silhouette and two eyes in logical pixels for egui and Direct2D.
pub fn brand_parts(x: f32, y: f32, size: f32) -> [([f32; 4], f32, u32); 3] {
    brand_geometry::parts(x, y, size, palette::TEXT, palette::CARD)
}
pub fn brand(p: &Painter, center: Pos2, size: f32) {
    for ([x, y, w, h], radius, color) in
        brand_parts(center.x - size / 2., center.y - size / 2., size)
    {
        p.rect_filled(rect(x, y, w, h), radius, palette::color(color));
    }
}

pub fn range(points: &[(i64, f64)]) -> (f64, f64) {
    points
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), (_, v)| {
            (l.min(*v), h.max(*v))
        })
}

/// Copy and geometry shared by Direct2D and the software fallback.
pub struct Prompt {
    pub title: &'static str,
    pub hint: &'static str,
    pub button: &'static str,
    pub action: Action,
    pub top: f32,
    pub button_rect: [f32; 4],
}
pub fn prompt(entry: Option<&Entry>, en: bool) -> Prompt {
    let tr = |zh, eng| if en { eng } else { zh };
    if let Some(entry) = entry {
        Prompt {
            title: if entry.history_error {
                tr("无法读取用量记录", "Usage history unavailable")
            } else {
                tr("还没有用量记录", "No usage recorded yet")
            },
            hint: if entry.history_error {
                tr(
                    "请在账号详情中查看最近一次查询的状态。",
                    "Check the last query in account details.",
                )
            } else {
                tr(
                    "打开账号详情，查看查询方式和授权状态。",
                    "Check access and refresh options in account details.",
                )
            },
            button: tr("账号详情", "Account details"),
            action: Action::Details(entry.id),
            top: 136.,
            button_rect: [32., 232., 134., 34.],
        }
    } else {
        Prompt {
            title: tr("查看余额和剩余额度", "Check your balance and quota"),
            hint: tr(
                "账号保存在本机。你同意后，才会查询用量。",
                "Accounts stay on this PC. Queries need your approval.",
            ),
            button: tr("添加账号", "Add account"),
            action: Action::AddAccount,
            top: 58.,
            button_rect: [32., 154., 116., 34.],
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_layout_and_reading_labels() {
        let mut board = Board::default();
        assert_eq!(board.height(), 218.);
        assert_eq!(prompt(None, false).action, Action::AddAccount);
        board.entries.push(Entry {
            id: 42,
            ..Default::default()
        });
        assert_eq!(board.height(), 296.);
        assert!(!board.has_metrics());
        assert_eq!(
            prompt(board.entries.first(), true).action,
            Action::Details(42)
        );
        let quota = Series {
            unit: "%".into(),
            label: "5 h".into(),
            ..Default::default()
        };
        assert_eq!(quota.ticks(4.25, 75.), ["4.25%", "39.62%", "75%"]);
        assert_eq!(quota.trend_title(false), "5 小时剩余趋势");
        assert_eq!(quota.title(true), "5h quota left");
        assert_eq!(quota.trend_title(true), "Remaining quota · 5h");
        board.entries.push(Entry {
            series: vec![quota],
            ..Default::default()
        });
        assert_eq!(board.height(), 526.);
        assert!(board.has_metrics());
        assert_eq!(reset_in(60, false), "1 小时后重置");
        assert_eq!(reset_in(61, true), "Resets in 1h 1m");
        assert_eq!(reset_in(14, false), "14 分钟后重置");
    }

    #[test]
    fn ordered_timeline_excludes_unknown_past_and_beyond_24h() {
        let board = Board {
            update_ready: false,
            entries: vec![
                Entry {
                    id: 1,
                    series: [Some(86500), Some(100), None, Some(86501)]
                        .map(|reset| Series {
                            reset,
                            ..Default::default()
                        })
                        .into(),
                    ..Default::default()
                },
                Entry {
                    id: 2,
                    series: vec![Series {
                        reset: Some(101),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ],
        };
        assert_eq!(
            board
                .resets(100)
                .iter()
                .map(|(t, e, _)| (*t, e.id))
                .collect::<Vec<_>>(),
            [(101, 2), (86500, 1)]
        );
    }
    #[test]
    fn timezone_can_change_the_calendar_day() {
        assert_eq!(
            local_time(
                0,
                &chrono::FixedOffset::west_opt(8 * 3600).unwrap(),
                "%m/%d %H:%M"
            ),
            "12/31 16:00"
        );
        assert_eq!(
            local_time(
                0,
                &chrono::FixedOffset::east_opt(8 * 3600).unwrap(),
                "%m/%d %H:%M"
            ),
            "01/01 08:00"
        );
        assert_eq!(time_with_seconds(i64::MAX), "—");
    }
}
