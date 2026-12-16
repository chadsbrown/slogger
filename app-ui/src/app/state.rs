use std::collections::VecDeque;
use std::sync::Arc;

use app_config::Config;
use condx_feed::CondXSnapshot;
use iced::Task;
use keyer_control::{KeyerHandle, KeyerSnapshot};
use logbook_domain::{AwardsSnapshot, LogbookService, QsoRepository, QsoSummary, StationRepository};
use radio_core::{Band, Mode, QsoId, StationLocation};
use so2r_control::{So2rHandle, So2rSnapshot};
use spot_feed::Spot;
use station_resolver::Resolver;

use super::boot::boot_app;
use super::constants::SPOT_HISTORY_LIMIT;
use super::drawers::awards::AwardsDrawerState;
use super::drawers::logbook::LogbookSearchState;
use super::message::{DupeMatch, Message, MultiUpdateSummary};
use super::panels::{PanelKind, Panels};
use super::types::RigEntry;
use super::views::ViewKind;
use super::views::qsl::QslViewState;

/// The entry form's fields, set aside while an existing QSO is edited.
#[derive(Debug, Clone)]
pub(super) struct EntryDraft {
    pub(super) call_input: String,
    pub(super) band: Option<Band>,
    pub(super) mode: Option<Mode>,
    pub(super) freq_input: String,
    pub(super) rst_sent: String,
    pub(super) rst_rcvd: String,
}

pub struct App {
    pub(super) service: Option<Arc<LogbookService>>,
    pub(super) repo: Option<Arc<dyn QsoRepository>>,
    pub(super) station_repo: Option<Arc<dyn StationRepository>>,
    pub(super) resolver: Option<Arc<dyn Resolver>>,
    pub(super) config: Option<Config>,
    pub(super) boot_error: Option<String>,

    pub(super) call_input: String,
    pub(super) band: Option<Band>,
    pub(super) mode: Option<Mode>,
    pub(super) freq_input: String,
    pub(super) rst_sent: String,
    pub(super) rst_rcvd: String,

    pub(super) adif_path: String,
    pub(super) importing: bool,
    /// Logbook backups; `None` until boot, or when switched off.
    pub(super) backups: Option<super::backup::Backups>,
    /// When the newest backup in the folder was made.
    pub(super) last_backup: Option<chrono::DateTime<chrono::Utc>>,
    pub(super) backing_up: bool,
    pub(super) syncing: bool,

    pub(super) station_locations: Vec<StationLocation>,
    pub(super) active_location: Option<StationLocation>,

    pub(super) recent: Vec<QsoSummary>,
    pub(super) pending_lotw: usize,
    pub(super) pending_eqsl: usize,
    pub(super) pending_clublog: usize,
    pub(super) pending_qrz: usize,
    pub(super) pending_hrdlog: usize,
    pub(super) awards: AwardsSnapshot,

    /// When set, the entry form is editing an existing QSO rather than
    /// creating a new one. Submit calls update_qso instead of create_qso.
    pub(super) editing_qso: Option<QsoId>,
    /// Everything stored about the QSO being edited — the Logbook detail
    /// pane shows the parts the entry form has no field for.
    pub(super) qso_detail: Option<logbook_domain::QsoDetail>,
    /// The active colour theme, chosen in the bottom bar.
    pub(super) theme: iced::Theme,
    /// Every theme the picker offers, re-read from the theme directories
    /// each time the picker opens.
    pub(super) themes: Vec<super::theme::ThemeEntry>,
    /// The theme editor, while it is open beside the UI.
    pub(super) theme_editor: Option<super::editor::ThemeEditor>,
    /// Set by a first press of the picker's Delete, so a second confirms.
    pub(super) theme_delete_armed: bool,
    /// Whole-UI scale factor (the A− / A+ buttons). 1.0 is normal size.
    pub(super) font_scale: f32,
    /// The installed font chosen for text and for data, by family name;
    /// `None` is the font slogger ships.
    pub(super) font_text: Option<String>,
    pub(super) font_data: Option<String>,
    /// Table column widths the operator has changed.
    pub(super) columns: super::columns::ColumnWidths,
    /// The column being dragged wider or narrower, if any.
    pub(super) column_drag: Option<super::columns::ColumnDrag>,
    /// What the Fonts dialog offers. Read when it opens.
    pub(super) font_families: theme_data::fonts::Families,
    /// The modal dialog currently open over the UI, if any.
    pub(super) modal: Option<super::modals::Modal>,
    /// What the entry form held before the current edit began. Editing a
    /// QSO borrows the one shared form, so this is put back when the edit
    /// ends — a logbook lookup never disturbs a QSO in progress.
    pub(super) entry_draft: Option<EntryDraft>,

