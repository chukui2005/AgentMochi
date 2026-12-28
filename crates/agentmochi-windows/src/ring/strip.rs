//! Provider order and frame geometry stay independent of the sampling cadence.
use super::{Face, Readout};
use crate::{Panel, overlay::scale};
use agentmochi_core::summary::{DEFAULT_CAROUSEL_SECONDS, ProviderMode};
use std::time::{Duration, Instant};

const STEP: Duration = Duration::from_secs(DEFAULT_CAROUSEL_SECONDS as u64);
const SIDE: i32 = 24;
const GAP: i32 = 4;
/// Nine 88 DIP amounts plus their gutters at the maximum supported 500%.
pub(crate) const MAX_WIDTH: i32 = (9 * 88 + 8 * GAP) * 5;

#[derive(Default)]
pub(crate) struct Rotation {
    mode: ProviderMode,
    members: Vec<String>,
    index: usize,
    start: Option<Instant>,
}

impl Rotation {
    /// Called by the existing tray refresh, including the single-icon Shell route.
    pub fn page(&mut self, panel: &Panel, hovering: bool, now: Instant) -> usize {
        let mode = panel.preferences.provider_layout.mode;
        if mode == ProviderMode::Auto || panel.summary.cells.len() < 2 {
            *self = Self::default();
            return 0;
        }
        // A different representative of the same provider must not restart
        // the timer and starve providers further along in the rotation.
        let marks = panel.summary.cells.iter().map(|item| &item.mark);
        if self.mode != mode || self.members.iter().ne(marks.clone()) {
            self.mode = mode;
            self.members = marks.cloned().collect();
            self.index = 0;
            self.start = None;
        }
        if hovering {
            self.start = None;
        } else {
            let start = self.start.get_or_insert(now);
            let elapsed = now.saturating_duration_since(*start);
            let steps = elapsed.as_secs() / STEP.as_secs();
            if steps > 0 {
                self.index = (self.index + (steps % self.members.len() as u64) as usize)
                    % self.members.len();
                // Retain any fractional poll delay instead of accumulating drift.
                *start += Duration::from_secs(steps * STEP.as_secs());
            }
        }
        self.index
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Widths {
    pub preferred: i32,
    pub compact: i32,
}

impl Widths {
    pub fn fit(self, dpi: u32, available: i32) -> Option<i32> {
        [self.preferred, self.compact, SIDE]
            .into_iter()
            .map(|w| scale(w.max(SIDE), dpi))
            .find(|&w| w <= available && w <= MAX_WIDTH)
    }
}

pub(crate) struct Strip {
    pub widths: Widths,
    readouts: Vec<Option<Readout>>,
    parallel: bool,
    page: usize,
}

impl Strip {
    pub fn new(panel: &Panel, page: usize) -> Self {
        let count = panel.summary.cells.len().max(1);
        let parallel =
            count > 1 && panel.preferences.provider_layout.mode == ProviderMode::Parallel;
        let readouts: Vec<_> = (0..count).map(|i| Readout::at(panel, i)).collect();
        let sizes = readouts
            .iter()
            .map(|r| r.as_ref().map_or(SIDE, |r| r.width_dip));
        let widths = if parallel {
            let gutters = (count as i32 - 1) * GAP;
            Widths {
                preferred: sizes.sum::<i32>() + gutters,
                compact: count as i32 * SIDE + gutters,
            }
        } else {
            Widths {
                preferred: sizes.max().unwrap_or(SIDE),
                compact: SIDE,
            }
        };
        Self {
            widths,
            readouts,
            parallel,
            page: page.min(count - 1),
        }
    }

    /// Fit only complete indicators into the *actual* HWND, including when a
    /// previous safe slot is retained while a new scan is still in flight.
    pub fn frame(
        self,
        panel: &Panel,
        light: bool,
        dpi: u32,
        size: (i32, i32),
        pointer: Option<i32>,
    ) -> Frame {
        let (width, height) = size;
        let full = width >= scale(self.widths.preferred, dpi);
        let row = self.parallel && width >= scale(self.widths.compact, dpi);
        let mut items = Vec::new();
        let mut right = width;
        // Anchor on the right and distribute rounding error over gutters.
        let mut offset = 0;
        for (index, readout) in self.readouts.into_iter().enumerate().rev() {
            if !row && index != self.page {
                continue;
            }
            let readout = readout.filter(|_| full);
            let dip = if !full {
                SIDE
            } else if row {
                readout.as_ref().map_or(SIDE, |r| r.width_dip)
            } else {
                self.widths.preferred
            };
            let w = scale(dip, dpi).max(height);
            // At fractional scales the sum can be off by one pixel. Take
            // that pixel from a gutter, never clip a square into a rectangle.
            right = right.max(w);
            let left = right - w;
            let hit = Hit {
                left,
                right,
                index,
                account: panel.account_at(index),
            };
            items.push(Item {
                hit,
                face: Face::at(panel, index, light),
                readout,
                hovered: pointer.is_some_and(|x| hit.contains(x)),
            });
            offset += dip + GAP;
            right = width - scale(offset, dpi);
        }
        items.reverse();
        Frame { items, size }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Hit {
    pub left: i32,
    pub right: i32,
    pub index: usize,
    pub account: Option<u64>,
}

impl Hit {
    fn contains(self, x: i32) -> bool {
        (self.left..self.right).contains(&x)
    }
}

#[derive(PartialEq, Eq)]
struct Item {
    hit: Hit,
    face: Face,
    readout: Option<Readout>,
    hovered: bool,
}

#[derive(PartialEq, Eq)]
pub(crate) struct Frame {
    items: Vec<Item>,
    size: (i32, i32),
}

impl Frame {
    pub fn hit(&self, x: i32) -> Option<Hit> {
        self.items
            .iter()
            .map(|item| item.hit)
            .find(|hit| hit.contains(x))
    }

    pub fn pixels(&self) -> Vec<u8> {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let mut pixels = Vec::new();
        for item in &self.items {
            let left = item.hit.left as usize;
            let width = item.hit.right as usize - left;
            let mut tile =
                item.face
                    .indicator_pixels(item.readout.as_ref(), width, h, item.hovered);
            // Transparent parts of each tile receive input, gutters do not.
            for pixel in tile.as_chunks_mut::<4>().0 {
                pixel[3] = pixel[3].max(1);
            }
            if width == w {
                return tile;
            }
            pixels.resize(w * h * 4, 0);
            for (row, src) in pixels
                .chunks_exact_mut(w * 4)
                .zip(tile.chunks_exact(width * 4))
            {
                row[left * 4..(left + width) * 4].copy_from_slice(src);
            }
        }
        pixels
    }
}

#[cfg(test)]
mod tests;
