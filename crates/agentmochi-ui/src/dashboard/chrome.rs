use super::*;

pub(super) fn focus(c: &mut dyn Paint, [x, y, w, h]: Bounds, hit: Hit) {
    let primary = matches!(
        hit,
        Hit::Action(Action::Details(_) | Action::AddAccount | Action::Relay(_))
    );
    let ink = if primary { CARD } else { BLUE };
    for [a, b, dx, dy] in [
        [x + 3., y + 3., w - 6., 1.5],
        [x + 3., y + h - 4.5, w - 6., 1.5],
        [x + 3., y + 3., 1.5, h - 6.],
        [x + w - 4.5, y + 3., 1.5, h - 6.],
    ] {
        c.fill([a, b, dx, dy], 0., ink)
    }
}

pub(super) fn chevron(c: &mut dyn Paint, x: f32, y: f32, right: bool, ink: u32) {
    let d = if right { 2. } else { -2. };
    for dy in [-4., 4.] {
        c.line([x - d, y + dy], [x + d, y], 1.6, ink)
    }
    c.fill([x + d - 0.8, y - 0.8, 1.6, 1.6], 0.8, ink);
}

fn clock(c: &mut dyn Paint, x: f32, y: f32, bg: u32) {
    c.fill([x - 7., y - 7., 14., 14.], 7., INK);
    c.fill([x - 5.6, y - 5.6, 11.2, 11.2], 5.6, bg);
    c.line([x, y - 3.8], [x, y + 0.4], 1.4, INK);
    c.line([x - 0.4, y - 0.35], [x + 3., y + 1.8], 1.4, INK);
}

fn settings(c: &mut dyn Paint, x: f32, y: f32, bg: u32) {
    // Eight paired teeth with an open centre, on the same 16 DIP grid as the clock.
    let pt = |i: f32, r: f32| {
        let (sin, cos) = (i * std::f32::consts::FRAC_PI_4).sin_cos();
        [x + cos * r, y + sin * r]
    };
    for i in 0..8 {
        let i = i as f32;
        let outline = [
            pt(i - 0.32, 5.9),
            pt(i - 0.2, 7.8),
            pt(i + 0.2, 7.8),
            pt(i + 0.32, 5.9),
            pt(i + 0.68, 5.9),
        ];
        for pair in outline.windows(2) {
            c.line(pair[0], pair[1], 1.35, INK);
            c.fill(
                [pair[0][0] - 0.68, pair[0][1] - 0.68, 1.36, 1.36],
                0.68,
                INK,
            );
        }
    }
    c.fill([x - 3.2, y - 3.2, 6.4, 6.4], 3.2, INK);
    c.fill([x - 1.85, y - 1.85, 3.7, 3.7], 1.85, bg);
}