    pub(super) spots_active: bool,
    pub(super) spots: VecDeque<Spot>,
    pub(super) spots_status: Option<String>,
    pub(super) filter_control: Option<spot_feed::FilterControl>,
    /// Whether cty.dat was found: the filter's geography rules need it.
    pub(super) cty_loaded: bool,
    /// The spot filter in force (`None` is no filter).
    pub(super) spot_filter: Option<std::path::PathBuf>,
    /// The filter list as last read from the filter folder.
    pub(super) spot_filters: Vec<super::spot_filter::FilterChoice>,
    pub(super) spots_needed_only: bool,
    /// Column sort chosen in the Spots table; `None` is the default
    /// order (newest spot first, stable under re-reports).
    pub(super) spots_sort: Option<super::spots::SpotSort>,
    /// Whether POTA spots are switched on (the Spots pane's POTA button).
    pub(super) pota_on: bool,
    /// Switches the POTA poller; `None` until boot has finished.
    pub(super) pota_control: Option<pota_feed::PotaControl>,
    /// POTA spots currently shown: the last poll, filtered, QRT removed.
    pub(super) pota: Vec<super::pota::Activation>,
    /// The `[pota]` band and mode filters.
    pub(super) pota_filter: super::pota::PotaFilter,
    pub(super) wsjtx_active: bool,
    pub(super) wsjtx_bind_addr: Option<String>,
    pub(super) wsjtx_imported: usize,

    /// One entry per configured rig (zero or more). UI commands target
    /// `rigs[active_rig]`. Auto-reconnect happens inside each handle's
    /// rig-control task, so manual Reconnect is no longer needed.
    pub(super) rigs: Vec<RigEntry>,
    pub(super) active_rig: usize,

    pub(super) keyer_active: bool,
    pub(super) keyer_status: Option<String>,
    pub(super) keyer_snapshot: Option<KeyerSnapshot>,
    pub(super) keyer_handle: Option<KeyerHandle>,
    /// Free-text CW waiting to be sent from the keyer pane's text box.
    pub(super) keyer_text: String,

    pub(super) so2r_active: bool,
    pub(super) so2r_status: Option<String>,
    pub(super) so2r_snapshot: Option<So2rSnapshot>,
    /// Handle for issuing SO2R switch commands. Backend ready; UI flows
    /// (TX-radio button row, RX-mode picker, etc.) are pending the
    /// upcoming UI redesign.
    #[allow(dead_code)]
    pub(super) so2r_handle: Option<So2rHandle>,

    /// Whether the CondX poller is running; false means `[condx]` is off.
    pub(super) condx_active: bool,
    /// The latest CondX reading. `None` until the first poll succeeds.
    pub(super) condx: Option<CondXSnapshot>,
    /// The Greyline map as last drawn. Cleared every second so that the
    /// map follows the clock, the theme and the station location.
    pub(super) greyline_cache: iced::widget::canvas::Cache,
    /// Per-band set of worked DXCC entity IDs. Recomputed from
    /// `awards.dxcc_by_band` on each refresh; used to annotate spots.
    pub(super) worked_by_band:
        std::collections::BTreeMap<Band, std::collections::HashSet<u16>>,

    /// The status bar message, if any. See [`super::status`].
    pub(super) status: Option<super::status::Status>,

    /// The Operating view's free-floating panels: where each one sits,
    /// which are open, their stacking order, and any drag in progress.
    pub(super) panels: Panels,

    /// Generation counter for the dupe-check debounce. Every keystroke /
    /// band change increments this; pending async checks tag their result
    /// with the snapshot they were scheduled at, and the result is
    /// applied only if the generation hasn't moved on.
    pub(super) dupe_check_gen: u64,
    /// Most recent dupe found for the current (call, band). None means
    /// either no match in the log, or the operator hasn't typed enough to
    /// resolve a callsign yet.
    pub(super) dupe_match: Option<DupeMatch>,

    /// Logbook drawer state — filter form values, last search results,
    /// per-row selection, bulk-action status. Lives on App so the drawer
    /// preserves its state across open/close cycles.
    pub(super) logbook_search: LogbookSearchState,

