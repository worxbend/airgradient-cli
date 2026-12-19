//! Click targets recorded while drawing a frame.
//!
//! Mouse events arrive as bare terminal cell coordinates, so something has to
//! map a cell back to the thing drawn there. Recording the rectangles during
//! the draw — rather than recomputing the layout when a click arrives — means
//! the hit regions cannot disagree with what is actually on screen, even as
//! the layout reflows with the terminal size.

use ratatui::layout::Rect;

/// Something clickable the renderer drew.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitTarget {
    /// A row in the theme picker, indexed into `theme::ALL`.
    ThemeRow(usize),
    /// A row in the config editor, indexed into `ConfigField::ALL`.
    ConfigRow(usize),
    /// A metric in the history chart's list, indexed into the metric order.
    HistoryRow(usize),
}

/// Geometry of a vertical scrolled list with fixed-height rows (1 or 2
/// cells tall), shared between row rendering and click hit-registration.
///
/// Keeping window clamping and row-rect calculation in one type guarantees
/// that `ThemeSettings`, `ConfigEditor`, and `History` translate visible rows
/// back to absolute model indices with identical math.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ScrollWindow {
    area: Rect,
    start: usize,
    visible: usize,
    row_height: u16,
}

impl ScrollWindow {
    /// Computes the visible slice of `item_count` items inside `area`, keeping
    /// `selected` in view even after the viewport shrinks.
    pub(super) fn new(area: Rect, item_count: usize, selected: usize, row_height: u16) -> Self {
        let row_height = row_height.max(1);
        let capacity = usize::from(area.height / row_height);
        let visible = capacity.min(item_count);
        let start = if visible == 0 {
            0
        } else {
            selected
                .min(item_count.saturating_sub(1))
                .saturating_add(1)
                .saturating_sub(visible)
                .min(item_count.saturating_sub(visible))
        };

        Self {
            area,
            start,
            visible,
            row_height,
        }
    }

    /// Yields `(absolute_index, row_rect)` for every visible row, top to bottom.
    pub(super) fn rows(self) -> impl Iterator<Item = (usize, Rect)> {
        (0..self.visible).map(move |offset| {
            let index = self.start + offset;
            let rect = Rect::new(
                self.area.x,
                self.area
                    .y
                    .saturating_add((offset as u16).saturating_mul(self.row_height)),
                self.area.width,
                self.row_height,
            );
            (index, rect)
        })
    }
}

/// The click targets from the most recent frame.
#[derive(Debug, Default, Clone)]
pub struct HitMap {
    zones: Vec<(Rect, Option<HitTarget>)>,
}

impl HitMap {
    pub fn clear(&mut self) {
        self.zones.clear();
    }

    pub fn push(&mut self, area: Rect, target: HitTarget) {
        self.zones.push((area, Some(target)));
    }

    /// Records an opaque surface (such as an alert popup) that blocks clicks
    /// from reaching targets drawn beneath it.
    pub fn block(&mut self, area: Rect) {
        self.zones.push((area, None));
    }

    /// Registers one click zone per visible row in `window`, clipping each
    /// row's clickable height to `painted_height` (at most the row's stride).
    ///
    /// Every scrolled vertical list registers its rows through here so hit
    /// targets never drift from rendered row geometry or extend off-screen.
    pub(super) fn push_window(
        &mut self,
        window: ScrollWindow,
        painted_height: u16,
        target: impl Fn(usize) -> HitTarget,
    ) {
        for (index, rect) in window.rows() {
            let clickable = Rect {
                height: painted_height.min(rect.height),
                ..rect
            };
            self.push(clickable, target(index));
        }
    }

