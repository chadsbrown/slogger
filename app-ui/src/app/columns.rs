//! Table column widths the operator can change.
//!
//! Every resizable column has a default width; dragging the divider at
//! its right edge in the table header overrides it, and a double-click
//! there puts the default back. Overrides are kept with the rest of the
//! UI layout.

use std::collections::{BTreeMap, HashMap};

/// The narrowest a column can be dragged: still wide enough to grab.
pub(super) const MIN_WIDTH: f32 = 16.0;
/// The widest: wider than any column is useful, narrow enough that a
/// slip of the hand can be undone without scrolling.
pub(super) const MAX_WIDTH: f32 = 800.0;

/// One resizable column. The last column of each table stretches to fill
/// what is left, so it has no width of its own and is not listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Col {
    SpotStatus,
    SpotPota,
    SpotAge,
    SpotCall,
    SpotFreq,
    SpotBand,
    SpotMode,
    SpotEntity,
    RecentDate,
    RecentTime,
    RecentCall,
    RecentFreq,
    RecentBand,
    RecentMode,
    RecentPrefix,
    RecentCont,
    ConfirmedOn,
    ConfirmedService,
    ConfirmedCall,
    ConfirmedQsoTime,
    ConfirmedBand,
    ConfirmedMode,
    LogTime,
    LogCall,
    LogBand,
    LogMode,
    PendingTime,
    PendingCall,
    PendingBand,
    PendingMode,
    AwardKey,
    AwardWorked,
    AwardConfirmed,
}

impl Col {
    pub(super) const ALL: [Col; 33] = [
        Col::SpotStatus,
        Col::SpotPota,
        Col::SpotAge,
        Col::SpotCall,
        Col::SpotFreq,
        Col::SpotBand,
        Col::SpotMode,
        Col::SpotEntity,
        Col::RecentDate,
        Col::RecentTime,
        Col::RecentCall,
        Col::RecentFreq,
        Col::RecentBand,
        Col::RecentMode,
        Col::RecentPrefix,
        Col::RecentCont,
        Col::ConfirmedOn,
        Col::ConfirmedService,
        Col::ConfirmedCall,
        Col::ConfirmedQsoTime,
        Col::ConfirmedBand,
        Col::ConfirmedMode,
        Col::LogTime,
        Col::LogCall,
        Col::LogBand,
        Col::LogMode,
        Col::PendingTime,
        Col::PendingCall,
        Col::PendingBand,
        Col::PendingMode,
        Col::AwardKey,
        Col::AwardWorked,
        Col::AwardConfirmed,
    ];

    /// The width the column has until the operator changes it.
    pub(super) fn default_width(self) -> f32 {
        match self {
            Col::SpotStatus => 30.0,
            Col::SpotPota => 40.0,
            Col::SpotAge => 34.0,
            Col::SpotCall | Col::RecentCall | Col::ConfirmedCall | Col::LogCall | Col::PendingCall => 96.0,
            Col::SpotFreq | Col::RecentFreq => 76.0,
            Col::SpotBand | Col::RecentBand | Col::ConfirmedBand | Col::LogBand | Col::PendingBand => 40.0,
            Col::SpotMode | Col::RecentMode | Col::ConfirmedMode | Col::LogMode | Col::PendingMode => 44.0,
            Col::SpotEntity => 150.0,
            Col::RecentDate | Col::ConfirmedOn => 84.0,
            Col::RecentTime => 44.0,
            Col::RecentPrefix => 50.0,
            Col::RecentCont => 36.0,
            Col::ConfirmedService => 70.0,
            Col::ConfirmedQsoTime => 128.0,
            Col::LogTime | Col::PendingTime => 156.0,
            Col::AwardKey => 70.0,
            Col::AwardWorked => 60.0,
            Col::AwardConfirmed => 84.0,
        }
    }

    /// The column's name in the layout file.
    fn key(self) -> &'static str {
        match self {
            Col::SpotStatus => "spots.status",
            Col::SpotPota => "spots.pota",
            Col::SpotAge => "spots.age",
            Col::SpotCall => "spots.call",
            Col::SpotFreq => "spots.freq",
            Col::SpotBand => "spots.band",
            Col::SpotMode => "spots.mode",
            Col::SpotEntity => "spots.entity",
            Col::RecentDate => "recent.date",
            Col::RecentTime => "recent.time",
            Col::RecentCall => "recent.call",
            Col::RecentFreq => "recent.freq",
            Col::RecentBand => "recent.band",
            Col::RecentMode => "recent.mode",
            Col::RecentPrefix => "recent.prefix",
            Col::RecentCont => "recent.cont",
            Col::ConfirmedOn => "confirmations.confirmed",
            Col::ConfirmedService => "confirmations.service",
            Col::ConfirmedCall => "confirmations.call",
            Col::ConfirmedQsoTime => "confirmations.qso_time",
            Col::ConfirmedBand => "confirmations.band",
            Col::ConfirmedMode => "confirmations.mode",
            Col::LogTime => "logbook.time",
            Col::LogCall => "logbook.call",
            Col::LogBand => "logbook.band",
            Col::LogMode => "logbook.mode",
            Col::PendingTime => "pending.time",
            Col::PendingCall => "pending.call",
            Col::PendingBand => "pending.band",
            Col::PendingMode => "pending.mode",
            Col::AwardKey => "awards.key",
            Col::AwardWorked => "awards.worked",
            Col::AwardConfirmed => "awards.confirmed",
        }
    }
}

