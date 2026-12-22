//! On-demand dashboard. No handles, network access or persistence.
use chrono::{DateTime, Local};
use egui::{Align2 as A, Color32 as C, *};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};

pub type Loader = Box<dyn Fn() -> Board + Send>;
#[derive(Default)]
pub struct Board {
    pub entries: Vec<Entry>,
}
#[derive(Default)]
pub struct Entry {
    pub id: u64,
    pub provider: &'static str,
    pub alias: String,
    pub updated: Option<i64>,
    pub stale: bool,
    pub urgent: bool,
    pub history_error: bool,
    pub series: Vec<Series>,
}
#[derive(Default)]
pub struct Series {
    pub key: String,
    pub label: String,
    pub unit: String,
    pub value: Option<String>,
    pub used: Option<String>,
    pub reset: Option<i64>,
    pub points: Vec<(i64, f64)>,
}
impl Series {
    pub fn number(&self) -> Option<f64> {
        self.value
            .as_ref()?
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
    }
    pub fn title(&self, en: bool) -> String {
        match (self.label.as_str(), en) {
            ("Balance", false) => "可用余额".into(),
            ("Credits", false) => "积分".into(),
            ("Key", false) => "Key 余额".into(),
            (_, false) if self.unit == "%" => format!(
                "{} 剩余",
                self.label.replace(" h", " 小时").replace(" d", " 天")
            ),
            (_, true) if self.unit == "%" => format!("{} left", self.label),
            _ => self.label.clone(),
        }
    }
}
impl Board {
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
pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
pub fn time(t: i64) -> String {
    local_time(t, &Local)
}
fn local_time<T: chrono::TimeZone>(t: i64, zone: &T) -> String
where
    T::Offset: std::fmt::Display,
{
    DateTime::from_timestamp(t, 0)
        .map(|d| d.with_timezone(zone).format("%m/%d %H:%M").to_string())
        .unwrap_or_else(|| "—".into())
}
const WHITE: C = C::from_rgb(243, 245, 255);
const MUTED: C = C::from_rgb(158, 172, 193);
const TILE: C = C::from_rgb(29, 37, 51);
const BG: C = C::from_rgb(15, 20, 30);
const ACCENT: C = C::from_rgb(104, 232, 200);
fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
fn text(p: &Painter, r: Rect, align: A, t: impl ToString, size: f32, c: C) {
    p.with_clip_rect(r).text(
        align.pos_in_rect(&r),
        align,
        t.to_string(),
        FontId::proportional(size),
        c,
    );
}
fn button(ui: &mut Ui, r: Rect, t: &str, active: bool) -> bool {
    let response = ui.allocate_rect(r, Sense::click());
    let hover = response.hovered();
    if active || hover {
        ui.painter().rect_filled(
            r,
            8.,
            if active {
                C::from_rgb(48, 61, 81)
            } else {
                TILE
            },
        );
    }
    text(
        ui.painter(),
        r.shrink(2.),
        A::CENTER_CENTER,
        t,
        14.,
        if active || hover { WHITE } else { MUTED },
    );
    response.clicked()
}
#[derive(Default, Copy, Clone, Debug, PartialEq)]
pub enum Action {
    #[default]
    None,
    Close,
    Settings,
    Details(u64),
}
#[derive(Default)]
struct Selection {
    account: Option<u64>,
    metric: usize,
    timeline: bool,
    page: usize,
}
pub struct Dashboard {
    ctx: Context,
    renderer: EguiSoftwareRender,
    pub board: Option<Board>,
    selection: Selection,
    en: bool,
    pub pixels: Vec<[u8; 4]>,
    pub events: Vec<Event>,
}
pub use egui::{Event, Modifiers, PointerButton, pos2};
impl Dashboard {
    pub fn new(account: Option<u64>, en: bool) -> Self {
        let ctx = Context::default();
        let mut fonts = FontDefinitions::default();
        if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\msyh.ttc") {
            fonts
                .font_data
                .insert("yahei".into(), FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .push("yahei".into());
            ctx.set_fonts(fonts);
        }
        Self {
            ctx,
            renderer: EguiSoftwareRender::new(ColorFieldOrder::Bgra),
            board: None,
            selection: Selection {
                account,
                ..Default::default()
            },
            en,
            pixels: vec![],
            events: vec![],
        }
    }
    pub fn frame(&mut self, w: usize, h: usize, scale: f32) -> Action {
        let mut input = RawInput {
            screen_rect: Some(rect(0., 0., w as f32 / scale, h as f32 / scale)),
            events: std::mem::take(&mut self.events),
            ..Default::default()
        };
        input
            .viewports
            .entry(ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(scale);
        let mut action = Action::None;
        let output = self.ctx.run_ui(input, |ui| {
            action = draw(ui, self.board.as_ref(), &mut self.selection, self.en, now());
        });
        let jobs = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        self.pixels.resize(w * h, [0; 4]);
        self.renderer.render(
            &mut BufferMutRef::new(&mut self.pixels, w, h),
            &jobs,
            &output.textures_delta,
            output.pixels_per_point,
        );
        action
    }
}

fn tint(name: &str) -> C {
    match name {
        "Claude Code" => C::from_rgb(255, 166, 118),
        "Codex" => C::from_rgb(186, 165, 255),
        "DeepSeek" => C::from_rgb(104, 181, 255),
        "Kimi" => C::from_rgb(167, 183, 255),
        _ => ACCENT,
    }
}

fn brand(p: &Painter) {
    let center = pos2(31., 30.);
    p.circle_filled(center, 11., ACCENT);
    p.rect_filled(rect(20., 28., 22., 12.), 5., ACCENT);
    for x in [26., 33.] {
        p.rect_filled(rect(x, 28., 3., 5.), 1.5, BG);
    }
}

fn area(p: &Painter, points: &[Pos2], color: C) {
    let mut mesh = Mesh::default();
    for (i, &point) in points.iter().enumerate() {
        mesh.colored_vertex(point, color.gamma_multiply(0.29));
        mesh.colored_vertex(pos2(point.x, 405.), C::TRANSPARENT);
        if i > 0 {
            let j = i as u32 * 2;
            mesh.add_triangle(j - 2, j - 1, j);
            mesh.add_triangle(j, j - 1, j + 1);
        }
    }
    p.add(Shape::mesh(mesh));
}

pub fn range(points: &[(i64, f64)]) -> (f64, f64) {
    points
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), (_, v)| {
            (l.min(*v), h.max(*v))
        })
}

