//! Dashboard layout in logical pixels. Hit testing uses the last rendered controls.
use crate::native::{self, Box2, Canvas};
use agentmochi_ui::{Action, Board, Series, now, range, time};
use windows::core::Result;
use windows_sys::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDOWN, WM_LBUTTONUP};

const INK: u32 = 0x20253b;
const SUB: u32 = 0x59617a;
const VIOLET: u32 = 0x6856da;
const WHITE: u32 = 0xffffff;
const PALE: u32 = 0xebe9ff;
const RED: u32 = 0xbe3452;
#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Action(Action),
    Account(u64, usize),
    Timeline,
    Page(usize),
}
fn inside([x, y, w, h]: Box2, p: [f32; 2]) -> bool {
    p[0] >= x && p[0] < x + w && p[1] >= y && p[1] < y + h
}
pub(super) struct ViewState {
    pub pointer: Option<[f32; 2]>,
    controls: Vec<(Box2, Hit)>,
    pressed: Option<Hit>,
    pending: Option<Hit>,
    focus: Option<usize>,
    account: Option<u64>,
    metric: usize,
    page: Option<usize>,
    en: bool,
}
impl ViewState {
    pub fn new(account: Option<u64>, en: bool) -> Self {
        Self {
            pointer: None,
            controls: vec![],
            pressed: None,
            pending: None,
            focus: None,
            account,
            metric: 0,
            page: None,
            en,
        }
    }
    pub fn mouse(&mut self, msg: u32, pos: [f32; 2]) {
        let hit = self
            .controls
            .iter()
            .find(|(b, _)| inside(*b, pos))
            .map(|v| v.1);
        if msg == WM_LBUTTONDOWN {
            self.focus = None;
            self.pressed = hit
        }
        if msg == WM_LBUTTONUP && self.pressed.take() == hit {
            self.pending = hit
        }
    }
    pub fn key(&mut self, key: usize, shift: bool) {
        let n = self.controls.len();
        if n == 0 {
            return;
        }
        if matches!(key, 13 | 32) {
            self.pending = self.focus.and_then(|i| self.controls.get(i)).map(|v| v.1)
        } else if shift || key == 37 {
            self.focus = Some((self.focus.unwrap_or(0) + n - 1) % n)
        } else {
            self.focus = Some(self.focus.map_or(0, |i| (i + 1) % n))
        }
    }
    fn apply(&mut self) -> Action {
        match self.pending.take() {
            Some(Hit::Action(a)) => return a,
            Some(Hit::Account(id, m)) => {
                self.account = Some(id);
                self.metric = m;
                self.page = None
            }
            Some(Hit::Page(p)) => self.page = Some(p),
            Some(Hit::Timeline) => self.page = if self.page.is_some() { None } else { Some(0) },
            None => {}
        }
        Action::None
    }
    pub fn changing(&self) -> bool {
        matches!(
            self.pending,
            Some(Hit::Account(..) | Hit::Timeline | Hit::Page(_))
        )
    }
    pub fn render(
        &mut self,
        board: Option<&Board>,
        w: u32,
        h: u32,
        scale: f32,
    ) -> Result<(Action, Vec<u8>)> {
        let action = self.apply();
        self.controls.clear();
        let bytes = native::paint(w, h, scale, |c| {
            self.draw(c, board)?;
            if let Some(([x, y, width, height], _)) = self.focus.and_then(|i| self.controls.get(i))
            {
                c.fill([*x + 5., y + height - 3., width - 10., 2.], 1., 0x148d90);
            }
            Ok(())
        })?;
        Ok((action, bytes))
    }
    fn control(&mut self, b: Box2, hit: Hit) -> bool {
        self.controls.push((b, hit));
        self.pointer.is_some_and(|p| inside(b, p))
    }
    fn button(&mut self, c: &Canvas, b: Box2, t: &str, hit: Hit, selected: bool) -> Result<()> {
        let hover = self.control(b, hit);
        if selected || hover {
            c.fill(b, 9., if selected { WHITE } else { PALE })
        }
        c.text(
            b,
            t,
            13.,
            if selected || hover { VIOLET } else { SUB },
            0,
            selected,
        )
    }
    fn draw(&mut self, c: &Canvas, board: Option<&Board>) -> Result<()> {
        let en = self.en;
        let tr = |zh: &'static str, eng: &'static str| if en { eng } else { zh };
        c.gradient([0., 0., 442., 528.], 0., 0xe9eaff, 0xf5f8fd)?;
        c.gradient([19., 17., 25., 25.], 12.5, 0x9a89ff, 0x5441cf)?;
        for x in [27., 33.] {
            c.fill([x, 26., 3., 7.], 1.5, WHITE)
        }
        c.text([52., 9., 115., 40.], "AgentMochi", 17., INK, -1, true)?;
        self.button(
            c,
            [208., 13., 116., 32.],
            if self.page.is_some() {
                tr("‹  返回额度", "‹  Overview")
            } else {
                tr("重置时间线  ›", "24h resets  ›")
            },
            Hit::Timeline,
            self.page.is_some(),
        )?;
        self.button(
            c,
            [330., 13., 56., 32.],
            tr("设置", "Setup"),
            Hit::Action(Action::Settings),
            false,
        )?;
        self.button(
            c,
            [390., 13., 33., 32.],
            "✕",
            Hit::Action(Action::Close),
            false,
        )?;
        let Some(board) = board else {
            return c.text(
                [0., 200., 440., 90.],
                tr("读取中…", "Loading…"),
                16.,
                SUB,
                0,
                false,
            );
        };
        let at = now();
        if let Some(page) = self.page {
            let events = board.resets(at);
            let pages = events.len().div_ceil(8);
            let page = page.min(pages.saturating_sub(1));
            self.page = Some(page);
            c.fill([16., 60., 408., 407.], 18., WHITE);
            c.text(
                [34., 65., 370., 35.],
                tr("未来 24 小时", "Next 24 hours"),
                16.,
                INK,
                -1,
                true,
            )?;
            if events.is_empty() {
                c.text(
                    [20., 200., 400., 60.],
                    tr("暂无已知重置时间", "No known resets"),
                    15.,
                    SUB,
                    0,
                    false,
                )?
            }
            for (i, (t, e, s)) in events.iter().skip(page * 8).take(8).enumerate() {
                let y = 100. + i as f32 * 45.;
                let b = [24., y, 392., 44.];
                if self.control(
                    b,
                    Hit::Account(
                        e.id,
                        e.series.iter().position(|v| v.key == s.key).unwrap_or(0),
                    ),
                ) {
                    c.fill(b, 9., PALE)
                }
                c.fill([35., y + 18., 8., 8.], 4., VIOLET);
                c.text([52., y, 95., 44.], time(*t), 13., VIOLET, -1, true)?;
                c.text(
                    [153., y, 148., 23.],
                    format!("{}  #{}", e.provider, e.id),
                    14.,
                    INK,
                    -1,
                    true,
                )?;
                c.text([153., y + 21., 148., 20.], &e.alias, 12., SUB, -1, false)?;
                c.text(
                    [302., y, 100., 44.],
                    s.label
                        .replace(" h", if en { " h" } else { " 小时" })
                        .replace(" d", if en { " d" } else { " 天" }),
                    13.,
                    SUB,
                    1,
                    false,
                )?;
            }
            if page > 0 {
                self.button(c, [18., 478., 68., 34.], "‹", Hit::Page(page - 1), true)?
            }
            if page + 1 < pages {
                self.button(c, [352., 478., 68., 34.], "›", Hit::Page(page + 1), true)?
            }
            if pages > 0 {
                c.text(
                    [90., 478., 260., 34.],
                    format!(
                        "{}    {} / {}",
                        tr("选择记录查看趋势", "Select to view trend"),
                        page + 1,
                        pages
                    ),
                    13.,
                    SUB,
                    0,
                    false,
                )?
            }
            return Ok(());
        }
        let entries = &board.entries;
        let n = entries.len();
        if n == 0 {
            c.fill([16., 62., 408., 444.], 20., WHITE);
            c.gradient([176., 109., 88., 88.], 44., 0xbfaaff, 0x6250d9)?;
            for x in [203., 226.] {
                c.fill([x, 141., 10., 24.], 5., WHITE)
            }
            c.text(
                [20., 210., 400., 40.],
                tr("还没有启用的账号", "No active accounts"),
                21.,
                INK,
                0,
                true,
            )?;
            c.text(
                [20., 255., 400., 30.],
                tr(
                    "在程序目录打开 PowerShell，添加第一个账号",
                    "In PowerShell, from the app folder, run",
                ),
                14.,
                SUB,
                0,
                false,
            )?;
            let b = [28., 299., 384., 46.];
            c.fill(b, 10., 0xf2f4fc);
            c.text(
                b,
                r".\agentmochi account add deepseek Work --enabled",
                14.,
                VIOLET,
                0,
                true,
            )?;
            c.text(
                [22., 355., 396., 30.],
                tr(
                    "示例仅创建本地账号，监控需另行授权",
                    "Local account only. Monitoring requires consent.",
                ),
                13.,
                SUB,
                0,
                false,
            )?;
            let b = [143., 426., 154., 42.];
            self.control(b, Hit::Action(Action::Settings));
            c.fill(b, 12., VIOLET);
            return c.text(b, tr("偏好设置", "Preferences"), 15., WHITE, 0, true);
        }
        let index = entries
            .iter()
            .position(|e| Some(e.id) == self.account)
            .unwrap_or(0);
        let e = &entries[index];
        if self.account != Some(e.id) {
            self.account = Some(e.id);
            self.metric = 0
        }
        self.metric = self.metric.min(e.series.len().saturating_sub(1));
        let urgent = entries.iter().filter(|e| e.urgent).count();
        if urgent > 0 {
            c.text(
                [159., 12., 49., 34.],
                format!("{urgent} !"),
                14.,
                RED,
                0,
                true,
            )?
        }
        if n > 1 {
            self.button(
                c,
                [12., 60., 30., 34.],
                "❮",
                Hit::Account(entries[(index + n - 1) % n].id, 0),
                false,
            )?;
            self.button(
                c,
                [398., 60., 30., 34.],
                "❯",
                Hit::Account(entries[(index + 1) % n].id, 0),
                false,
            )?;
        }
        let start = index / 3 * 3;
        let width = 357. / (n - start).min(3) as f32;
        for (i, a) in entries.iter().enumerate().skip(start).take(3) {
            let mut name = a.provider.to_string();
            if entries.iter().filter(|v| v.provider == a.provider).count() > 1 {
                name.push_str(&format!(" #{}", a.id))
            }
            if a.urgent {
                name.insert(0, '!')
            }
            self.button(
                c,
                [43. + (i - start) as f32 * width, 60., width - 3., 34.],
                &name,
                Hit::Account(a.id, 0),
                i == index,
            )?;
        }
        c.text(
            [21., 103., 205., 29.],
            format!("{}   #{}", e.provider, e.id),
            14.,
            INK,
            -1,
            true,
        )?;
        c.text([230., 103., 188., 29.], &e.alias, 13., SUB, 1, false)?;
        let first = self.metric / 2 * 2;
        let count = (e.series.len() - first).min(2);
        if count == 0 {
            c.text(
                [20., 145., 400., 145.],
                tr("尚无可用读数", "No reading yet"),
                16.,
                SUB,
                0,
                false,
            )?
        }
        for (i, s) in e.series.iter().enumerate().skip(first).take(2) {
            let w = 416. / count as f32 - 8.;
            let x = 16. + (i - first) as f32 * (w + 8.);
            let selected = i == self.metric;
            let b = [x, 140., w, 155.];
            let hover = self.control(b, Hit::Account(e.id, i));
            c.fill([x, 142., w, 155.], 18., 0xe0e4f5);
            c.fill(
                b,
                18.,
                if selected && count > 1 {
                    0xbbb3fb
                } else if hover {
                    0xb8affb
                } else {
                    WHITE
                },
            );
            c.fill([x + 1.5, 141.5, w - 3., 152.], 16.5, WHITE);
            let expired = s.reset.is_some_and(|t| t <= at);
            let accent = if expired || e.stale {
                SUB
            } else if e.urgent {
                RED
            } else if selected {
                VIOLET
            } else {
                0x087f78
            };
            c.text(
                [x + 17., 151., w - 34., 26.],
                s.title(en),
                14.,
                accent,
                -1,
                true,
            )?;
            let value = s.value.as_deref().filter(|_| !expired);
            let label = match value {
                Some(v) if s.unit == "%" => format!("{v}%"),
                Some(v) => format!("{} {v}", s.unit),
                None => "—".into(),
            };
            c.text(
                [x + 16., 178., w - 32., 52.],
                &label,
                37f32.min((w - 32.) / (0.6 * label.chars().count() as f32)),
                INK,
                -1,
                true,
            )?;
            if s.unit == "%" {
                c.fill([x + 18., 237., w - 36., 6.], 3., 0xeceefa);
                if let Some(v) = s.number().filter(|_| !expired) {
                    let fill = (w - 36.) * (v.clamp(0., 100.) as f32) / 100.;
                    if fill > 0. {
                        c.fill([x + 18., 237., fill, 6.], 3., accent)
                    }
                }
            }
            let sub = match s.reset {
                Some(_) if expired => tr("待新样本", "Awaiting sample").to_string(),
                Some(t) => {
                    let m = t.saturating_sub(at).saturating_add(59) / 60;
                    if en {
                        format!("Resets in {}h {:02}m", m / 60, m % 60)
                    } else {
                        format!("{} 小时 {} 分后重置", m / 60, m % 60)
                    }
                }
                None if s.label == "Balance" && !s.points.is_empty() => {
                    let (lo, hi) = range(&s.points);
                    format!("{}   {lo:.2} – {hi:.2}", tr("图中范围", "Chart range"))
                }
                None => s
                    .used
                    .as_ref()
                    .map(|v| format!("{} {} {v}", tr("已用", "Used"), s.unit))
                    .unwrap_or_else(|| tr("重置时间未知", "Reset unknown").into()),
            };
            c.text([x + 17., 253., w - 34., 29.], sub, 13., SUB, -1, false)?;
        }
        let s = e.series.get(self.metric);
        c.fill([16., 307., 408., 131.], 17., WHITE);
        if let Some(s) = s {
            if e.series.len() > 1 {
                let hit = Hit::Account(e.id, (self.metric + 1) % e.series.len());
                self.control([27., 312., 275., 30.], hit);
                self.button(
                    c,
                    [309., 312., 103., 29.],
                    &format!("{} / {}    ›", self.metric + 1, e.series.len()),
                    hit,
                    false,
                )?;
            }
            c.text(
                [32., 312., 274., 29.],
                format!("{}   {}  {}", tr("趋势", "Trend"), s.title(en), s.unit),
                13.,
                INK,
                -1,
                true,
            )?;
            if s.points.len() >= 2 {
                chart(c, s, self.pointer)?
            }
        }
        if s.is_none_or(|v| v.points.len() < 2) {
            c.text(
                [20., 351., 400., 45.],
                if e.history_error {
                    tr("历史暂不可用", "History unavailable")
                } else {
                    tr("至少需要两条历史记录", "Waiting for two samples")
                },
                14.,
                SUB,
                0,
                false,
            )?;
        }
        c.text(
            [20., 443., 400., 24.],
            if s.is_some_and(|v| v.label == "Balance") {
                tr(
                    "模型占比不可用   ·   余额变化不计作花费",
                    "No model split   ·   Balance changes are not costs",
                )
            } else {
                tr(
                    "本地记录   ·   暂无模型占比数据",
                    "Local samples   ·   Model breakdown unavailable",
                )
            },
            12.,
            SUB,
            0,
            false,
        )?;
        c.text(
            [21., 475., 258., 36.],
            format!(
                "{}  {}",
                if e.stale {
                    tr("待更新", "Stale")
                } else {
                    tr("更新于", "Updated")
                },
                e.updated.map(time).unwrap_or_else(|| "—".into())
            ),
            13.,
            SUB,
            -1,
            false,
        )?;
        let b = [285., 474., 138., 37.];
        let hover = self.control(b, Hit::Action(Action::Details(e.id)));
        c.fill(b, 12., if hover { 0x513cc4 } else { VIOLET });
        c.text(b, tr("账号明细   ›", "Details   ›"), 14., WHITE, 0, true)
    }
}
fn chart(c: &Canvas, s: &Series, pointer: Option<[f32; 2]>) -> Result<()> {
    let t0 = s.points[0].0;
    let end = s.points[s.points.len() - 1].0;
    let (lo, hi) = range(&s.points);
    let project = |(t, v): (i64, f64)| {
        [
            90. + 316. * (t.saturating_sub(t0) as f32 / end.saturating_sub(t0).max(1) as f32),
            if hi > lo {
                400. - 51. * ((v - lo) / (hi - lo)) as f32
            } else {
                374.
            },
        ]
    };
    for (v, y) in [(hi, 349.), (lo, 400.)] {
        c.text(
            [22., y - 10., 60., 20.],
            format!("{v:.2}"),
            11.,
            SUB,
            1,
            false,
        )?;
        c.line([90., y], [406., y], 1., 0xe6eafa);
    }
    c.area(
        &s.points.iter().copied().map(project).collect::<Vec<_>>(),
        400.,
    )?;
    let mut prev = project(s.points[0]);
    for &sample in s.points.iter().skip(1) {
        let p = project(sample);
        c.line(prev, p, 2.4, VIOLET);
        c.fill([prev[0] - 1.2, prev[1] - 1.2, 2.4, 2.4], 1.2, VIOLET);
        prev = p;
    }
    c.fill([prev[0] - 3.5, prev[1] - 3.5, 7., 7.], 3.5, VIOLET);
    if let Some([x, _]) = pointer.filter(|p| inside([89., 343., 322., 64.], *p)) {
        let distance = |v: &(i64, f64)| (project(*v)[0] - x).abs();
        if let Some(&sample) = s
            .points
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
        {
            let [x, y] = project(sample);
            c.line([x, 344.], [x, 404.], 1., 0xbfb6f3);
            c.fill([x - 5., y - 5., 10., 10.], 5., VIOLET);
            c.fill([x - 2., y - 2., 4., 4.], 2., WHITE);
            let b = [24., 311., 392., 31.];
            c.fill(b, 10., PALE);
            c.text(
                b,
                format!("{}     {} {}", time(sample.0), sample.1, s.unit),
                14.,
                VIOLET,
                0,
                true,
            )?;
        }
    }
    c.text([31., 406., 160., 24.], time(t0), 11., SUB, -1, false)?;
    c.text([245., 406., 162., 24.], time(end), 11., SUB, 1, false)
}
#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_ui::Entry;
    fn click(v: &mut ViewState, p: [f32; 2]) {
        v.mouse(WM_LBUTTONDOWN, p);
        v.mouse(WM_LBUTTONUP, p);
    }
    #[test]
    fn scales_and_switches_without_stale_account_data() {
        let board = Board {
            entries: vec![
                Entry {
                    id: 1,
                    provider: "Claude Code",
                    alias: "a long account name ".repeat(5),
                    series: vec![
                        Series {
                            label: "5 h".into(),
                            value: Some("70".into()),
                            unit: "%".into(),
                            points: vec![(3600, 90.), (7200, 70.)],
                            ..Default::default()
                        },
                        Series {
                            label: "7 d".into(),
                            value: Some("0".into()),
                            unit: "%".into(),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
                Entry {
                    id: 2,
                    provider: "DeepSeek",
                    series: vec![Series {
                        label: "Balance".into(),
                        value: Some("123.45".into()),
                        unit: "CNY".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                Entry {
                    id: 3,
                    provider: "Kimi",
                    ..Default::default()
                },
            ],
        };
        for en in [true, false] {
            for scale in [1f32, 1.25, 1.5, 2.] {
                let mut v = ViewState::new(None, en);
                let draw = |v: &mut ViewState, data: &Board| {
                    v.render(
                        Some(data),
                        (440. * scale) as u32,
                        (526. * scale).ceil() as u32,
                        scale,
                    )
                    .unwrap()
                };
                let (_, bytes) = draw(&mut v, &board);
                if let Some(dir) = std::env::var_os("MOCHI_TEST_FRAMES") {
                    let w = (440. * scale) as u32;
                    let h = (526. * scale).ceil() as u32;
                    std::fs::write(
                        std::path::PathBuf::from(dir).join(format!("dashboard-{en}-{w}-{h}.raw")),
                        &bytes,
                    )
                    .unwrap();
                }
                assert!(bytes.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
                click(&mut v, [300., 200.]);
                assert!(v.changing());
                draw(&mut v, &board);
                assert_eq!(v.metric, 1);
                click(&mut v, [220., 72.]);
                let (_, money) = draw(&mut v, &board);
                assert_eq!((v.account, v.metric), (Some(2), 0));
                assert_ne!(bytes, money);
                click(&mut v, [335., 78.]);
                let (_, empty) = draw(&mut v, &board);
                assert_ne!(money, empty);
                click(&mut v, [310., 490.]);
                assert_eq!(draw(&mut v, &board).0, Action::Details(3));
                v.key(9, false);
                v.key(13, false);
                draw(&mut v, &board);
                assert_eq!(v.page, Some(0));
                click(&mut v, [270., 24.]);
                draw(&mut v, &Board::default());
                click(&mut v, [204., 450.]);
                assert_eq!(draw(&mut v, &Board::default()).0, Action::Settings);
            }
        }
    }
}