/// The widths the operator has set. Columns not in here are at their
/// defaults.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ColumnWidths(HashMap<Col, f32>);

impl ColumnWidths {
    pub(super) fn get(&self, col: Col) -> f32 {
        self.0.get(&col).copied().unwrap_or_else(|| col.default_width())
    }

    pub(super) fn set(&mut self, col: Col, width: f32) {
        if width.is_finite() {
            self.0.insert(col, width.clamp(MIN_WIDTH, MAX_WIDTH).round());
        }
    }

    pub(super) fn reset(&mut self, col: Col) {
        self.0.remove(&col);
    }

    /// For the layout file: only the columns that differ from default.
    pub(super) fn to_saved(&self) -> BTreeMap<String, f32> {
        self.0
            .iter()
            .filter(|(col, width)| **width != col.default_width())
            .map(|(col, width)| (col.key().to_string(), *width))
            .collect()
    }

    /// From the layout file. Names this build does not know (a column
    /// since removed, a typo from hand-editing) are passed over.
    pub(super) fn from_saved(saved: &BTreeMap<String, f32>) -> Self {
        let mut widths = Self::default();
        for col in Col::ALL {
            if let Some(width) = saved.get(col.key()) {
                widths.set(col, *width);
            }
        }
        widths
    }
}

/// A column being dragged wider or narrower.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ColumnDrag {
    pub(super) col: Col,
    /// The column's width when the drag began.
    start_width: f32,
    /// Where the pointer was when it first moved. The press itself does
    /// not say where the pointer is.
    anchor_x: Option<f32>,
}

impl ColumnDrag {
    pub(super) fn new(col: Col, start_width: f32) -> Self {
        Self { col, start_width, anchor_x: None }
    }

    /// The width the column should have with the pointer at `x`.
    pub(super) fn width_at(&mut self, x: f32) -> f32 {
        let anchor = *self.anchor_x.get_or_insert(x);
        self.start_width + (x - anchor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_column_has_its_own_name() {
        let mut keys: Vec<_> = Col::ALL.iter().map(|c| c.key()).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), Col::ALL.len());
    }

    #[test]
    fn widths_are_default_until_set_and_stay_in_bounds() {
        let mut widths = ColumnWidths::default();
        assert_eq!(widths.get(Col::SpotCall), 96.0);
        widths.set(Col::SpotCall, 140.4);
        assert_eq!(widths.get(Col::SpotCall), 140.0);
        widths.set(Col::SpotCall, -50.0);
        assert_eq!(widths.get(Col::SpotCall), MIN_WIDTH);
        widths.set(Col::SpotCall, 1e9);
        assert_eq!(widths.get(Col::SpotCall), MAX_WIDTH);
        widths.set(Col::SpotCall, f32::NAN);
        assert_eq!(widths.get(Col::SpotCall), MAX_WIDTH);
        widths.reset(Col::SpotCall);
        assert_eq!(widths.get(Col::SpotCall), 96.0);
    }

    #[test]
    fn only_changed_widths_are_saved_and_they_come_back() {
        let mut widths = ColumnWidths::default();
        widths.set(Col::RecentCall, 120.0);
        widths.set(Col::SpotAge, Col::SpotAge.default_width());
        let saved = widths.to_saved();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved.get("recent.call"), Some(&120.0));
        let back = ColumnWidths::from_saved(&saved);
        assert_eq!(back.get(Col::RecentCall), 120.0);
        assert_eq!(back.get(Col::SpotCall), 96.0);
    }

    #[test]
    fn unknown_names_in_the_file_are_ignored() {
        let saved = BTreeMap::from([("spots.nonesuch".to_string(), 99.0)]);
        assert_eq!(ColumnWidths::from_saved(&saved), ColumnWidths::default());
    }

    #[test]
    fn a_drag_measures_from_where_the_pointer_first_moved() {
        let mut drag = ColumnDrag::new(Col::SpotCall, 96.0);
        assert_eq!(drag.width_at(500.0), 96.0);
        assert_eq!(drag.width_at(530.0), 126.0);
        assert_eq!(drag.width_at(480.0), 76.0);
    }
}