impl View {
    pub(super) fn header(&mut self, c: &mut dyn Paint, board: Option<&Board>, glass: bool) {
        let height = board.map_or(crate::EMPTY_HEIGHT, Board::height);
        let tr = tr(self.en);
        if glass {
            c.tint([0., 0., 442., 528.], 0., BASE, 0.76);
            c.tint([0., 0., 440., 52.], 0., CARD, 0.24);
            c.tint([0., 0., 440., 1.], 0., CARD, 0.95);
            c.tint([0., 1., 1., height - 2.], 0., CARD, 0.64);
            c.tint([439., 1., 1., height - 2.], 0., CARD, 0.52);
            c.tint([0., height - 1., 440., 1.], 0., SUB, 0.26);
        } else {
            c.fill([0., 0., 442., 528.], 0., BASE);
        }
        for (b, r, ink) in brand_parts(17., 15., 22.) {
            c.fill(b, r, ink)
        }
        c.text([47., 7., 102., 38.], "AgentMochi", 16., INK, LEFT, true);
        let urgent = board.map_or(0, |b| b.entries.iter().filter(|e| e.urgent).count());
        if urgent > 0 {
            let label = if self.en {
                format!("{urgent} urgent")
            } else {
                format!("{urgent} 告急")
            };
            c.text([149., 8., 65., 36.], &label, 12., INK, CENTER, true);
        }
        if board.is_some_and(Board::has_metrics) {
            let b = [215., 9., if self.en { 89. } else { 111. }, 34.];
            let hover = self.control(b, Hit::Timeline);
            if hover {
                c.fill(b, 6., CARD)
            }
            if self.page.is_some() {
                chevron(c, 230., 26., false, INK);
            } else {
                clock(c, 230., 26., if hover { CARD } else { BASE })
            }
            c.text(
                [243., 9., if self.en { 61. } else { 80. }, 34.],
                if self.page.is_some() {
                    tr("返回用量", "Overview")
                } else {
                    tr("重置时间线", "24h resets")
                },
                13.,
                INK,
                LEFT,
                false,
            );
        }
        let b = if self.en {
            [308., 9., 81., 34.]
        } else {
            [328., 9., 61., 34.]
        };
        let hover = self.control(b, Hit::Action(Action::Settings));
        if hover {
            c.fill(b, 6., CARD)
        }
        let background = if hover { CARD } else { BASE };
        settings(c, b[0] + 15., 26., background);
        if board.is_some_and(|data| data.update_ready) {
            c.fill([b[0] + 18., 14., 9., 9.], 4.5, background);
            c.fill([b[0] + 19., 15., 7., 7.], 3.5, DANGER);
        }
        c.text(
            [b[0] + 28., 9., b[2] - 30., 34.],
            tr("设置", "Settings"),
            13.,
            INK,
            LEFT,
            false,
        );
        let b = [392., 9., 34., 34.];
        if self.control(b, Hit::Action(Action::Close)) {
            c.fill(b, 6., CARD)
        }
        for d in [-5., 5.] {
            c.line([404., 26. - d], [414., 26. + d], 1.4, INK)
        }
    }

    pub(super) fn arrow(&mut self, c: &mut dyn Paint, b: Bounds, right: bool, hit: Hit) {
        if self.control(b, hit) {
            c.fill(b, 6., BASE)
        }
        chevron(c, b[0] + b[2] / 2., b[1] + b[3] / 2., right, INK)
    }

