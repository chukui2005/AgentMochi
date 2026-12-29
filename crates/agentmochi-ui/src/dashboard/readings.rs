use super::*;

/// A sample may be valid for the graph after its reset time. It must not
/// masquerade as live quota or an empty (0%) window.
struct Reading<'a> {
    value: Option<&'a str>,
    unlimited: Option<&'static str>,
    percent: Option<f32>,
    note: String,
}
impl<'a> Reading<'a> {
    fn new(s: &'a Series, at: i64, en: bool) -> Self {
        let tr = tr(en);
        let expired = s.reset.is_some_and(|t| t <= at);
        if s.key == "private" {
            return Self {
                value: None,
                unlimited: Some("••••"),
                percent: None,
                note: tr("金额已隐藏", "Amount hidden").into(),
            };
        }
        let unlimited = (s.unlimited && !expired).then_some(tr("不限", "Unlimited"));
        let value = s
            .value
            .as_deref()
            .filter(|_| !expired && unlimited.is_none());
        let percent = if s.unit == "%" && value.is_some() {
            s.number().map(|v| v.clamp(0., 100.) as f32)
        } else {
            None
        };
        let note = match s.reset {
            Some(t) => reset_after(t.saturating_sub(at), en),
            None if unlimited.is_some() => String::new(),
            None if s.used.is_some() => format!(
                "{} {} {}",
                tr("已用", "Used"),
                s.unit,
                s.used.as_deref().unwrap_or_default()
            ),
            None if value.is_none() => tr("暂无当前读数", "No current reading").into(),
            None if s.is_percentage() => tr("重置时间未知", "Reset unknown").into(),
            None => String::new(),
        };
        Self {
            value,
            unlimited,
            percent,
            note,
        }
    }
    // Percent is part of the number. Currency has its own column and remains
    // visible for an unavailable balance so two wallets stay distinguishable.
    fn parts<'s>(&self, s: &'s Series) -> (String, &'s str) {
        let value = match self.value {
            None => self.unlimited.unwrap_or("—").into(),
            Some(v) if s.is_percentage() => format!("{v}%"),
            Some(v) => v.into(),
        };
        let unit = if s.is_percentage() || s.unlimited || s.key == "private" {
            ""
        } else {
            &s.unit
        };
        (value, unit)
    }
}

fn exhaustion_note(seconds: i64, en: bool) -> String {
    let length = crate::hours_minutes(seconds.saturating_add(59) / 60, en);
    if en {
        format!("At this rate, about {length} left")
    } else {
        format!("按近期速度，约可用 {length}")
    }
}

fn pace_note(e: &Entry, s: &Series, at: i64, en: bool) -> Option<String> {
    if e.stale || s.unit != "%" || !s.key.starts_with("quota/") {
        return None;
    }
    let sampled = e.updated?;
    let end = s.reset?;
    let (n, unit) = s.label.split_once(' ')?;
    let span = n.parse::<i64>().ok()?.checked_mul(match unit {
        "min" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => return None,
    })?;
    let start = end.checked_sub(span)?;
    if span <= 0 || !(start..end).contains(&sampled) || at < sampled || at >= end {
        return None;
    }
    let left = s.number()?;
    if !(0.0..=100.0).contains(&left) {
        return None;
    }
    let ahead = (100. * (end - sampled) as f64 / span as f64 - left).round() as i64;
    Some(match (ahead, en) {
        (0, true) => "On pace for this period".into(),
        (0, false) => "用量与周期进度持平".into(),
        (d, true) if d > 0 => format!("{d} pp above even pace"),
        (d, true) => format!("{} pp below even pace", -d),
        (d, false) if d > 0 => format!("比均匀用量快 {d} 个百分点"),
        (d, false) => format!("比均匀用量慢 {} 个百分点", -d),
    })
}

fn fitted(c: &mut dyn Paint, value: &str, preferred: f32, max: f32) -> f32 {
    let w = c.width(value, preferred, true).max(1.);
    (preferred * max / w).clamp(12., preferred)
}