    /// The target drawn at this cell, if any.
    ///
    /// Later zones win: the renderer draws overlays after the content beneath
    /// them, so the last match is the one actually visible at that cell. A
    /// [`HitMap::block`] zone returns `None`, occluding anything beneath it.
    pub fn hit(&self, column: u16, row: u16) -> Option<HitTarget> {
        self.zones
            .iter()
            .rev()
            .find(|(area, _)| {
                column >= area.x
                    && column < area.x.saturating_add(area.width)
                    && row >= area.y
                    && row < area.y.saturating_add(area.height)
            })
            .and_then(|(_, target)| *target)
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.zones.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn hit_matches_only_inside_the_recorded_rect() {
        let mut hits = HitMap::default();
        hits.push(rect(2, 3, 10, 1), HitTarget::ThemeRow(4));

        assert_eq!(hits.hit(2, 3), Some(HitTarget::ThemeRow(4)));
        assert_eq!(hits.hit(11, 3), Some(HitTarget::ThemeRow(4)));

        // One cell past each edge is a miss.
        assert_eq!(hits.hit(12, 3), None);
        assert_eq!(hits.hit(1, 3), None);
        assert_eq!(hits.hit(2, 4), None);
        assert_eq!(hits.hit(2, 2), None);
    }

    #[test]
    fn later_zones_win_so_overlays_beat_the_content_beneath_them() {
        let mut hits = HitMap::default();
        hits.push(rect(0, 0, 10, 10), HitTarget::ConfigRow(0));
        hits.push(rect(2, 2, 2, 2), HitTarget::ThemeRow(7));

        assert_eq!(hits.hit(2, 2), Some(HitTarget::ThemeRow(7)));
        assert_eq!(hits.hit(9, 9), Some(HitTarget::ConfigRow(0)));
    }

    #[test]
    fn clear_drops_the_previous_frames_zones() {
        let mut hits = HitMap::default();
        hits.push(rect(0, 0, 4, 4), HitTarget::ThemeRow(1));
        hits.clear();

        assert!(hits.is_empty());
        assert_eq!(hits.hit(1, 1), None);
    }

    #[test]
    fn zero_sized_rects_never_match() {
        let mut hits = HitMap::default();
        hits.push(rect(5, 5, 0, 1), HitTarget::ThemeRow(0));
        hits.push(rect(5, 6, 3, 0), HitTarget::ThemeRow(1));

        assert_eq!(hits.hit(5, 5), None);
        assert_eq!(hits.hit(5, 6), None);
    }

    #[test]
    fn block_occludes_underlying_targets_without_affecting_neighbours() {
        let mut hits = HitMap::default();
        hits.push(rect(0, 0, 10, 10), HitTarget::ThemeRow(2));
        hits.block(rect(3, 3, 4, 4));

        assert_eq!(hits.hit(3, 3), None);
        assert_eq!(hits.hit(6, 6), None);
        assert_eq!(hits.hit(2, 3), Some(HitTarget::ThemeRow(2)));
        assert_eq!(hits.hit(7, 6), Some(HitTarget::ThemeRow(2)));

        // A target painted above the blocker wins again.
        hits.push(rect(4, 4, 2, 1), HitTarget::ConfigRow(1));
        assert_eq!(hits.hit(4, 4), Some(HitTarget::ConfigRow(1)));
        assert_eq!(hits.hit(4, 5), None);
    }

    #[test]
    fn scroll_window_clamps_one_and_two_row_lists_and_maps_hits() {
        let one_row = ScrollWindow::new(rect(2, 5, 20, 3), 8, 6, 1);
        let rows: Vec<_> = one_row.rows().collect();
        assert_eq!(
            rows,
            vec![
                (4, rect(2, 5, 20, 1)),
                (5, rect(2, 6, 20, 1)),
                (6, rect(2, 7, 20, 1)),
            ]
        );

        let two_row = ScrollWindow::new(rect(1, 2, 18, 5), 6, 5, 2);
        let mut hits = HitMap::default();
        hits.push_window(two_row, 1, HitTarget::ConfigRow);
        assert_eq!(hits.hit(1, 2), Some(HitTarget::ConfigRow(4)));
        assert_eq!(hits.hit(1, 3), None);
        assert_eq!(hits.hit(1, 4), Some(HitTarget::ConfigRow(5)));
        assert_eq!(hits.hit(1, 5), None);

        // Tiny or empty viewports produce zero rows rather than panicking.
        assert_eq!(
            ScrollWindow::new(rect(0, 0, 10, 1), 6, 2, 2).rows().count(),
            0
        );
        assert_eq!(
            ScrollWindow::new(rect(0, 0, 10, 5), 0, 0, 1).rows().count(),
            0
        );
    }
}
