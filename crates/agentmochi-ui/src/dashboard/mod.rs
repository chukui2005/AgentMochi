//! A single layout and input owner for the native popup and its software fallback.
mod chrome;
mod history;
mod readings;
mod software;
#[cfg(test)]
mod tests;

use super::{Action, Board, Entry, Series, brand_parts, palette, prompt, range, reset_after, time};
use egui::Key;
use palette::{BACKGROUND as BASE, BLUE, BORDER, CARD, SECONDARY as SUB, TEXT as INK};
pub use software::{MaskLoader, draw_mark};

pub type Bounds = [f32; 4];
pub type Point = [f32; 2];
const LEFT: i8 = -1;
const RIGHT: i8 = 1;
const CENTER: i8 = 0;
const DANGER: u32 = 0xbe3452;
const PLOT: Bounds = [86., 314., 318., 94.];
const INSPECT: Bounds = [76., 304., 338., 114.];

/// Logical pixels, RGB24 colours. Only the host knows about Windows or the GPU.
pub trait Paint {
    fn tint(&mut self, b: Bounds, radius: f32, color: u32, opacity: f32);
    fn line(&mut self, a: Point, b: Point, width: f32, color: u32);
    fn text(&mut self, b: Bounds, text: &str, size: f32, color: u32, align: i8, bold: bool);
    fn width(&mut self, text: &str, size: f32, bold: bool) -> f32;
    fn area(&mut self, points: &[Point], top: f32, bottom: f32);
    fn mark(&mut self, b: Bounds, mark: &'static str);
}

impl dyn Paint + '_ {
    fn fill(&mut self, b: Bounds, r: f32, color: u32) {
        self.tint(b, r, color, 1.);
    }
    fn rule(&mut self, y: f32) {
        self.fill([32., y, 376., 1.], 0., BORDER);
    }
    fn card(&mut self, top: f32, bottom: f32) {
        self.fill([16., top, 408., bottom - top], 8., BORDER);
        self.fill([17., top + 1., 406., bottom - top - 2.], 7., CARD);
    }
}

fn tr(en: bool) -> impl Fn(&'static str, &'static str) -> &'static str {
    move |zh, eng| if en { eng } else { zh }
}
fn inside([x, y, w, h]: Bounds, p: Point) -> bool {
    p[0] >= x && p[0] < x + w && p[1] >= y && p[1] < y + h
}

fn relay_id(s: &Series) -> Option<u64> {
    s.key.strip_prefix("relay/")?.parse().ok()
}

// A relay's internal entry ID is allocated backwards from u64::MAX to keep
// selection unambiguous. Only present the ID the user sees in site settings.
fn display_id(e: &Entry) -> u64 {
    e.series.first().and_then(relay_id).unwrap_or(e.id)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Action(Action),
    Timeline,
    Page { target: usize, forward: bool },
    Previous(u64),
    Next(u64),
    Tab(u64),
    Reading(u64, usize),
    Cycle(u64, usize),
    Reset(u64, usize, i64),
    Plot,
}

pub struct View {
    en: bool,
    interacted: bool,
    first_tab: usize,
    account: Option<u64>,
    metric: usize,
    metric_key: Option<String>,
    page: Option<usize>,
    controls: Vec<(Bounds, Hit)>,
    pointer: Option<Point>,
    pressed: Option<Hit>,
    pending: Option<Hit>,
    focus: Option<Hit>,
    points: Vec<Point>,
    sample: Option<usize>,
    reading_change: Option<i64>,
}