fn nearest(points: &[Pos2], x: f32) -> Option<usize> {
    points
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (a.x - x).abs().total_cmp(&(b.x - x).abs()))
        .map(|(i, _)| i)
}

fn draw(ui: &mut Ui, board: Option<&Board>, sel: &mut Selection, en: bool, at: i64) -> Action {
    let tr = |zh: &'static str, eng: &'static str| if en { eng } else { zh };
    let p = ui.painter().clone();
    p.rect_filled(ui.max_rect(), 0., BG);
    brand(&p);
    text(
        &p,
        rect(51., 12., 110., 36.),
        A::LEFT_CENTER,
        "AgentMochi",
        18.,
        WHITE,
    );
    if button(
        ui,
        rect(202., 14., 124., 31.),
        if sel.timeline {
            tr("‹  返回额度", "‹  Overview")
        } else {
            tr("重置时间线  ›", "24h resets  ›")
        },
        sel.timeline,
    ) {
        sel.timeline = !sel.timeline;
        sel.page = 0;
    }
    if button(ui, rect(331., 14., 56., 31.), tr("设置", "Setup"), false) {
        return Action::Settings;
    }
    if button(ui, rect(389., 12., 36., 35.), "×", false) {
        return Action::Close;
    }
    let Some(board) = board else {
        text(
            &p,
            rect(20., 160., 400., 70.),
            A::CENTER_CENTER,
            tr("正在读取本机记录…", "Reading local data…"),
            16.,
            MUTED,
        );
        return Action::None;
    };
    if sel.timeline {
        let events = board.resets(at);
        sel.page = sel.page.min(events.len().saturating_sub(1) / 8);
        text(
            &p,
            rect(20., 62., 390., 30.),
            A::LEFT_CENTER,
            tr(
                "接下来 24 小时   ·   本地时间",
                "Next 24 hours   ·   Local time",
            ),
            16.,
            WHITE,
        );
        if events.is_empty() {
            text(
                &p,
                rect(20., 170., 400., 40.),
                A::CENTER_CENTER,
                tr("暂无已知重置", "No known resets"),
                16.,
                MUTED,
            );
        }
        for (i, (t, e, s)) in events.iter().skip(sel.page * 8).take(8).enumerate() {
            let y = 100. + i as f32 * 46.;
            let row = rect(17., y, 405., 42.);
            let response = ui.allocate_rect(row, Sense::click());
            if response.hovered() {
                p.rect_filled(row, 9., TILE);
            }
            let c = tint(e.provider);
            if i + 1 < (events.len() - sel.page * 8).min(8) {
                p.line_segment(
                    [pos2(36., y + 21.), pos2(36., y + 67.)],
                    Stroke::new(1.5_f32, C::from_rgb(55, 68, 88)),
                );
            }
            p.circle_filled(pos2(36., y + 21.), 6., BG);
            p.circle_stroke(pos2(36., y + 21.), 4., Stroke::new(2_f32, c));
            text(&p, rect(52., y, 97., 42.), A::LEFT_CENTER, time(*t), 13., c);
            text(
                &p,
                rect(155., y, 152., 22.),
                A::LEFT_CENTER,
                format!("{}  #{}", e.provider, e.id),
                14.,
                WHITE,
            );
            text(
                &p,
                rect(155., y + 21., 152., 18.),
                A::LEFT_CENTER,
                &e.alias,
                12.,
                MUTED,
            );
            text(
                &p,
                rect(310., y, 100., 42.),
                A::RIGHT_CENTER,
                if en {
                    s.label.clone()
                } else {
                    s.label.replace(" h", " 小时").replace(" d", " 天")
                },
                14.,
                MUTED,
            );
            if response.clicked() {
                sel.account = Some(e.id);
                sel.metric = e.series.iter().position(|v| v.key == s.key).unwrap_or(0);
                sel.timeline = false;
            }
        }
        if sel.page > 0 && button(ui, rect(18., 478., 68., 34.), "‹", false) {
            sel.page -= 1;
        }
        if events.len() > (sel.page + 1) * 8 && button(ui, rect(352., 478., 68., 34.), "›", false)
        {
            sel.page += 1;
        }
        if !events.is_empty() {
            text(
                &p,
                rect(90., 478., 260., 34.),
                A::CENTER_CENTER,
                format!(
                    "{}   ·   {} / {}",
                    tr("选择记录查看趋势", "Select to view trend"),
                    sel.page + 1,
                    events.len().div_ceil(8)
                ),
                13.,
                MUTED,
            );
        }
        return Action::None;
    }
    let n = board.entries.len();
    if n == 0 {
        let center = pos2(220., 142.);
        p.circle_filled(center, 54., C::from_rgb(26, 49, 55));
        p.circle_stroke(center, 44., egui::Stroke::new(2_f32, ACCENT));
        p.circle_filled(center, 21., ACCENT);
        p.rect_filled(rect(199., 142., 42., 18.), 8., ACCENT);
        for x in [211., 224.] {
            p.rect_filled(rect(x, 138., 5., 10.), 2.5, BG);
        }
        text(
            &p,
            rect(12., 212., 416., 40.),
            A::CENTER_CENTER,
            tr("还没有启用的账号", "No active accounts"),
            21.,
            WHITE,
        );
        text(
            &p,
            rect(12., 257., 416., 30.),
            A::CENTER_CENTER,
            tr(
                "在程序目录打开 PowerShell，添加第一个账号",
                "In PowerShell, from the app folder, run",
            ),
            14.,
            MUTED,
        );
        p.rect_filled(rect(16., 302., 408., 50.), 10., C::from_rgb(30, 42, 55));
        text(
            &p,
            rect(16., 302., 408., 50.),
            A::CENTER_CENTER,
            r".\agentmochi account add deepseek Work --enabled",
            14.,
            ACCENT,
        );
        text(
            &p,
            rect(10., 362., 420., 30.),
            A::CENTER_CENTER,
            tr(
                "示例仅创建本地账号，监控需另行授权",
                "Creates a local account only. Monitoring needs consent.",
            ),
            13.,
            MUTED,
        );
        if button(
            ui,
            rect(138., 438., 164., 40.),
            tr("偏好设置", "Preferences"),
            true,
        ) {
            return Action::Settings;
        }
        return Action::None;
    }
    let mut index = board
        .entries
        .iter()
        .position(|e| Some(e.id) == sel.account)
        .unwrap_or(0);
    p.rect_filled(rect(16., 57., 408., 40.), 12., TILE);
    if n > 1 && button(ui, rect(12., 60., 30., 34.), "‹", false) {
        index = (index + n - 1) % n;
    }
    if n > 1 && button(ui, rect(398., 60., 30., 34.), "›", false) {
        index = (index + 1) % n;
    }
    let urgent = board.entries.iter().filter(|a| a.urgent).count();
    if urgent > 0 {
        text(
            &p,
            rect(154., 14., 63., 31.),
            A::CENTER_CENTER,
            if en {
                format!("{urgent} urgent")
            } else {
                format!("{urgent} 告急")
            },
            13.,
            C::from_rgb(255, 151, 128),
        );
    }
    let start = index / 3 * 3;
    let tab_width = 357. / (n - start).min(3) as f32;
    for (i, a) in board.entries.iter().enumerate().skip(start).take(3) {
        let mut label = if board
            .entries
            .iter()
            .filter(|e| e.provider == a.provider)
            .count()
            > 1
        {
            format!("{} #{}", a.provider, a.id)
        } else {
            a.provider.into()
        };
        if a.urgent {
            label.insert(0, '!');
        }
        if button(
            ui,
            rect(
                43. + (i - start) as f32 * tab_width,
                60.,
                tab_width - 4.,
                34.,
            ),
            &label,
            i == index,
        ) {
            index = i;
        }
    }
    let e = &board.entries[index];
    if sel.account != Some(e.id) {
        sel.account = Some(e.id);
        sel.metric = 0;
    }
    sel.metric = sel.metric.min(e.series.len().saturating_sub(1));
    text(
        &p,
        rect(20., 105., 216., 28.),
        A::LEFT_CENTER,
        format!("{}  ·  #{}", e.provider, e.id),
        17.,
        WHITE,
    );
    text(
        &p,
        rect(241., 105., 178., 28.),
        A::RIGHT_CENTER,
        &e.alias,
        14.,
        MUTED,
    );
    let accent = tint(e.provider);
    let start = sel.metric / 2 * 2;
    let visible = e.series.iter().skip(start).take(2);
    let visible_count = visible.len();
    let width = 400. / visible_count.max(1) as f32;
    if e.series.is_empty() {
        text(
            &p,
            rect(20., 175., 400., 80.),
            A::CENTER_CENTER,
            tr("尚无可用读数", "No reading yet"),
            16.,
            MUTED,
        );
    }
    for (i, s) in visible.enumerate() {
        let x = 20. + width * (i as f32 + 0.5);
        let r = rect(x - width / 2., 140., width, 156.);
        let response = ui.allocate_rect(r, Sense::click());
        if response.clicked() {
            sel.metric = start + i;
        }
        let card = r.shrink2(vec2(3., 0.));
        p.rect_filled(card, 14., TILE);
        let selected = sel.metric == start + i;
        if selected || response.hovered() {
            p.rect_filled(
                card,
                14.,
                accent.gamma_multiply(if response.hovered() { 0.12 } else { 0.055 }),
            );
            p.rect_stroke(
                card,
                14.,
                Stroke::new(1_f32, accent.gamma_multiply(0.5)),
                StrokeKind::Inside,
            );
        }
        let expired = s.reset.is_some_and(|t| t <= at);
        let c = if expired || e.stale { MUTED } else { accent };
        text(
            &p,
            rect(r.left(), 144., width, 24.),
            A::CENTER_CENTER,
            s.title(en),
            14.,
            if sel.metric == start + i { c } else { WHITE },
        );
        let center = pos2(x, 216.);
        let value = if expired { None } else { s.value.as_deref() };
        if s.unit == "%" {
            p.circle_stroke(center, 42., Stroke::new(7_f32, C::from_rgb(56, 67, 86)));
            if let Some(v) = s.number().filter(|v| !expired && *v > 0.) {
                let points: Vec<_> = (0..=96)
                    .map(|i| {
                        center
                            + Vec2::angled(
                                std::f32::consts::TAU
                                    * (i as f32 / 96. * (v.min(100.) as f32 / 100.) - 0.25),
                            ) * 42.
                    })
                    .collect();
                for tip in [points[0], points[96]] {
                    p.circle_filled(tip, 3.5, c);
                }
                p.add(Shape::line(points, Stroke::new(7_f32, c)));
            }
        }
        let t = match value {
            Some(v) if s.unit == "%" => format!("{v}%"),
            Some(v) => format!("{} {v}", s.unit),
            None => "—".into(),
        };
        text(
            &p,
            rect(r.left(), 192., width, 48.),
            A::CENTER_CENTER,
            &t,
            if s.unit != "%" && t.len() < 13 && visible_count == 1 {
                36.
            } else if t.len() > 5 {
                15.
            } else {
                25.
            },
            WHITE,
        );
        let sub = match s.reset {
            Some(_) if expired => tr("待新样本", "Awaiting sample").into(),
            Some(t) => {
                let m = (t - at + 59) / 60;
                match (en, m) {
                    (true, _) => format!("Resets in {}h {:02}m", m / 60, m % 60),
                    (_, 0..60) => format!("{m} 分钟后重置"),
                    (_, 60..1440) if m % 60 == 0 => format!("{} 小时后重置", m / 60),
                    (_, 60..1440) => format!("{} 小时 {} 分后重置", m / 60, m % 60),
                    _ => format!("{} 天 {} 小时后重置", m / 1440, m / 60 % 24),
                }
            }
            None if s.label == "Balance" && s.points.len() >= 2 && visible_count == 1 => {
                let (lo, hi) = range(&s.points);
                format!("{}  {lo:.2}   –   {hi:.2}", tr("图中范围", "Chart range"))
            }
            None => s
                .used
                .as_ref()
                .map(|v| format!("{} {} {v}", tr("已用", "Used"), s.unit))
                .unwrap_or_default(),
        };
        text(
            &p,
            rect(r.left(), 265., width, 24.),
            A::CENTER_CENTER,
            sub,
            13.,
            MUTED,
        );
    }
    p.rect_filled(rect(18., 307., 404., 128.), 13., TILE);
    if let Some(s) = e.series.get(sel.metric) {
        let heading = rect(32., 314., 270., 26.);
        text(
            &p,
            heading,
            A::LEFT_CENTER,
            format!(
                "{}   ·   {}{}",
                tr("趋势", "Trend"),
                s.title(en),
                if s.unit.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", s.unit)
                }
            ),
            14.,
            WHITE,
        );
        if ui.allocate_rect(heading, Sense::click()).clicked() {
            sel.metric = (sel.metric + 1) % e.series.len();
        }
        if e.series.len() > 1
            && button(
                ui,
                rect(307., 314., 106., 26.),
                &format!("{} / {}   ›", sel.metric + 1, e.series.len()),
                false,
            )
        {
            sel.metric = (sel.metric + 1) % e.series.len();
        }
        if s.points.len() >= 2 {
            let (t0, _) = s.points[0];
            let t1 = s.points.last().unwrap().0;
            let (lo, hi) = range(&s.points);
            let y = |v: f64| {
                if hi == lo {
                    375.
                } else {
                    399. - ((v - lo) / (hi - lo) * 48.) as f32
                }
            };
            for v in [lo, hi].into_iter().take(if lo == hi { 1 } else { 2 }) {
                p.line_segment(
                    [pos2(93., y(v)), pos2(406., y(v))],
                    Stroke::new(1_f32, C::from_rgb(58, 69, 90)),
                );
                text(
                    &p,
                    rect(24., y(v) - 9., 62., 18.),
                    A::RIGHT_CENTER,
                    format!("{v:.2}"),
                    11.,
                    MUTED,
                );
            }
            let points: Vec<_> = s
                .points
                .iter()
                .map(|(t, v)| {
                    pos2(
                        93. + 313. * ((*t - t0) as f32 / (t1 - t0).max(1) as f32),
                        y(*v),
                    )
                })
                .collect();
            area(&p, &points, accent);
            let hovered = ui
                .input(|i| i.pointer.hover_pos())
                .filter(|pos| rect(90., 344., 322., 62.).contains(*pos))
                .and_then(|pos| nearest(&points, pos.x));
            let idx = hovered.unwrap_or(points.len() - 1);
            let point = points[idx];
            p.add(Shape::line(points, Stroke::new(2.2_f32, accent)));
            if hovered.is_some() {
                p.line_segment(
                    [pos2(point.x, 344.), pos2(point.x, 405.)],
                    Stroke::new(1_f32, accent),
                );
                let (t, v) = s.points[idx];
                let tip = rect((point.x - 99.).clamp(24., 216.), 311., 200., 31.);
                p.rect_filled(rect(21., 310., 396., 33.), 7., TILE);
                p.rect_filled(tip, 7., BG);
                text(
                    &p,
                    tip,
                    A::CENTER_CENTER,
                    format!("{}    {v} {}", time(t), s.unit),
                    13.,
                    WHITE,
                );
            }
            p.circle_filled(point, 6., accent.gamma_multiply(0.24));
            p.circle_filled(point, 3.4, accent);
            text(
                &p,
                rect(32., 406., 160., 22.),
                A::LEFT_CENTER,
                time(t0),
                12.,
                MUTED,
            );
            text(
                &p,
                rect(235., 406., 170., 22.),
                A::RIGHT_CENTER,
                time(t1),
                12.,
                MUTED,
            );
        }
    }
    if e.series.get(sel.metric).is_none_or(|s| s.points.len() < 2) {
        text(
            &p,
            rect(20., 350., 400., 42.),
            A::CENTER_CENTER,
            if e.history_error {
                tr("历史暂不可用", "History unavailable")
            } else {
                tr("至少需要两条历史记录", "Waiting for two samples")
            },
            14.,
            MUTED,
        );
    }
    text(
        &p,
        rect(20., 442., 400., 24.),
        A::LEFT_CENTER,
        if e.series
            .get(sel.metric)
            .is_some_and(|s| s.label == "Balance")
        {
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
        13.,
        MUTED,
    );
    text(
        &p,
        rect(20., 476., 258., 34.),
        A::LEFT_CENTER,
        format!(
            "{}  {}",
            if e.stale {
                tr("待更新", "Stale")
            } else {
                tr("更新于", "Updated")
            },
            e.updated.map(time).unwrap_or_default()
        ),
        13.,
        MUTED,
    );
    let details = rect(285., 476., 135., 34.);
    let response = ui.allocate_rect(details, Sense::click());
    p.rect_filled(
        details,
        10.,
        if response.hovered() { WHITE } else { accent },
    );
    text(
        &p,
        details,
        A::CENTER_CENTER,
        tr("账号明细  ›", "Details  ›"),
        14.,
        BG,
    );
    if response.clicked() {
        return Action::Details(e.id);
    }
    Action::None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hover_and_exit_repaint_at_each_scale() {
        for scale in [1.0, 1.25, 1.5, 2.] {
            let mut panel = Dashboard::new(None, scale > 1.4);
            panel.board = Some(Board {
                entries: vec![Entry {
                    provider: "DeepSeek",
                    series: vec![Series {
                        label: "Balance".into(),
                        unit: "CNY".into(),
                        value: Some("6".into()),
                        points: vec![(10, 4.), (30, 6.)],
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
            });
            let (w, h) = ((440. * scale) as usize, (526. * scale) as usize);
            panel.frame(w, h, scale);
            panel.frame(w, h, scale);
            let before = panel.pixels.clone();
            panel.events.push(Event::PointerMoved(pos2(120., 370.)));
            panel.frame(w, h, scale);
            assert!(before != panel.pixels);
            panel.events.push(Event::PointerGone);
            panel.frame(w, h, scale);
            assert!(before == panel.pixels);
        }
    }
    #[test]
    fn hover_uses_sample_time_not_index() {
        let pts = [pos2(93., 370.), pos2(96., 380.), pos2(406., 350.)];
        assert_eq!(nearest(&pts, 90.), Some(0));
        assert_eq!(nearest(&pts, 230.), Some(1));
        assert_eq!(nearest(&pts, 410.), Some(2));
        assert_eq!(nearest(&[], 100.), None);
    }
    #[test]
    fn ordered_timeline_excludes_unknown_past_and_beyond_24h() {
        let board = Board {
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
            local_time(0, &chrono::FixedOffset::west_opt(8 * 3600).unwrap()),
            "12/31 16:00"
        );
        assert_eq!(
            local_time(0, &chrono::FixedOffset::east_opt(8 * 3600).unwrap()),
            "01/01 08:00"
        );
    }
}
