//! Local calendar and cost ledger. Does not contact or modify a provider.
use crate::{
    accounts::validate_alias,
    config::{ConfigStore, atomic_write},
    model::{Account, Provider},
};
use chrono::{Datelike, Local, Months, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Read,
    path::Path,
};

pub const CURRENCIES: [&str; 6] = ["CNY", "USD", "EUR", "GBP", "JPY", "HKD"];
const MAX_BYTES: u64 = 256 * 1024;
pub type Result<T> = std::result::Result<T, Problem>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub id: u64,
    pub provider: Provider,
    pub title: String,
    pub price: String,
    pub currency: String,
    pub yearly: bool,
    pub next: String,
    pub anchor_day: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Account,
    Date,
    Amount,
    Title,
    Changed,
    Storage,
}
impl Problem {
    pub fn label(self, en: bool) -> &'static str {
        let (zh, eng) = match self {
            Self::Account => (
                "账号已更改，请重新打开此页。",
                "Account changed. Reopen this page.",
            ),
            Self::Date => (
                "请输入有效日期，例如 2027-01-31。",
                "Enter a valid date, e.g. 2027-01-31.",
            ),
            Self::Amount => (
                "金额必须非负，最多两位小数。",
                "Enter a non-negative price with up to two decimals.",
            ),
            Self::Title => (
                "请输入 1–64 个字符的套餐名称。",
                "Enter a plan name of 1–64 characters.",
            ),
            Self::Changed => (
                "订阅已变更，请重新打开此页。",
                "Record changed. Reopen this page.",
            ),
            Self::Storage => (
                "无法读取或保存订阅，请检查本机文件。",
                "Could not access local subscriptions.",
            ),
        };
        if en { eng } else { zh }
    }
}
pub fn today() -> String {
    Local::now().date_naive().to_string()
}
fn date(raw: &str) -> Result<NaiveDate> {
    let d = NaiveDate::parse_from_str(raw, "%Y-%m-%d").map_err(|_| Problem::Date)?;
    if raw != d.to_string() || !(1970..=9999).contains(&d.year()) {
        return Err(Problem::Date);
    }
    Ok(d)
}
impl Plan {
    pub fn new(a: &Account) -> Self {
        Self {
            id: a.id,
            provider: a.provider,
            title: String::new(),
            price: String::new(),
            currency: "USD".into(),
            yearly: false,
            next: today(),
            anchor_day: 0,
        }
    }
    pub fn amount(&self) -> Result<Decimal> {
        if !CURRENCIES.contains(&self.currency.as_str())
            || self.price.len() > 12
            || !self.price.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        {
            return Err(Problem::Amount);
        }
        let value = Decimal::from_str_exact(&self.price).map_err(|_| Problem::Amount)?;
        if value.scale() > 2 || value.is_sign_negative() || value > Decimal::from(999_999_999u32) {
            return Err(Problem::Amount);
        }
        Ok(value)
    }
    fn validate(&self) -> Result<()> {
        if self.id == 0 {
            return Err(Problem::Account);
        }
        if !validate_alias(&self.title) {
            return Err(Problem::Title);
        }
        self.amount()?;
        let due = date(&self.next)?;
        if !(due.day()..=31).contains(&self.anchor_day)
            || (self.anchor_day != due.day() && due.with_day(due.day() + 1).is_some())
        {
            return Err(Problem::Date);
        }
        Ok(())
    }
    pub fn days(&self, now: &str) -> Result<i64> {
        Ok((date(&self.next)? - date(now)?).num_days())
    }
    pub fn advance(&self) -> Result<Self> {
        self.validate()?;
        let next = date(&self.next)?
            .with_day(1)
            .and_then(|d| d.checked_add_months(Months::new(if self.yearly { 12 } else { 1 })))
            .ok_or(Problem::Date)?;
        let day = (1..=self.anchor_day)
            .rev()
            .find_map(|d| next.with_day(d))
            .ok_or(Problem::Date)?;
        let mut result = self.clone();
        result.next = day.to_string();
        result.validate()?;
        Ok(result)
    }
    pub fn prepare(mut self, previous: Option<&Self>) -> Result<Self> {
        self.title = self.title.trim().into();
        self.price = self.price.trim().into();
        self.next = self.next.trim().into();
        self.anchor_day = if let Some(old) =
            previous.filter(|p| p.next == self.next && p.yearly == self.yearly)
        {
            old.anchor_day
        } else {
            date(&self.next)?.day()
        };
        self.validate()?;
        Ok(self)
    }
}
#[derive(Default)]
pub struct Overview {
    pub accounts: Vec<Account>,
    pub plans: Vec<Plan>,
}
impl Overview {
    pub fn monthly(&self) -> BTreeMap<String, Decimal> {
        let mut annual = BTreeMap::<String, Decimal>::new();
        for p in &self.plans {
            if let Ok(price) = p.amount() {
                *annual.entry(p.currency.clone()).or_default() += if p.yearly {
                    price
                } else {
                    price * Decimal::from(12)
                };
            }
        }
        for amount in annual.values_mut() {
            *amount = (*amount / Decimal::from(12)).round_dp(2)
        }
        annual
    }
}
pub enum Task {
    Load,
    Save { old: Option<Plan>, new: Plan },
    Advance(Plan),
    Remove(Plan),
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    version: u8,
    plans: Vec<Plan>,
}
fn read(root: &Path) -> Result<Vec<Plan>> {
    let file = match fs::File::open(root.join("subscriptions.json")) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(_) => return Err(Problem::Storage),
    };
    let mut bytes = vec![];
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Problem::Storage)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Problem::Storage);
    }
    let ledger: Ledger = serde_json::from_slice(&bytes).map_err(|_| Problem::Storage)?;
    let mut ids = HashSet::new();
    if ledger.version != 1
        || ledger.plans.len() > 256
        || ledger
            .plans
            .iter()
            .any(|p| !ids.insert(p.id) || p.validate().is_err())
    {
        return Err(Problem::Storage);
    }
    Ok(ledger.plans)
}
pub fn load(root: &Path, accounts: &[Account]) -> Result<Vec<Plan>> {
    let mut plans = read(root)?;
    plans.retain(|p| {
        accounts
            .iter()
            .any(|a| a.id == p.id && a.provider == p.provider)
    });
    plans.sort_by_key(|p| (p.next.clone(), p.id));
    Ok(plans)
}
fn update(root: &Path, edit: impl FnOnce(&mut Vec<Plan>) -> Result<()>) -> Result<()> {
    fs::create_dir_all(root).map_err(|_| Problem::Storage)?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("subscriptions.lock"))
        .map_err(|_| Problem::Storage)?;
    lock.try_lock().map_err(|_| Problem::Storage)?;
    let mut plans = read(root)?;
    edit(&mut plans)?;
    let bytes = serde_json::to_vec(&Ledger { version: 1, plans }).map_err(|_| Problem::Storage)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Problem::Storage);
    }
    atomic_write(&root.join("subscriptions.json"), &bytes).map_err(|_| Problem::Storage)
}
pub fn forget(root: &Path, id: u64) -> Result<()> {
    if !root.join("subscriptions.json").exists() {
        return Ok(());
    }
    update(root, |plans| {
        plans.retain(|p| p.id != id);
        Ok(())
    })
}
pub fn execute(root: &Path, task: Task) -> Result<Overview> {
    let store = ConfigStore::new(root);
    let accounts = || -> Result<Vec<Account>> {
        if !store.path().exists() {
            return Ok(Vec::new());
        }
        Ok(store.load().map_err(|_| Problem::Storage)?.accounts)
    };
    if !matches!(task, Task::Load) {
        update(root, move |plans| {
            let (old, new) = match task {
                Task::Save { old, new } => {
                    let plan = new.prepare(old.as_ref())?;
                    (old, Some(plan))
                }
                Task::Advance(p) => {
                    let next = p.advance()?;
                    (Some(p), Some(next))
                }
                Task::Remove(p) => (Some(p), None),
                Task::Load => unreachable!(),
            };
            let target = old.as_ref().or(new.as_ref()).ok_or(Problem::Account)?;
            if !accounts()?
                .iter()
                .any(|a| a.id == target.id && a.provider == target.provider)
            {
                return Err(Problem::Account);
            }
            let current = plans.iter().find(|p| p.id == target.id);
            if current != old.as_ref()
                || new
                    .as_ref()
                    .is_some_and(|p| p.id != target.id || p.provider != target.provider)
            {
                return Err(Problem::Changed);
            }
            plans.retain(|p| p.id != target.id);
            if let Some(p) = new {
                plans.push(p)
            }
            if plans.len() > 256 {
                return Err(Problem::Storage);
            }
            Ok(())
        })?;
    }
    let accounts = accounts()?;
    let plans = load(root, &accounts)?;
    Ok(Overview { accounts, plans })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn plan(when: &str, yearly: bool) -> Plan {
        Plan {
            id: 1,
            provider: Provider::ClaudeCode,
            title: "Pro".into(),
            price: "19.99".into(),
            currency: "USD".into(),
            yearly,
            next: when.into(),
            anchor_day: 0,
        }
        .prepare(None)
        .unwrap()
    }
    #[test]
    fn calendar_preserves_month_end_and_leap_year_anchor() {
        let jan = plan("2027-01-31", false);
        let feb = jan.advance().unwrap();
        assert_eq!(feb.next, "2027-02-28");
        assert_eq!(feb.days("2027-03-02"), Ok(-2));
        assert_eq!(
            feb.clone()
                .prepare(Some(&feb))
                .unwrap()
                .advance()
                .unwrap()
                .next,
            "2027-03-31"
        );
        let mut leap = plan("2024-02-29", true);
        for _ in 0..4 {
            leap = leap.advance().unwrap();
        }
        assert_eq!(leap.next, "2028-02-29");
        assert_eq!(plan("9999-12-31", false).advance(), Err(Problem::Date));
    }
    #[test]
    fn price_is_decimal_and_annual_cost_is_summed_per_currency_before_rounding() {
        let a = plan("2027-01-01", false);
        let b = Plan {
            id: 2,
            price: "100".into(),
            yearly: true,
            ..a.clone()
        };
        let c = Plan { id: 3, ..b.clone() };
        let d = Plan {
            id: 4,
            currency: "CNY".into(),
            price: "99.98".into(),
            ..a.clone()
        };
        let book = Overview {
            plans: vec![a, b, c, d],
            ..Default::default()
        };
        let monthly = book.monthly();
        assert_eq!(monthly.len(), 2);
        assert_eq!(monthly["USD"], Decimal::new(3666, 2));
        assert_eq!(monthly["CNY"], Decimal::new(9998, 2));
    }
    #[test]
    fn rejects_invalid_dates_amounts_and_forged_anchor() {
        let mut a = plan("2027-01-01", false);
        for p in ["-2", "3.141", "1e5", "USD", "1000000000", ".", "1.2.3", ""] {
            a.price = p.into();
            assert_eq!(a.amount(), Err(Problem::Amount));
        }
        a.price = "0".into();
        a.anchor_day = 31;
        assert_eq!(a.validate(), Err(Problem::Date));
        for d in ["2027-02-29", "2027-2-01", "2027-00-01", "2027/01/01"] {
            a.next = d.into();
            assert_eq!(a.clone().prepare(None), Err(Problem::Date));
        }
    }
    #[test]
    fn no_implicit_writes_or_stale_saves_and_corrupt_data_is_preserved() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path();
        assert!(execute(root, Task::Load).unwrap().plans.is_empty());
        assert_eq!(fs::read_dir(root).unwrap().count(), 0);
        let store = ConfigStore::new(root);
        store.init().unwrap();
        store
            .update(|c| {
                c.accounts.push(Account {
                    id: 1,
                    provider: Provider::ClaudeCode,
                    alias: "Work".into(),
                    enabled: true,
                })
            })
            .unwrap();
        let a = plan("2027-01-31", false);
        let save = |p: Plan| execute(root, Task::Save { old: None, new: p });
        assert_eq!(
            save(Plan {
                provider: Provider::Codex,
                ..a.clone()
            })
            .err(),
            Some(Problem::Account)
        );
        assert_eq!(save(a.clone()).unwrap().plans, vec![a.clone()]);
        assert_eq!(save(a.clone()).err(), Some(Problem::Changed));
        let b = execute(root, Task::Advance(a.clone()))
            .unwrap()
            .plans
            .remove(0);
        assert_eq!(b.next, "2027-02-28");
        assert_eq!(execute(root, Task::Remove(a)).err(), Some(Problem::Changed));
        assert!(execute(root, Task::Remove(b)).unwrap().plans.is_empty());
        fs::write(root.join("subscriptions.json"), b"bad").unwrap();
        assert_eq!(save(plan("2028-01-01", true)).err(), Some(Problem::Storage));
        assert_eq!(fs::read(root.join("subscriptions.json")).unwrap(), b"bad");
    }
}
