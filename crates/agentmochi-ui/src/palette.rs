//! Shared UI colours as RGB24 for Direct2D and opaque egui colours.
use egui::Color32;

pub const BACKGROUND: u32 = 0xf7f7f8;
pub const CARD: u32 = 0xffffff;
pub const BORDER: u32 = 0xe5e7eb;
pub const TEXT: u32 = 0x111827;
pub const SECONDARY: u32 = 0x6b7280;
pub const MUTED: u32 = 0x9ca3af;
pub const BLUE: u32 = 0x2563eb;

pub const fn color(value: u32) -> Color32 {
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}
pub const BASE: Color32 = color(BACKGROUND);
pub const PAPER: Color32 = color(CARD);
pub const LINE: Color32 = color(BORDER);
pub const INK: Color32 = color(TEXT);
pub const SUB: Color32 = color(SECONDARY);
pub const FAINT: Color32 = color(MUTED);
pub const FOCUS: Color32 = color(BLUE);
pub const CONTROL_RADIUS: u8 = 6;
pub const CARD_RADIUS: u8 = 8;