impl View {
    pub fn new(account: Option<u64>, en: bool) -> Self {
        Self {
            en,
            interacted: false,
            first_tab: 0,
            account,
            metric: 0,
            metric_key: None,
            page: None,
            controls: vec![],
            pointer: None,
            pressed: None,
            pending: None,
            focus: None,
            points: vec![],
            sample: None,
            reading_change: None,
        }
    }
    /// A direct launch may open the dashboard before the tray finishes its
    /// initial read. Never replace a choice the user has already made.
    pub fn first_preferences(&mut self, account: Option<u64>, en: bool) -> bool {
        let language_changed = self.en != en;
        self.en = en;
        if !self.interacted
            && let Some(id) = account
            && self.account != account
        {
            self.select(id, 0);
            return true;
        }
        language_changed
    }
    /// A direct click on a different taskbar item should retarget this
    /// popup. A second click on the current item keeps the toggle gesture.
    pub fn switch_from_taskbar(&mut self, id: u64) -> bool {
        if self.account == Some(id) {
            return false;
        }
        self.interacted = true;
        self.pending = None;
        self.pressed = None;
        self.focus = None;
        self.pointer = None;
        self.select(id, 0);
        true
    }

    fn hit_at(&self, pos: Point) -> Option<Hit> {
        self.controls
            .iter()
            .find(|(b, _)| inside(*b, pos))
            .map(|v| v.1)
    }
    fn hover(&self) -> Option<Hit> {
        self.pointer.and_then(|p| self.hit_at(p))
    }
    fn hover_sample(&self) -> Option<usize> {
        let pos = self.pointer.filter(|p| inside(INSPECT, *p))?;
        history::nearest(&self.points, pos[0])
    }
    pub fn move_pointer(&mut self, pos: Point) -> bool {
        if self.pointer == Some(pos) {
            return false;
        }
        let before = (self.hover(), self.hover_sample());
        self.pointer = Some(pos);
        let changed = before != (self.hover(), self.hover_sample());
        if self.hover() == Some(Hit::Plot) && self.sample.take().is_some() {
            return true;
        }
        changed
    }
    pub fn leave(&mut self) {
        self.pointer = None;
        self.pressed = None;
    }
    pub fn mouse(&mut self, down: bool, pos: Point) {
        let hit = self.hit_at(pos);
        if down {
            self.interacted |= hit.is_some();
            self.focus = None;
            self.sample = None;
            self.pressed = hit;
        } else if self.pressed.take() == hit {
            self.pending = hit;
        }
    }
    pub fn key(&mut self, key: Key, shift: bool) {
        let n = self.controls.len();
        if n == 0 {
            return;
        }
        self.interacted = true;
        self.pointer = None; // A parked mouse must not override keyboard inspection.
        if self.focus == Some(Hit::Plot) && !self.points.is_empty() {
            let last = self.points.len() - 1;
            let i = self.sample.unwrap_or(last).min(last);
            self.sample = Some(match key {
                Key::Home => 0,
                Key::End => last,
                Key::ArrowLeft => i.saturating_sub(1),
                Key::ArrowRight => (i + 1).min(last),
                _ => i,
            });
            if key != Key::Tab {
                return;
            }
        }
        if matches!(key, Key::Enter | Key::Space) {
            self.pending = self.focus;
            return;
        }
        if !matches!(key, Key::Tab | Key::ArrowLeft | Key::ArrowRight) {
            return;
        }
        let i = self.controls.iter().position(|v| Some(v.1) == self.focus);
        let next = if shift || key == Key::ArrowLeft {
            (i.unwrap_or(0) + n - 1) % n
        } else {
            i.map_or(0, |i| (i + 1) % n)
        };
        self.focus = Some(self.controls[next].1);
        self.sample = (self.focus == Some(Hit::Plot)).then(|| self.points.len().saturating_sub(1));
    }
    /// Consume input once, even if the rendering backend fails halfway through.
    pub fn update(&mut self, board: Option<&Board>) -> Action {
        if let Some(hit) = self.pending.take() {
            let keyboard = self.focus.is_some();
            self.sample = None;
            match hit {
                Hit::Action(action) => return action,
                Hit::Timeline => self.page = if self.page.is_some() { None } else { Some(0) },
                Hit::Page { target, .. } => self.page = Some(target),
                Hit::Previous(id) | Hit::Next(id) | Hit::Tab(id) => {
                    if self.account != Some(id) {
                        self.select(id, 0);
                    }
                    self.focus = keyboard.then_some(hit);
                }
                Hit::Reading(id, i) | Hit::Cycle(id, i) | Hit::Reset(id, i, _) => {
                    self.select(id, i);
                    self.focus = keyboard.then_some(match hit {
                        Hit::Reset(..) => Hit::Reading(id, i),
                        _ => hit,
                    });
                }
                Hit::Plot => self.focus = Some(Hit::Plot),
            }
        }
        let Some(board) = board else {
            return Action::None;
        };
        if !board.has_metrics() {
            self.page = None;
        }
        let Some(e) = board
            .entries
            .iter()
            .find(|e| Some(e.id) == self.account)
            .or_else(|| board.entries.first())
        else {
            self.account = None;
            self.metric_key = None;
            self.sample = None;
            return Action::None;
        };
        if self.account != Some(e.id) {
            self.select(e.id, 0)
        }
        // Local refreshes can insert, drop or reorder metrics. Stay on the same
        // unit/window, including a balance account changing its currency.
        if let Some(key) = &self.metric_key {
            self.metric = e.series.iter().position(|s| &s.key == key).unwrap_or(0);
        }
        self.metric = self.metric.min(e.series.len().saturating_sub(1));
        let key = e
            .series
            .get(self.metric)
            .map(|s| s.key.as_str())
            .filter(|s| !s.is_empty());
        if self.metric_key.as_deref() != key {
            self.metric_key = key.map(String::from);
            self.sample = None;
        }
        Action::None
    }
    fn select(&mut self, id: u64, index: usize) {
        self.account = Some(id);
        self.metric = index;
        self.metric_key = None;
        self.page = None;
        self.sample = None;
    }
    fn control(&mut self, b: Bounds, hit: Hit) -> bool {
        // A stepper stays put while its destination changes. Keep keyboard
        // focus on the button so Enter can advance again. Mouse presses still
        // require the exact same destination on release.
        if let Some(current) = self.focus {
            let stays = match (current, hit) {
                (Hit::Previous(_), Hit::Previous(_)) | (Hit::Next(_), Hit::Next(_)) => true,
                (Hit::Cycle(a, _), Hit::Cycle(b, _)) => a == b,
                (Hit::Page { forward: a, .. }, Hit::Page { forward: b, .. }) => a == b,
                _ => false,
            };
            if stays {
                self.focus = Some(hit);
            }
        }
        self.controls.push((b, hit));
        self.pointer.is_some_and(|p| inside(b, p))
    }
    /// A visible countdown or rate can expire before the next local snapshot.
    pub fn next_reading_change(&self) -> Option<i64> {
        self.reading_change
    }