    fn tabs(&mut self, c: &mut dyn Paint, entries: &[Entry], index: usize) {
        let n = entries.len();
        self.arrow(
            c,
            [20., 57., 28., 36.],
            false,
            Hit::Previous(entries[(index + n - 1) % n].id),
        );
        self.arrow(
            c,
            [392., 57., 28., 36.],
            true,
            Hit::Next(entries[(index + 1) % n].id),
        );
        // Keep the selected account in a full, stable strip. Clicking another
        // visible tab never moves the targets under the pointer.
        let count = n.min(3);
        let start = self
            .first_tab
            .min(n - count)
            .clamp((index + 1).saturating_sub(count), index);
        self.first_tab = start;
        let width = 344. / count as f32;
        for (i, e) in entries.iter().enumerate().skip(start).take(3) {
            let x = 48. + (i - start) as f32 * width;
            let selected = i == index;
            let b = [x + 1., 57., width - 2., 36.];
            if self.control(b, Hit::Tab(e.id)) {
                c.fill(b, 6., BASE)
            }
            let duplicate = entries
                .iter()
                .any(|a| e.provider == a.provider && a.id != e.id);
            let mut name = match (e.provider, duplicate) {
                ("GitHub Copilot", _) => "Copilot",
                ("Claude Code", true) => "Claude",
                _ => e.provider,
            }
            .to_owned();
            if duplicate {
                name.push_str(&format!(" #{}", display_id(e)))
            }
            let offset = if e.mark.is_empty() { 0. } else { 23. };
            let max = width - offset - 8.;
            if duplicate && c.width(&name, 13., selected) > max {
                name = format!("#{}", display_id(e));
            }
            let w = c.width(&name, 13., selected).min(max);
            let left = x + (width - w - offset) * 0.5;
            if !e.mark.is_empty() {
                c.mark([left, 66., 18., 18.], e.mark)
            }
            c.text(
                [left + offset, 57., w + 2., 36.],
                &name,
                13.,
                if selected { INK } else { SUB },
                LEFT,
                selected,
            );
            if selected {
                c.fill([x + 10., 96., width - 20., 2.], 1., BLUE)
            }
            if e.urgent {
                c.fill([left - 3., 61., 6., 6.], 3., DANGER)
            }
        }
    }
    pub(super) fn identity(&mut self, c: &mut dyn Paint, board: &Board, index: usize) {
        let tr = tr(self.en);
        let e = &board.entries[index];
        c.rule(97.);
        if board.entries.len() > 1 {
            self.tabs(c, &board.entries, index);
        } else {
            let x = if e.mark.is_empty() {
                32.
            } else {
                c.mark([32., 64., 22., 22.], e.mark);
                63.
            };
            c.text([x, 55., 355., 40.], e.provider, 17., INK, LEFT, true)
        }
        let id = format!("#{}", display_id(e));
        let width = c.width(&id, 13., false).ceil();
        let available = if e.updated.is_none() && e.series.is_empty() {
            376.
        } else {
            206.
        };
        let name = &e.alias;
        let w = c
            .width(name, 16., true)
            .ceil()
            .min(available - width - 9.)
            .max(0.);
        if w > 0. {
            c.text([32., 102., w + 1., 36.], name, 16., INK, LEFT, true)
        }
        c.text(
            [
                32. + if w > 0. { w + 8. } else { 0. },
                102.,
                width + 1.,
                36.,
            ],
            &id,
            13.,
            SUB,
            LEFT,
            false,
        );
        if let Some(at) = e.updated {
            let tag = if e.stale {
                tr("待更新", "Stale")
            } else {
                tr("更新于", "Updated")
            };
            c.text(
                [240., 102., 168., 36.],
                &format!("{tag}  {}", time(at)),
                13.,
                if e.stale { INK } else { SUB },
                RIGHT,
                e.stale,
            )
        } else if !e.series.is_empty() {
            c.text(
                [240., 102., 168., 36.],
                tr("更新时间未知", "Update time unknown"),
                13.,
                SUB,
                RIGHT,
                false,
            )
        }
    }

    pub(super) fn primary(&mut self, c: &mut dyn Paint, b: Bounds, action: Action, label: &str) {
        let hit = Hit::Action(action);
        let hover = self.control(b, hit);
        c.fill(b, 6., BLUE);
        if hover {
            c.tint(
                b,
                6.,
                INK,
                if self.pressed == Some(hit) {
                    0.12
                } else {
                    0.06
                },
            )
        }
        let [x, y, w, h] = b;
        if action == Action::AddAccount {
            c.line([x + 16., y + h / 2.], [x + 28., y + h / 2.], 1.6, CARD);
            c.line(
                [x + 22., y + h / 2. - 6.],
                [x + 22., y + h / 2. + 6.],
                1.6,
                CARD,
            );
            c.text([x + 32., y, w - 43., h], label, 14., CARD, CENTER, true);
        } else {
            c.text([x + 6., y, w - 27., h], label, 14., CARD, CENTER, true);
            chevron(c, x + w - 17., y + h / 2., true, CARD);
        }
    }
    pub(super) fn prompt(&mut self, c: &mut dyn Paint, entry: Option<&Entry>, mixed: bool) {
        let prompt = prompt(entry, self.en);
        let offset = if mixed { 64. } else { 0. };
        let y = prompt.top + offset;
        if entry.is_none() {
            c.card(52., 204.)
        } else {
            c.rule(140.)
        }
        c.text(
            [32., y + 14., 376., 32.],
            prompt.title,
            18.,
            INK,
            LEFT,
            true,
        );
        c.text(
            [32., y + 49., 376., 26.],
            prompt.hint,
            13.,
            SUB,
            LEFT,
            false,
        );
        let mut b = prompt.button_rect;
        b[1] += offset;
        if self.en {
            b[2] += 22.
        }
        self.primary(c, b, prompt.action, prompt.button);
    }
}