    /// Awards drawer state — selected award, optional band filter, and
    /// the optional cross-reference target that highlights spots in the
    /// live Spots pane.
    pub(super) awards_drawer: AwardsDrawerState,

    /// Which top-level view is currently selected (Operating / QSL /
    /// Logbook). Defaults to Operating on launch. Not persisted to disk
    /// — operators should always land in Operating after a restart.
    pub(super) current_view: ViewKind,

    /// Whether the bottom bar's Panels menu is showing.
    pub(super) panels_menu_open: bool,
    /// The QSL tab's floating panels.
    pub(super) qsl_panels: Panels,
    /// The Logbook tab's floating panels.
    pub(super) logbook_panels: Panels,

    /// Most recent outcome of `run_services_update`. Held on App
    /// (instead of dropped into self.status) so the QSL view's Service
    /// status pane can render last-update detail per service.
    pub(super) last_services_update: Option<MultiUpdateSummary>,
    /// Result of the last Full LoTW resync this session, in full. The
    /// status bar clips long messages, so the QSL tab shows this whole.
    pub(super) last_lotw_resync: Option<String>,

    /// QSL view state — service filter for the Pending pane, the
    /// current pending QSOs list, per-row selection, and last action
    /// outcome.
    pub(super) qsl_view: QslViewState,
}

impl App {
    pub fn init() -> (Self, Task<Message>) {
        // A theme file that cannot be used is said so in the status bar.
        let (themes, theme_problems) = super::theme::load_themes();
        super::fonts::install();
        let app = Self {
            service: None,
            repo: None,
            station_repo: None,
            resolver: None,
            config: None,
            boot_error: None,
            call_input: String::new(),
            band: Some(Band::M20),
            mode: Some(Mode::SSB),
            freq_input: String::new(),
            rst_sent: "59".into(),
            rst_rcvd: "59".into(),
            adif_path: String::new(),
            importing: false,
            backups: None,
            last_backup: None,
            backing_up: false,
            syncing: false,
            editing_qso: None,
            qso_detail: None,
            theme: super::theme::default_theme(),
            themes,
            theme_editor: None,
            theme_delete_armed: false,
            font_scale: 1.0,
            font_text: None,
            font_data: None,
            columns: Default::default(),
            column_drag: None,
            font_families: Default::default(),
            modal: None,
            entry_draft: None,
            station_locations: vec![],
            active_location: None,
            recent: vec![],
            pending_lotw: 0,
            pending_eqsl: 0,
            pending_clublog: 0,
            pending_qrz: 0,
            pending_hrdlog: 0,
            awards: AwardsSnapshot::default(),
            spots_active: false,
            spots: VecDeque::with_capacity(SPOT_HISTORY_LIMIT),
            spots_status: None,
            filter_control: None,
            cty_loaded: false,
            spot_filter: None,
            spot_filters: vec![super::spot_filter::FilterChoice::none()],
            spots_needed_only: false,
            spots_sort: None,
            pota_on: false,
            pota_control: None,
            pota: Vec::new(),
            pota_filter: super::pota::PotaFilter::default(),
            wsjtx_active: false,
            wsjtx_bind_addr: None,
            wsjtx_imported: 0,
            rigs: Vec::new(),
            active_rig: 0,
            keyer_active: false,
            keyer_status: None,
            keyer_snapshot: None,
            keyer_handle: None,
            keyer_text: String::new(),
            so2r_active: false,
            so2r_status: None,
            so2r_snapshot: None,
            so2r_handle: None,
            condx_active: false,
            condx: None,
            greyline_cache: iced::widget::canvas::Cache::new(),
            worked_by_band: Default::default(),
            status: theme_problems
                .into_iter()
                .next()
                .map(|p| super::status::Status::new(super::status::Level::Warning, p)),
            panels: Panels::new(PanelKind::OPERATING),
            dupe_check_gen: 0,
            dupe_match: None,
            logbook_search: LogbookSearchState::default(),
            awards_drawer: AwardsDrawerState::default(),
            current_view: ViewKind::default(),
            panels_menu_open: false,
            qsl_panels: Panels::new(PanelKind::QSL),
            logbook_panels: Panels::new(PanelKind::LOGBOOK),
            last_services_update: None,
            last_lotw_resync: None,
            qsl_view: QslViewState::default(),
        };
        (app, Task::perform(boot_app(), Message::Booted))
    }
}