    pub fn draw(&mut self, c: &mut dyn Paint, board: Option<&Board>, at: i64, glass: bool) {
        self.reading_change = None;
        self.controls.clear();
        self.points.clear();
        self.header(c, board, glass);
        match board {
            None => c.text(
                [20., 74., 400., 70.],
                tr(self.en)("正在读取本机记录…", "Reading local data…"),
                15.,
                INK,
                CENTER,
                false,
            ),
            Some(b) if self.page.is_some() => self.timeline(c, b, at),
            Some(b) if b.entries.is_empty() => self.prompt(c, None, false),
            Some(b) => {
                let index = b
                    .entries
                    .iter()
                    .position(|e| Some(e.id) == self.account)
                    .unwrap_or(0);
                let e = &b.entries[index];
                let mixed = e.series.is_empty() && b.has_metrics();
                c.card(
                    52.,
                    b.height() - if b.has_metrics() && !mixed { 66. } else { 14. },
                );
                self.identity(c, b, index);
                if e.series.is_empty() {
                    self.prompt(c, Some(e), mixed)
                } else {
                    self.readings(c, e, at)
                }
            }
        }
        if let Some(focus) = self.focus {
            if let Some(&(bounds, _)) = self.controls.iter().find(|v| v.1 == focus) {
                chrome::focus(c, bounds, focus);
            } else {
                self.focus = None;
                self.sample = None;
            }
        }
    }
}
