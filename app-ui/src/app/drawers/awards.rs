//! Awards Detail drawer. Pick an award (DXCC / WAS / WPX / IOTA /
//! Marathon), see the per-unit worked/confirmed/credited grid, optionally filter
//! DXCC by band, and target an unworked unit so the live Spots pane
//! highlights matching spots.

use iced::widget::{button, column, pick_list, row, rule, scrollable, text};
use iced::{Element, Length};
use logbook_domain::AwardUnit;

use crate::app::columns::Col;
use crate::app::constants::BANDS;
use crate::app::drawers::logbook::BandFilter;
use crate::app::message::Message;
use crate::app::state::App;
use crate::app::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AwardKind {
    Dxcc,
    Was,
    Wpx,
    Iota,
    Marathon,
}

impl std::fmt::Display for AwardKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            AwardKind::Dxcc => "DXCC",
            AwardKind::Was => "WAS",
            AwardKind::Wpx => "WPX",
            AwardKind::Iota => "IOTA",
            AwardKind::Marathon => "Marathon",
        })
    }
}

pub(crate) const AWARD_KINDS: &[AwardKind] = &[
    AwardKind::Dxcc,
    AwardKind::Was,
    AwardKind::Wpx,
    AwardKind::Iota,
    AwardKind::Marathon,
];

/// Per-drawer state. Lives on App as `awards_drawer`.
#[derive(Debug, Default)]
pub(crate) struct AwardsDrawerState {
    pub selected_kind: AwardKindOpt,
    /// Optional per-band filter; only meaningful for DXCC today (the
    /// other awards expose only totals). Defaults to "Any band".
    pub band_filter: BandFilter,
    /// If set, the live Spots pane border-highlights spots whose
    /// resolved DXCC entity matches this key. Cross-reference is only
    /// implemented for DXCC for now — other awards would need extra
    /// resolver data.
    pub target_unit: Option<TargetUnit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AwardKindOpt(pub AwardKind);

impl Default for AwardKindOpt {
    fn default() -> Self {
        Self(AwardKind::Dxcc)
    }
}

impl std::fmt::Display for AwardKindOpt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

/// A "watch this unit" pointer. The spots panel reads this and adds a
/// highlight border to any spot whose resolved entity matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetUnit {
    pub kind: AwardKind,
    pub key: String,
}

impl App {
    pub(in crate::app) fn view_awards_drawer(&self) -> Element<'_, Message> {
        let state = &self.awards_drawer;
        let snap = &self.awards;

        // Worked / confirmed / credited totals for the selected award.
        // Read from the pre-computed snapshot so this drawer doesn't
        // re-run any backend queries.
        let (progress, by_band_supported) = match state.selected_kind.0 {
            AwardKind::Dxcc => (&snap.dxcc, true),
            AwardKind::Was => (&snap.was, false),
            AwardKind::Wpx => (&snap.wpx, false),
            AwardKind::Iota => (&snap.iota, false),
            AwardKind::Marathon => (&snap.marathon.entities, false),
        };
        let (worked_total, confirmed_total, credited_total, units) = (
            progress.worked,
            progress.confirmed,
            progress.credited,
            progress.units.clone(),
        );

        // For DXCC, optionally narrow units to a specific band by
        // pulling that band's AwardProgress out of `dxcc_by_band`.
        let (units, scope_label): (Vec<AwardUnit>, String) = match (
            state.selected_kind.0,
            state.band_filter.0,
        ) {
            (AwardKind::Dxcc, Some(b)) => match snap.dxcc_by_band.get(&b) {
                Some(prog) => (
                    prog.units.clone(),
                    format!(
                        " · {} band: {}/{}/{}",
                        b.as_adif(),
                        prog.worked,
                        prog.confirmed,
                        prog.credited
                    ),
                ),
                None => (Vec::new(), format!(" · {} band: 0/0/0", b.as_adif())),
            },
            _ => (units, String::new()),
        };

        let header = row![
            text("Award:").width(Length::Fixed(70.0)),
            pick_list(
                AWARD_KINDS,
                Some(state.selected_kind.0),
                Message::AwardsKindChanged,
            )
            .width(Length::Fixed(140.0)),
        ]
        .spacing(8)
        .align_y(iced::Alignment::Center);

        let band_filter_row: Element<'_, Message> = if by_band_supported {
            let mut opts = Vec::with_capacity(BANDS.len() + 1);
            opts.push(BandFilter(None));
            opts.extend(BANDS.iter().map(|b| BandFilter(Some(*b))));
            row![
                text("Band:").width(Length::Fixed(70.0)),
                pick_list(opts, Some(state.band_filter), Message::AwardsBandFilterChanged)
                    .width(Length::Fixed(120.0)),
            ]
            .spacing(8)
            .into()
        } else {
            text("(per-band drill-down for non-DXCC awards lands in Phase 3.5)")
                .size(11)
                .into()
        };

        let totals_line = text(format!(
            "{}: {} worked, {} confirmed, {} credited{}",
            state.selected_kind.0, worked_total, confirmed_total, credited_total, scope_label
        ))
        .size(13);

        // Cross-reference status. Hint about which entity is currently
        // being watched in the spots pane.
        let target_line: Element<'_, Message> = match &state.target_unit {
            Some(t) if t.kind == AwardKind::Dxcc => row![
                text(format!("Watching DXCC {} in Spots", t.key)).size(12),
                button(text("Clear").size(12))
                    .on_press(Message::AwardsClearTarget)
                    .style(button::text),
            ]
            .spacing(8)
            .into(),
            Some(_) => text("(spot cross-reference is DXCC-only for now)")
                .size(11)
                .into(),
            None => text("Click a unit below to highlight matching spots.")
                .size(11)
                .into(),
        };

        let w = |col: Col| self.columns.get(col);
        let head = |name: &'static str, col: Col| (theme::cell(name, w(col)).into(), Some(col));
        let columns = theme::table_header_resizable(vec![
            head("KEY", Col::AwardKey),
            head("WORKED", Col::AwardWorked),
            head("CONFIRMED", Col::AwardConfirmed),
            (theme::cell_fill("CREDITED"), None),
        ]);
        let yes_no = |yes: bool| if yes { "yes" } else { "no" };
        let mut rows = column![].spacing(0);
        let kind = state.selected_kind.0;
        for (index, unit) in units.iter().enumerate() {
            let key = unit.key.clone();
            let is_target = matches!(
                &state.target_unit,
                Some(t) if t.kind == kind && t.key == key
            );
            let cells = theme::cells![
                theme::cell(unit.key.clone(), w(Col::AwardKey)).font(theme::MONO_BOLD),
                theme::cell(unit.worked_count.to_string(), w(Col::AwardWorked)),
                theme::cell(yes_no(unit.confirmed), w(Col::AwardConfirmed)),
                theme::cell_fill(yes_no(unit.credited)),
            ];
            // Clicking the watched unit again stops watching it.
            let on_press = if is_target {
                Message::AwardsClearTarget
            } else {
                Message::AwardsSetTarget(TargetUnit { kind, key })
            };
            rows = rows.push(theme::table_row_at(
                &self.theme,
                cells,
                on_press,
                is_target,
                index,
                None,
            ));
        }
        if units.is_empty() {
            rows = rows.push(text("(no entries)").size(12));
        }
        let list = column![columns, rule::horizontal(1), scrollable(rows).height(Length::Fill)]
            .spacing(4);

        column![
            header,
            band_filter_row,
            totals_line,
            target_line,
            theme::grid(list),
        ]
        .spacing(8)
        .into()
    }
}