// Both windows use the same reset column, even if one title is much shorter.
// Long captions can use the second line above the rail without moving the value,
// progress bar or hit region. Allow extra width for high-precision readings.
fn paired(c: &mut dyn Paint, top: f32, title: &str, s: &Series, reading: &Reading<'_>, ink: u32) {
    let note = &reading.note;
    let (label, unit) = reading.parts(s);
    let right = if unit.is_empty() {
        408.
    } else {
        c.text([371., top + 2., 37., 34.], unit, 14., SUB, RIGHT, true);
        364.
    };
    let font = fitted(c, &label, 25., 142.);
    let value_width = (c.width(&label, font, true).ceil() + 2.).clamp(80., 248.);
    let value_x = right - value_width;
    let end = value_x - 10.;
    let note_x = 156.;
    if note.is_empty() {
        c.text([32., top + 1., end - 32., 34.], title, 14., INK, LEFT, true);
    } else if c.width(title, 14., true).ceil() <= note_x - 44.
        && c.width(note, 13., false).ceil() <= end - note_x
    {
        c.text(
            [32., top + 1., note_x - 42., 34.],
            title,
            14.,
            INK,
            LEFT,
            true,
        );
        c.text(
            [note_x, top + 2., end - note_x, 34.],
            note,
            13.,
            SUB,
            LEFT,
            false,
        );
    } else {
        c.text([32., top, end - 32., 21.], title, 14., INK, LEFT, true);
        c.text(
            [32., top + 21., end - 32., 19.],
            note,
            13.,
            SUB,
            LEFT,
            false,
        );
    }
    c.text(
        [value_x, top - 1., value_width, 37.],
        &label,
        font,
        ink,
        RIGHT,
        true,
    );
}

impl View {
    pub(super) fn readings(&mut self, c: &mut dyn Paint, e: &Entry, at: i64) {
        let tr = tr(self.en);
        let first = self.metric / 2 * 2;
        let visible = &e.series[first..e.series.len().min(first + 2)];
        for (j, s) in visible.iter().enumerate() {
            let i = first + j;
            let reading = Reading::new(s, at, self.en);
            let selected = i == self.metric;
            let single = visible.len() == 1;
            let top = 140. + j as f32 * 60.;
            if e.series.len() > 1 {
                let b = [22., top, 396., if single { 116. } else { 58. }];
                if self.control(b, Hit::Reading(e.id, i)) {
                    c.fill(b, 6., BASE)
                }
                if selected {
                    c.fill([17., top + 10., 2., 26.], 1., BLUE)
                }
            }
            let ink = if e.stale || (reading.value.is_none() && reading.unlimited.is_none()) {
                SUB
            } else if e.urgent {
                DANGER
            } else {
                INK
            };
            let mut title = s.title(self.en);
            if s.unit == "raw %" {
                title = format!("{} · {}", title, tr("原始比例", "Reported %"));
            }
            if single {
                self.single(c, s, &reading, &title, ink);
            } else {
                paired(c, top, &title, s, &reading, ink);
                if let Some(pct) = reading.percent {
                    rail(c, pct, top + 41., if selected { ink } else { SUB });
                } else if j == 0 {
                    c.rule(top + 50.)
                }
            }
        }
        c.rule(264.);
        let s = &e.series[self.metric];
        let next = s.recent.partition_point(|rate| rate.valid_through < at);
        let recent = s.recent.get(next).filter(|_| {
            !e.stale
                && !e.history_error
                && e.updated.is_some_and(|t| t <= at)
                && s.reset.is_some_and(|end| at < end)
        });
        let inspecting = self.chart(c, e, s, recent);
        let recent = recent.filter(|_| !inspecting);
        let renewal = e.renewal_days.filter(|d| *d <= 7);
        let seconds = recent
            .and_then(|r| r.exhaustion)
            .and_then(|end| end.checked_sub(at))
            .filter(|s| *s > 0 && renewal.is_none());
        self.reading_change = recent.map(|rate| {
            let expires = rate.valid_through.saturating_add(1);
            seconds.map_or(expires, |s| {
                at.saturating_add((s - 1) % 60 + 1).min(expires)
            })
        });
        let note = if let Some(days) = renewal {
            match days {
                0 => tr("订阅今天续费", "Subscription renews today").into(),
                d if d < 0 => tr("续费日期已过 · 请核对", "Renewal date passed").into(),
                d if self.en => format!("Renewal in {d} d"),
                d => format!("订阅将在 {d} 天后续费"),
            }
        } else if s.key == "private" {
            tr("隐私模式已开启", "Privacy mode is on").into()
        } else if e.history_error {
            tr("暂时无法读取本地记录", "Local history unavailable").into()
        } else if !inspecting
            && let Some(pace) = seconds
                .map(|s| exhaustion_note(s, self.en))
                .or_else(|| pace_note(e, s, at, self.en))
        {
            pace
        } else {
            let mut count = if self.en {
                format!(
                    "{} local {}",
                    s.points.len(),
                    if s.points.len() == 1 {
                        "sample"
                    } else {
                        "samples"
                    }
                )
            } else {
                format!("本地记录  {} 条", s.points.len())
            };
            if s.label == "Balance" {
                count.push_str(tr("  ·  暂无模型占比", "  ·  No model split"));
            }
            count
        };
        c.text([19., 473., 255., 38.], &note, 13., INK, LEFT, false);
        let w = if self.en { 148. } else { 112. };
        let (action, label) = if let Some(id) = relay_id(s) {
            (Action::Relay(id), tr("管理站点", "Manage site"))
        } else {
            (Action::Details(e.id), tr("账号详情", "Account details"))
        };
        self.primary(c, [424. - w, 474., w, 36.], action, label);
    }

