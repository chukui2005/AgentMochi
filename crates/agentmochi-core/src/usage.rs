//! Daily totals only. Never read transcripts, run a collector, or infer tokens from money.
use chrono::{Datelike, Days, NaiveDate};
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path};
use zeroize::Zeroizing;

const MAX_BYTES: u64 = 2 * 1024 * 1024;
const MAX_DAYS: usize = 366;
const MAX_DAILY: u64 = 999_999_999_999;
const CACHE: &str = "token-days.json";
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Issue {
    Format,
    Size,
    Duplicate,
    Storage,
    Changed,
    Private,
    Relay(crate::relay::Problem),
}
impl Issue {
    pub fn label(self, en: bool) -> &'static str {
        let (zh, eng) = match self {
            Self::Format => (
                "需要含日期和 totalTokens 的 JSON 日报。",
                "Use a daily JSON report with dates and totalTokens.",
            ),
            Self::Size => (
                "日报最大 2 MiB，最多 366 天。",
                "Limit: 2 MiB and 366 daily entries.",
            ),
            Self::Duplicate => (
                "同一天有多条记录，请先按日汇总。",
                "Combine duplicate dates before importing.",
            ),
            Self::Storage => ("无法访问本地日报。", "Cannot access the local report."),
            Self::Changed => ("数据已改变，请刷新。", "Data changed. Refresh first."),
            Self::Private => ("隐私模式已开启。", "Privacy mode is on."),
            Self::Relay(p) => return p.label(en),
        };
        if en { eng } else { zh }
    }
}
pub type Result<T> = std::result::Result<T, Issue>;

