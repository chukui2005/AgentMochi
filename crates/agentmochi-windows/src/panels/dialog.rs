//! Confirmation stays inside the invoking panel. Information windows share its
//! layout and keyboard handling without starting a nested tray message loop.
use super::*;
use agentmochi_core::settings::Language;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Choice {
    Accept,
    Cancel,
}

pub(crate) fn confirm(
    ui: &mut Ui,
    en: bool,
    title: &str,
    message: &str,
    action: &str,
) -> Option<Choice> {
    let bounds = Rect::from_center_size(ui.max_rect().center(), vec2(468., 242.));
    ui.painter()
        .rect(bounds, CARD_RADIUS, PAPER, (1., LINE), StrokeKind::Inside);
    draw_message(ui, bounds, en, title, message, Some(action))
}

fn draw_message(
    ui: &mut Ui,
    bounds: Rect,
    en: bool,
    title: &str,
    message: &str,
    action: Option<&str>,
) -> Option<Choice> {
    let start = bounds.min;
    let end = bounds.max;
    let p = ui.painter();
    agentmochi_ui::brand(p, start + vec2(26., 29.), 20.);
    p.text(
        start + vec2(44., 29.),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(18.),
        INK,
    );
    let buttons = Rect::from_min_max(pos2(start.x + 16., end.y - 64.), end - vec2(16., 0.));
    let body = Rect::from_min_max(start + vec2(16., 56.), buttons.right_top() - vec2(0., 8.));
    p.hline(buttons.x_range(), buttons.top(), (1., LINE));
    let mut choice = None;
    ui.push_id(("prompt", title), |u| {
        area(u, "message", body, |u| {
            ScrollArea::vertical()
                .id_salt("prompt-text")
                .auto_shrink([false, false])
                .show(u, |u| {
                    u.set_width(body.width() - 10.);
                    u.add(Label::new(RichText::new(message).size(14.).color(INK)).wrap());
                });
        });
        area(u, "choices", buttons, |u| {
            choice = u
                .with_layout(Layout::right_to_left(Align::Center), |u| {
                    draw_choices(u, en, action)
                })
                .inner;
        });
    });
    choice
}

fn draw_choices(ui: &mut Ui, en: bool, action: Option<&str>) -> Option<Choice> {
    let Some(label) = action else {
        return primary(ui, if en { "Close" } else { "关闭" })
            .clicked()
            .then_some(Choice::Cancel);
    };
    let accept = primary(ui, label);
    let cancel = ui.add(Button::new(if en { "Cancel" } else { "取消" }).min_size(vec2(88., 32.)));
    if cancel.clicked() {
        return Some(Choice::Cancel);
    }
    if ui.memory(|m| m.focused().is_none()) {
        cancel.request_focus();
    }
    accept.clicked().then_some(Choice::Accept)
}

#[derive(Default)]
pub(crate) struct Information {
    pub language: Language,
    pub title: String,
    pub message: String,
}

impl Content for Information {
    type Action = ();
    const CLASS: &'static str = "AgentMochiInformation";
    const SIZE: [f32; 2] = [432., 232.];
    fn english(&self) -> bool {
        self.language.is_en()
    }
    fn title(&self) -> String {
        format!("AgentMochi · {}", self.title)
    }
    fn closing(&mut self) {
        self.title.clear();
        self.message.clear();
    }
    fn draw(&mut self, ui: &mut Ui) -> Option<()> {
        draw_message(
            ui,
            ui.max_rect(),
            self.english(),
            &self.title,
            &self.message,
            None,
        )
        .map(|_| ())
    }
    fn dispatch(window: &Window<Self>, (): ()) {
        unsafe {
            PostMessageW(window.hwnd, WM_CLOSE, 0, 0);
        }
    }
}

impl Information {
    /// Startup has no tray loop to host the information window.
    pub fn standalone(self) {
        let Some(window) = Window::build(null_mut(), Rc::default(), self) else {
            return;
        };
        window.open();
        let mut msg = MSG::default();
        unsafe {
            while window.visible() && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        window.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn information_uses_the_current_language_and_releases_text() {
        use crate::TrayError;
        for (lang, code) in [(Language::ZhCn, "zh"), (Language::EnUs, "en")] {
            let mut info = crate::tray::launch_error(&TrayError::Icon(42), lang);
            assert!(info.message.contains("42"));
            assert_eq!(info.english(), lang.is_en());
            let mut surface = Surface::default();
            for scale in [1., 1.25, 1.5, 2.] {
                let [w, h] = Information::SIZE.map(|x| (x * scale) as usize);
                surface.frame(w, h, scale, |ui| {
                    assert!(info.frame(ui).0.is_none());
                });
                crate::settings_window::save_settings_frame(
                    &surface,
                    &format!("startup-{code}-{w}"),
                    w,
                    h,
                );
                assert!(surface.pixels.contains(&[235, 99, 37, 255]));
                if scale == 1. {
                    glass::high_contrast(surface.pixels.as_flattened_mut());
                    let color = |id| {
                        let [r, g, b, _] = unsafe { GetSysColor(id) }.to_le_bytes();
                        [b, g, r, 255]
                    };
                    assert!(surface.pixels.contains(&color(COLOR_WINDOW)));
                    assert!(surface.pixels.contains(&color(COLOR_WINDOWTEXT)));
                }
            }
            info.closing();
            assert!(info.title.is_empty() && info.message.is_empty());
        }
    }

    #[test]
    #[ignore = "Opens a synthetic modeless information window on a separate Windows desktop"]
    fn desktop_information_window() {
        use crate::TrayError;
        let q = Rc::default();
        let info = || crate::tray::launch_error(&TrayError::ShellNotReady, Language::ZhCn);
        let w = Window::build(null_mut(), q, info()).unwrap();
        for key in [true, false] {
            w.state.replace(info());
            w.open();
            w.flush_redraw();
            assert!(w.visible() && w.surface.borrow().is_some());
            unsafe {
                assert_eq!(
                    GetWindowLongPtrW(w.hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST,
                    0
                );
                let mut rect = RECT::default();
                GetClientRect(w.hwnd, &mut rect);
                assert!((rect.right as f32 / w.scale.get() - Information::SIZE[0]).abs() < 1.1);
                if key {
                    SendMessageW(w.hwnd, WM_KEYDOWN, 27, 0);
                } else {
                    SendMessageW(w.hwnd, WM_CLOSE, 0, 0);
                }
            }
            assert!(!w.visible());
            assert!(w.surface.borrow().is_none());
            assert!(w.state.borrow().message.is_empty());
        }
        w.destroy();
    }
}