    fn single(&self, c: &mut dyn Paint, s: &Series, r: &Reading<'_>, title: &str, ink: u32) {
        let tr = tr(self.en);
        let (val, suffix) = r.parts(s);
        let suffix_w = if suffix.is_empty() {
            0.
        } else {
            c.width(suffix, 15., true).ceil() + 11.
        };
        let limits = !suffix.is_empty()
            && s.points.len() >= 2
            && s.label == "Balance"
            && c.width(&val, 15., true).ceil() + suffix_w <= 212.;
        let w = if limits { 212. } else { 376. };
        let font = fitted(c, &val, 38., w - suffix_w);
        let val_w = (c.width(&val, font, true).ceil() + 2.).min(w - suffix_w);
        // Give the reset its own place in the caption. The value can span the
        // whole row without covering the countdown at high precision.
        let title_width = if r.percent.is_some() {
            let note_w = (c.width(&r.note, 13., false).ceil() + 2.).min(207.);
            c.text(
                [408. - note_w, 145., note_w, 25.],
                &r.note,
                13.,
                SUB,
                RIGHT,
                false,
            );
            w - note_w - 12.
        } else {
            w
        };
        c.text([32., 145., title_width, 25.], title, 14., INK, LEFT, true);
        let y = 170.;
        c.text([31., y, val_w, 51.], &val, font, ink, LEFT, true);
        if !suffix.is_empty() {
            c.text(
                [39. + val_w, y + 14., suffix_w, 28.],
                suffix,
                15.,
                SUB,
                LEFT,
                true,
            );
        }
        if let Some(pct) = r.percent {
            rail(c, pct, 236., ink);
        } else if !r.note.is_empty() {
            c.text([32., 222., w, 26.], &r.note, 13., SUB, LEFT, false);
        }
        if limits {
            let (lo, hi) = range(&s.points);
            let [lo, _, hi] = s.ticks(lo, hi);
            c.fill([257., 158., 1., 83.], 0., BORDER);
            for (y, name, value) in [
                (164., tr("最高", "High"), hi),
                (204., tr("最低", "Low"), lo),
            ] {
                c.text([276., y, 45., 26.], name, 13., SUB, LEFT, false);
                let size = fitted(c, &value, 15., 84.);
                c.text([323., y, 85., 26.], &value, size, INK, RIGHT, true);
            }
        }
        if !suffix.is_empty() && s.label == "Balance" && r.note.is_empty() {
            c.text(
                [32., 221., w, 25.],
                tr("余额变化可能包含充值", "Changes may include top-ups"),
                13.,
                SUB,
                LEFT,
                false,
            );
        }
    }
}

