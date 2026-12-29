use super::chrome::chevron;
use super::*;

pub(super) fn nearest(points: &[Point], x: f32) -> Option<usize> {
    // Points are in chronological order and therefore also in screen order.
    let i = points.partition_point(|p| p[0] < x);
    match i {
        0 if points.is_empty() => None,
        0 => Some(0),
        i if i == points.len() || x - points[i - 1][0] <= points[i][0] - x => Some(i - 1),
        _ => Some(i),
    }
}

fn project(series: &Series, points: &mut Vec<Point>) -> (f64, f64) {
    let first = series.points[0].0;
    let span = series.points.last().unwrap().0.saturating_sub(first).max(1) as f32;
    let (lo, hi) = range(&series.points);
    let [left, top, w, h] = PLOT;
    points.extend(series.points.iter().map(|&(time, v)| {
        let x = left + w * time.saturating_sub(first) as f32 / span;
        let y = if hi > lo {
            top + h * ((hi - v) / (hi - lo)) as f32
        } else {
            top + h / 2.
        };
        [x, y]
    }));
    (lo, hi)
}

impl View {
    pub(super) fn chart(
        &mut self,
        c: &mut dyn Paint,
        e: &Entry,
        s: &Series,
        recent: Option<&crate::RecentUsage>,
    ) -> bool {
        let tr = tr(self.en);
        let n = e.series.len();
        if n > 1 {
            let b = [333., 272., 78., 30.];
            let hover = self.control(b, Hit::Cycle(e.id, (self.metric + 1) % n));
            c.fill(b, 6., if hover { BORDER } else { BASE });
            c.text(
                [336., 272., 51., 30.],
                &format!("{} / {n}", self.metric + 1),
                13.,
                INK,
                CENTER,
                false,
            );
            chevron(c, 397., 287., true, INK);
        }
        let mut head = [32., 270., if n > 1 { 297. } else { 376. }, 34.];
        // The privacy placeholder is not a metric waiting for more samples.
        let private = s.key == "private";
        let range = (!private && s.points.len() >= 2 && !e.history_error)
            .then(|| project(s, &mut self.points));
        let inspect = range.and_then(|_| {
            self.sample
                .map(|i| i.min(self.points.len() - 1))
                .or_else(|| self.hover_sample())
        });
        let heading = if private {
            tr("余额趋势", "Balance trend").into()
        } else {
            s.trend_title(self.en)
        };
        if let Some(rate) = recent.filter(|_| inspect.is_none()) {
            let hourly = &rate.points_per_hour;
            let label = if self.en {
                format!("{hourly} pp/h")
            } else {
                format!("每小时消耗 {hourly} 个百分点")
            };
            let width = c.width(&label, 13., false).ceil() + 2.;
            let gap = 10.;
            let right = if n > 1 { 8. } else { 0. };
            if c.width(&heading, 15., true).ceil() + gap + width + right <= head[2] {
                c.text(
                    [head[0] + head[2] - right - width, head[1], width, head[3]],
                    &label,
                    13.,
                    SUB,
                    RIGHT,
                    false,
                );
                head[2] -= width + gap + right;
            }
        }
        c.text(head, &heading, 15., INK, LEFT, true);
        let Some((lo, hi)) = range else {
            let (title, help) = if private {
                (
                    tr("趋势已隐藏", "Trend hidden"),
                    tr(
                        "在「设置」的「通用」中关闭隐私模式并保存后可查看。",
                        "Turn off privacy mode in General and save to view it.",
                    ),
                )
            } else if e.history_error {
                (
                    tr("无法读取历史记录", "History unavailable"),
                    tr(
                        "请打开账号详情，检查最近一次查询。",
                        "Check the latest query in account details.",
                    ),
                )
            } else if s.unlimited && s.points.is_empty() {
                (
                    tr("没有可绘制的剩余比例", "No percentage to plot"),
                    tr(
                        "不限量的权益不会换算成百分比。",
                        "Unlimited plans have no fixed quota.",
                    ),
                )
            } else if s.points.is_empty() {
                (
                    tr("这个指标还没有历史记录", "No history for this metric"),
                    tr(
                        "有两条记录后，这里会显示趋势。",
                        "The trend appears after two samples.",
                    ),
                )
            } else {
                (
                    tr("已记录一个读数", "One sample saved"),
                    tr(
                        "下一条记录到达后，这里会显示趋势。",
                        "The next sample will start the trend.",
                    ),
                )
            };
            c.text([32., 337., 376., 26.], title, 15., INK, CENTER, true);
            c.text([32., 365., 376., 26.], help, 13., SUB, CENTER, false);
            return false;
        };
        self.control(INSPECT, Hit::Plot);
        let last = self.points.len() - 1;
        let [x, y, w, h] = PLOT;
        let [low, mid, high] = s.ticks(lo, hi);
        let tick = |c: &mut dyn Paint, label: &str, yy| {
            let width = x - 33.;
            let font = (12. * width / c.width(label, 12., false).max(1.)).clamp(10., 12.);
            c.text([23., yy - 10., width, 20.], label, font, SUB, RIGHT, false);
            c.fill([x, yy, w, 1.], 0., BORDER);
        };
        if lo == hi {
            tick(c, &low, y + h * 0.5);
        } else {
            tick(c, &high, y);
            tick(c, &low, y + h);
            if low != mid && high != mid {
                tick(c, &mid, y + h * 0.5);
            }
        }
        c.area(&self.points, y, y + h);
        for p in self.points.windows(2) {
            c.line(p[0], p[1], 2., INK);
            c.fill([p[0][0] - 1., p[0][1] - 1., 2., 2.], 1., INK);
        }
        let [end_x, end_y] = self.points[last];
        c.fill([end_x - 5., end_y - 5., 10., 10.], 5., CARD);
        c.fill([end_x - 3.5, end_y - 3.5, 7., 7.], 3.5, INK);
        if let Some(i) = inspect {
            let [px, py] = self.points[i];
            c.line([px, y - 2.], [px, y + h + 2.], 1., SUB);
            c.fill([px - 5., py - 5., 10., 10.], 5., INK);
            c.fill([px - 2.5, py - 2.5, 5., 5.], 2.5, CARD);
            // Keep the window, currency and metric title anchored while inspecting.
            // The time axis doubles as a readout, outside the plot's hit area.
            let (at, v) = s.points[i];
            let label = if s.is_percentage() {
                format!("{v}%")
            } else if s.unit.is_empty() {
                v.to_string()
            } else {
                format!("{v} {}", s.unit)
            };
            c.text([x - 2., 419., 101., 24.], &time(at), 13., INK, LEFT, false);
            c.text(
                [x + 109., 419., w - 107., 24.],
                &label,
                14.,
                INK,
                RIGHT,
                true,
            );
            return true;
        }
        c.text(
            [x - 2., 419., 155., 24.],
            &time(s.points[0].0),
            12.,
            SUB,
            LEFT,
            false,
        );
        c.text(
            [249., 419., 157., 24.],
            &time(s.points[last].0),
            12.,
            SUB,
            RIGHT,
            false,
        );
        false
    }