/// Source-provided total is authoritative. Cache accounting varies by source.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Count {
    #[serde(alias = "total_tokens")]
    pub total_tokens: u64,
    #[serde(alias = "input_tokens", skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(alias = "output_tokens", skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
}
impl Count {
    pub fn valid(self) -> bool {
        self.input_tokens
            .unwrap_or(0)
            .checked_add(self.output_tokens.unwrap_or(0))
            .is_some_and(|n| n <= self.total_tokens)
    }
    fn add(self, c: Self) -> Self {
        Self {
            total_tokens: self.total_tokens + c.total_tokens,
            input_tokens: self.input_tokens.zip(c.input_tokens).map(|(a, b)| a + b),
            output_tokens: self.output_tokens.zip(c.output_tokens).map(|(a, b)| a + b),
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SiteUsage {
    pub today: Option<Count>,
    pub total: Option<Count>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
struct Row {
    #[serde(alias = "period")]
    date: String,
    #[serde(flatten)]
    count: Count,
}
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Report {
    daily: Vec<Row>,
}
pub struct Window {
    pub dates: Vec<(String, Option<u64>)>,
    pub totals: Count,
    pub reported: usize,
}
fn date(raw: &str) -> Result<NaiveDate> {
    let d = NaiveDate::parse_from_str(raw, "%Y-%m-%d").map_err(|_| Issue::Format)?;
    if !(1970..=9999).contains(&d.year()) || d.to_string() != raw {
        return Err(Issue::Format);
    }
    Ok(d)
}
impl Report {
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() as u64 > MAX_BYTES {
            return Err(Issue::Size);
        }
        let mut result: Self = serde_json::from_slice(data).map_err(|_| Issue::Format)?;
        if result.daily.is_empty() {
            return Err(Issue::Format);
        }
        if result.daily.len() > MAX_DAYS {
            return Err(Issue::Size);
        }
        for r in &result.daily {
            date(&r.date)?;
            if !r.count.valid() || r.count.total_tokens > MAX_DAILY {
                return Err(Issue::Format);
            }
        }
        result.daily.sort_unstable_by(|a, b| a.date.cmp(&b.date));
        if result.daily.windows(2).any(|w| w[0].date == w[1].date) {
            return Err(Issue::Duplicate);
        }
        Ok(result)
    }
    pub fn days(&self) -> usize {
        self.daily.len()
    }
    pub fn first(&self) -> &str {
        self.daily.first().map_or("", |r| &r.date)
    }
    pub fn last(&self) -> &str {
        self.daily.last().map_or("", |r| &r.date)
    }
    pub fn window(&self, days: u32) -> Result<Window> {
        if days == 0 || days > MAX_DAYS as u32 {
            return Err(Issue::Size);
        }
        let end = date(self.last())?;
        let mut dates = Vec::with_capacity(days as usize);
        let mut totals: Option<Count> = None;
        let mut reported = 0;
        for d in (0..days).rev() {
            let day = end
                .checked_sub_days(Days::new(d.into()))
                .ok_or(Issue::Format)?
                .to_string();
            let count = self
                .daily
                .binary_search_by(|row| row.date.cmp(&day))
                .ok()
                .map(|i| self.daily[i].count);
            if let Some(n) = count {
                reported += 1;
                totals = Some(totals.map_or(n, |prev| prev.add(n)));
            }
            dates.push((day, count.map(|c| c.total_tokens)));
        }
        Ok(Window {
            dates,
            totals: totals.ok_or(Issue::Format)?,
            reported,
        })
    }
}
fn read(path: &Path) -> Result<Report> {
    let file = fs::File::open(path).map_err(|_| Issue::Storage)?;
    let info = file.metadata().map_err(|_| Issue::Storage)?;
    if !info.is_file() {
        return Err(Issue::Format);
    }
    if info.len() > MAX_BYTES {
        return Err(Issue::Size);
    }
    let mut buf = Zeroizing::new(Vec::with_capacity(info.len() as usize));
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|_| Issue::Storage)?;
    Report::parse(buf.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&buf))
}
pub fn preview(path: &Path) -> Result<Report> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        || path.to_string_lossy().starts_with(r"\\")
    {
        return Err(Issue::Format);
    }
    read(path)
}
pub fn load(root: &Path) -> Result<Option<Report>> {
    let path = root.join(CACHE);
    if !path.try_exists().map_err(|_| Issue::Storage)? {
        return Ok(None);
    }
    read(&path).map(Some)
}
/// Replacement, not an append. Check for concurrent edits before changing anything.
pub fn replace(root: &Path, old: Option<&Report>, new: Option<&Report>) -> Result<()> {
    fs::create_dir_all(root).map_err(|_| Issue::Storage)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("token-days.lock"))
        .map_err(|_| Issue::Storage)?;
    lock.try_lock().map_err(|_| Issue::Storage)?;
    if load(root)?.as_ref() != old {
        return Err(Issue::Changed);
    }
    let path = root.join(CACHE);
    if let Some(report) = new {
        let bytes = serde_json::to_vec(report).map_err(|_| Issue::Format)?;
        Report::parse(&bytes)?;
        crate::config::atomic_write(&path, &bytes).map_err(|_| Issue::Storage)?;
    } else if old.is_some() {
        fs::remove_file(&path).map_err(|_| Issue::Storage)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn daily_totals_do_not_double_count_and_unknowns_remain_unknown() {
        let r=Report::parse(br#"{"daily":[{"period":"2028-03-01","inputTokens":19,"outputTokens":5,"totalTokens":35,"cacheReadTokens":11},{"date":"2028-02-28","totalTokens":0},{"date":"2028-02-20","totalTokens":45}],"totals":{"totalTokens":80}}"#).unwrap();
        let w = r.window(7).unwrap();
        assert_eq!(w.reported, 2);
        assert_eq!(w.dates[4].1, Some(0));
        assert_eq!(w.dates[5], ("2028-02-29".into(), None));
        assert_eq!(w.totals.total_tokens, 35);
        assert_eq!(w.totals.input_tokens, None);
        assert_eq!(r.window(30).unwrap().totals.total_tokens, 80);
    }
    #[test]
    fn validation_rejects_duplicates_and_unsafe_values() {
        for value in ["-1", "1.5", "\"7\"", "null", "1000000000000"] {
            assert_eq!(
                Report::parse(
                    format!(r#"{{"daily":[{{"date":"2026-10-10","totalTokens":{value}}}]}}"#)
                        .as_bytes()
                ),
                Err(Issue::Format)
            );
        }
        assert_eq!(
            Report::parse(br#"{"daily":[{"date":"2027-02-29","totalTokens":5}]}"#),
            Err(Issue::Format)
        );
        assert_eq!(
            Report::parse(br#"{"daily":[{"date":"2027-02-28","totalTokens":5,"inputTokens":6}]}"#),
            Err(Issue::Format)
        );
        assert_eq!(Report::parse(br#"{"daily":[{"date":"2027-02-28","totalTokens":5},{"period":"2027-02-28","totalTokens":5}]}"#),Err(Issue::Duplicate));
        assert_eq!(
            Report::parse(&vec![0; MAX_BYTES as usize + 1]),
            Err(Issue::Size)
        );
    }
    #[test]
    fn preview_is_read_only_and_saved_aggregates_drop_source_metadata() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let file = root.join("report.json");
        fs::write(&file,br#"{"daily":[{"date":"2027-02-28","totalTokens":10,"project":"private-id","models":["sensitive"]}],"path":"work"}"#).unwrap();
        let parsed = preview(&file).unwrap();
        assert!(load(root).unwrap().is_none());
        replace(root, None, Some(&parsed)).unwrap();
        let bytes = fs::read_to_string(root.join(CACHE)).unwrap();
        assert_eq!(
            bytes,
            r#"{"daily":[{"date":"2027-02-28","totalTokens":10}]}"#
        );
        assert_eq!(replace(root, None, Some(&parsed)), Err(Issue::Changed));
        replace(root, Some(&parsed), Some(&parsed)).unwrap();
        assert_eq!(load(root).unwrap().unwrap().days(), 1);
        replace(root, Some(&parsed), None).unwrap();
        assert!(!root.join(CACHE).exists() && file.exists());
    }
}