fn rail(c: &mut dyn Paint, pct: f32, y: f32, ink: u32) {
    c.fill([32., y, 376., 5.], 2.5, BORDER);
    let w = 376. * pct / 100.;
    if w > 0. {
        c.fill([32., y, w, 5.], 2.5f32.min(w / 2.), ink)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pace_is_measured_at_the_sample_and_expires_at_reset() {
        let mut e = Entry {
            updated: Some(9000),
            ..Default::default()
        };
        let mut s = Series {
            key: "quota/session".into(),
            label: "5 h".into(),
            unit: "%".into(),
            value: Some("35".into()),
            reset: Some(18000),
            ..Default::default()
        };
        assert_eq!(
            pace_note(&e, &s, 10000, false).as_deref(),
            Some("比均匀用量快 15 个百分点")
        );
        assert_eq!(pace_note(&e, &s, 18000, true), None);
        assert_eq!(pace_note(&e, &s, 8999, true), None);
        e.stale = true;
        assert!(pace_note(&e, &s, 10000, true).is_none());
        e.stale = false;
        s.reset = Some(27001);
        assert!(pace_note(&e, &s, 10000, true).is_none());
        s.reset = Some(18000);
        s.value = Some("60".into());
        assert_eq!(
            pace_note(&e, &s, 9000, true).as_deref(),
            Some("10 pp below even pace")
        );
        s.value = Some("110".into());
        assert!(pace_note(&e, &s, 9000, true).is_none());
        s.value = None;
        assert!(pace_note(&e, &s, 9000, true).is_none());
        s.value = Some("0".into());
        s.label = "unknown".into();
        assert!(pace_note(&e, &s, 9000, true).is_none());
    }
    #[test]
    fn weekly_pace_rejects_overflow_and_counters() {
        let e = Entry {
            updated: Some(302400),
            ..Default::default()
        };
        let mut s = Series {
            key: "quota/weekly".into(),
            unit: "%".into(),
            label: "7 d".into(),
            value: Some("50".into()),
            reset: Some(604800),
            ..Default::default()
        };
        assert_eq!(
            pace_note(&e, &s, 303000, true).as_deref(),
            Some("On pace for this period")
        );
        s.unit = "USD".into();
        assert_eq!(pace_note(&e, &s, 303000, true), None);
        s.unit = "%".into();
        s.label = format!("{} d", i64::MAX);
        assert_eq!(pace_note(&e, &s, 303000, true), None);
    }
    #[test]
    fn no_invented_proportions_or_restored_balances() {
        let mut s = Series {
            label: "5 h".into(),
            unit: "%".into(),
            value: Some("0".into()),
            reset: Some(500),
            ..Default::default()
        };
        assert_eq!(Reading::new(&s, 499, false).percent, Some(0.));
        let expired = Reading::new(&s, 500, false);
        assert_eq!(expired.parts(&s), ("—".to_owned(), ""));
        assert_eq!(expired.percent, None);
        assert_eq!(expired.note, "等待新读数");
        s.unit = "raw %".into();
        assert_eq!(Reading::new(&s, 400, true).percent, None);
        s.unit = "CNY".into();
        s.value = Some("20.01".into());
        let r = Reading::new(&s, 400, true);
        assert_eq!(r.percent, None);
        assert_eq!(r.parts(&s), ("20.01".to_owned(), "CNY"));
    }
}