    pub(super) fn timeline(&mut self, c: &mut dyn Paint, b: &Board, at: i64) {
        let tr = tr(self.en);
        let events = b.resets(at);
        const PAGE: usize = 5;
        let pages = events.len().div_ceil(PAGE);
        let page = self.page.unwrap_or(0).min(pages.saturating_sub(1));
        self.page = Some(page);
        c.card(52., 460.);
        c.text(
            [32., 59., 225., 32.],
            tr("未来 24 小时", "Next 24 hours"),
            17.,
            INK,
            LEFT,
            true,
        );
        c.text(
            [265., 59., 143., 32.],
            tr("本地时间", "Local time"),
            13.,
            SUB,
            RIGHT,
            false,
        );

        if events.is_empty() {
            c.text(
                [32., 224., 376., 34.],
                tr(
                    "未来 24 小时内暂无已知重置",
                    "No known resets in the next 24 hours",
                ),
                16.,
                INK,
                CENTER,
                true,
            );
            c.text(
                [32., 260., 376., 26.],
                tr(
                    "这里只列出已知重置时间的额度窗口。",
                    "Only quotas with a known reset time appear here.",
                ),
                13.,
                SUB,
                CENTER,
                false,
            );

            return;
        }
        let visible = events.iter().skip(page * PAGE).take(PAGE);
        let count = visible.len();
        for (i, &(t, e, s)) in visible.enumerate() {
            let y = 205. + i as f32 * 50.;
            let bounds = [23., y, 394., 44.];
            let idx = e
                .series
                .iter()
                .position(|v| std::ptr::eq(v, s))
                .unwrap_or(0);
            if self.control(bounds, Hit::Reset(e.id, idx, t)) {
                c.fill(bounds, 6., BASE)
            }
            if i > 0 {
                c.fill([39., y - 3., 1.5, 25.], 0., BORDER)
            }
            if i + 1 < count {
                c.fill([39., y + 22., 1.5, 25.], 0., BORDER)
            }
            c.fill([35.5, y + 18., 8., 8.], 4., INK);
            c.fill([37.5, y + 20., 4., 4.], 2., CARD);
            let moment = time(t);
            let (date, hour) = moment.split_once(' ').unwrap_or(("", "—"));
            c.text([54., y + 1., 57., 23.], hour, 15., INK, LEFT, true);
            c.text([54., y + 22., 57., 19.], date, 12., SUB, LEFT, false);
            if !e.mark.is_empty() {
                c.mark([118., y + 12., 20., 20.], e.mark)
            }
            c.text([149., y + 1., 150., 23.], e.provider, 14., INK, LEFT, true);
            c.text(
                [149., y + 22., 152., 19.],
                &format!("#{}  {}", display_id(e), e.alias),
                12.,
                SUB,
                LEFT,
                false,
            );
            c.text(
                [302., y, 81., 44.],
                &s.period(self.en),
                13.,
                INK,
                RIGHT,
                false,
            );
            chevron(c, 400., y + 22., true, SUB);
        }
        if page > 0 {
            self.arrow(
                c,
                [16., 474., 52., 36.],
                false,
                Hit::Page {
                    target: page - 1,
                    forward: false,
                },
            )
        }
        if page + 1 < pages {
            self.arrow(
                c,
                [372., 474., 52., 36.],
                true,
                Hit::Page {
                    target: page + 1,
                    forward: true,
                },
            )
        }
        // The overview always spans exactly 24 hours. Use elapsed seconds
        // for marker positions even on days with a local daylight-saving change.
        let selected = match self.hover().or(self.focus) {
            Some(Hit::Reset(id, index, moment)) => events.iter().position(|&(t, e, s)| {
                t == moment && e.id == id && e.series.get(index).is_some_and(|v| std::ptr::eq(s, v))
            }),
            _ => None,
        }
        .unwrap_or(page * PAGE);
        let (moment, entry, series) = events[selected];
        c.text(
            [32., 95., 202., 31.],
            &reset_after(moment.saturating_sub(at), self.en),
            16.,
            INK,
            LEFT,
            true,
        );
        c.text(
            [236., 95., 172., 31.],
            &format!("{}  ·  {}", entry.provider, series.period(self.en)),
            13.,
            SUB,
            RIGHT,
            false,
        );
        c.fill([36., 144., 368., 2.], 1., BORDER);
        for tick in 0..=4 {
            let x = 36. + tick as f32 * 92.;
            c.fill([x - 0.75, 141., 1.5, 8.], 0.75, SUB);
            let (b, align) = match tick {
                0 => ([32., 156., 60., 24.], LEFT),
                4 => ([348., 156., 60., 24.], RIGHT),
                _ => ([x - 30., 156., 60., 24.], CENTER),
            };
            let label = if tick == 0 {
                tr("现在", "Now").into()
            } else {
                let t = time(at.saturating_add(tick * 21600));
                t.split_once(' ').map_or("—", |v| v.1).to_owned()
            };
            c.text(b, &label, 12., SUB, align, false);
        }
        let x = |t: i64| 36. + 368. * t.saturating_sub(at) as f32 / 86400.;
        for &(t, _, _) in &events {
            c.fill([x(t) - 4., 141., 8., 8.], 4., INK);
            c.fill([x(t) - 2., 143., 4., 4.], 2., CARD);
        }
        c.fill([x(moment) - 7., 138., 14., 14.], 7., CARD);
        c.fill([x(moment) - 5., 140., 10., 10.], 5., BLUE);
        c.rule(194.);
        let mut hint = tr("选择一条记录查看趋势", "Select a reset to view its trend").to_owned();
        if pages > 1 {
            hint.push_str(&format!("    {} / {pages}", page + 1))
        }
        c.text([74., 474., 292., 36.], &hint, 13., INK, CENTER, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hover_uses_sample_time_not_index() {
        let s = Series {
            points: vec![(10, 30.), (11, 30.), (110, 30.)],
            ..Default::default()
        };
        let mut points = vec![];
        project(&s, &mut points);
        assert_eq!(nearest(&points, 79.), Some(0));
        assert_eq!(nearest(&points, 220.), Some(1));
        assert_eq!(nearest(&points, 411.), Some(2));
        assert_eq!(nearest(&[], 100.), None);
        assert!(points.iter().all(|p| p[1] == PLOT[1] + PLOT[3] * 0.5));
    }
}
