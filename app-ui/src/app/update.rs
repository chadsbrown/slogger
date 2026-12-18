use std::time::Duration;

use app_config::{KeyerMacro, MacroContext};
use chrono::Utc;
use iced::Task;
use logbook_domain::{CreateQsoCommand, QsoSearch};
use lotw_sync::TqslStationData;
use radio_core::{Band, Callsign, Mode, QsoId, StationLocation, StationLocationId};
use rig_control::{RigHandle, RigSnapshot};
use spot_feed::{Spot, SpotEvent};
use wsjtx_bridge::WsjtxMessage;

use super::boot::{create_qso, import_adif_file, refresh, save_location};
use super::constants::SPOT_HISTORY_LIMIT;
use super::helpers::{
    default_rst,
    default_freq_for_band, option_from_str, parse_mhz_to_hz, station_call_from_config,
};
use super::focus::focus_call;
use super::layout::{SavedUi, save_layout};
use super::modals::Modal;
use super::modals::station::{self, StationEditor, StationEditorMsg};
use super::theme;
use super::message::{DupeMatch, LogbookSearchResult, Message};
use super::panels::{PanelKind, Panels};
use super::services::{format_lotw_fetch, format_multi_summary, run_lotw_sync, run_services_update};
use super::spots::{SpotSort, build_worked_by_band};
use super::state::{App, EntryDraft};
use super::views::qsl::{RECENT_CONFIRMATIONS_LIMIT, confirmation_rows};

impl App {
    pub fn update(&mut self, message: Message) -> Task<Message> {
        // A modal owns the keyboard: the UI underneath must not send CW,
        // move focus or switch tabs while it is covered. (Mouse clicks
        // are already stopped by the modal's backdrop.)
        if self.modal.is_some()
            && matches!(
                message,
                Message::FunctionKey(_)
                    | Message::FocusNext
                    | Message::FocusPrevious
                    | Message::ViewChanged(_)
            )
        {
            return Task::none();
        }
        match message {
            Message::Booted(Ok(bundle)) => {
                self.service = Some(bundle.service.clone());
                self.repo = Some(bundle.repo.clone());
                self.station_repo = Some(bundle.station_repo.clone());
                self.resolver = Some(bundle.resolver);
                self.station_locations = bundle.station_locations;
                self.active_location = bundle.active_location;
                self.spots_active = bundle.spots_active;
                self.wsjtx_active = bundle.wsjtx_active;
                self.wsjtx_bind_addr = bundle.wsjtx_bind_addr;
                self.rigs = bundle.rigs;
                self.active_rig = 0;
                self.keyer_active = bundle.keyer_active;
                self.keyer_status = bundle.keyer_status;
                self.keyer_handle = bundle.keyer_handle;
                self.so2r_active = bundle.so2r_active;
                self.so2r_status = bundle.so2r_status;
                self.so2r_handle = bundle.so2r_handle;
                self.condx_active = bundle.condx_active;
                self.pota_on = bundle.pota_on;
                self.pota_control = Some(bundle.pota_control);
                let (filter, problems) = super::pota::PotaFilter::from_config(&bundle.config.pota);
                self.pota_filter = filter;
                for problem in &problems {
                    tracing::warn!("{problem}");
                }
                // An unknown key in config.toml is ignored silently too:
                // a setting under the wrong section simply has no effect.
                // These go first, since only the first problem is shown.
                let mut problems: Vec<String> = app_config::Config::default_path()
                    .map(|path| app_config::Config::unknown_keys(&path))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|key| format!("config.toml: unknown key \"{key}\" is ignored"))
                    .inspect(|problem| tracing::warn!("{problem}"))
                    .chain(problems)
                    .collect();
                // A filter key dxfeed doesn't know is ignored silently,
                // which looks exactly like a filter that isn't working.
                self.cty_loaded = bundle.cty_loaded;
                self.filter_control = bundle.filter_control;
                self.spot_filter = bundle.spot_filter;
                if let Some(problem) = bundle.spot_filter_problem {
                    problems.insert(0, format!("{problem}. No cluster spots are shown: choose another filter in the Spots panel, or fix the file and press Reload"));
                }
                problems.extend(self.spot_filter_cautions());
                self.spot_filters = super::spot_filter::choices(
                    super::spot_filter::directory(bundle.config.dxcluster.filter_dir.as_deref()).as_deref(),
                    self.spot_filter.as_deref(),
                );
                if let Some(first) = problems.into_iter().next() {
                    self.warn(first);
                }
                self.config = Some(bundle.config);
                if let Some(saved) = bundle.panel_layout {
                    self.panels = Panels::from_saved(PanelKind::OPERATING, saved.panels);
                    self.qsl_panels = Panels::from_saved(PanelKind::QSL, saved.qsl_panels);
                    self.logbook_panels =
                        Panels::from_saved(PanelKind::LOGBOOK, saved.logbook_panels);
                    if let Some(scale) = saved.font_scale {
                        self.font_scale = scale.clamp(theme::FONT_SCALE_MIN, theme::FONT_SCALE_MAX);
                    }
                    self.columns =
                        super::columns::ColumnWidths::from_saved(&saved.column_widths);
                    self.font_text = saved.font_text;
                    self.font_data = saved.font_data;
                    super::fonts::apply(self.font_text.as_deref(), self.font_data.as_deref());
                    if let Some(t) = saved
                        .theme
                        .as_deref()
                        .and_then(|name| theme::theme_by_name(&self.themes, name))
                    {
                        self.theme = t;
                    }
                }
                // The QSL tab may have been opened before the database was.
                let confirmations = if self.current_view == super::views::ViewKind::Qsl {
                    self.confirmations_task()
                } else {
                    Task::none()
                };
                // Land with the cursor in the Call field: the operator can
                // start typing the moment the window appears.
                // A backup when the newest is older than the configured
                // interval (or there is none yet).
                self.last_backup = bundle.backups.as_ref().and_then(|b| b.latest());
                let backup = match &bundle.backups {
                    Some(backups) if backups.due(Utc::now()) => {
                        self.backing_up = true;
                        let backups = backups.clone();
                        Task::perform(async move { backups.run().await }, Message::BackupFinished)
                    }
                    _ => Task::none(),
                };
                self.backups = bundle.backups;
                Task::batch([
                    Task::perform(
                        refresh(bundle.repo, bundle.station_repo, bundle.service),
                        Message::Refreshed,
                    ),
                    backup,
                    confirmations,
                    focus_call(),
                ])
            }
            Message::Booted(Err(e)) => {
                self.boot_error = Some(e);
                Task::none()
            }
            Message::CallChanged(s) => {
                // Callsigns are always upper-case; normalising here means
                // the operator never has to think about Caps Lock.
                self.call_input = s.to_ascii_uppercase();
                self.schedule_dupe_check()
            }
            Message::BandChanged(b) => {
                self.band = Some(b);
                if let Some(hz) = default_freq_for_band(b) {
                    self.freq_input = format!("{:.4}", hz as f64 / 1_000_000.0);
                }
                // The last-worked line covers every band, so it stands.
                Task::none()
            }
            Message::ModeChanged(m) => {
                self.set_mode(m);
                Task::none()
            }
            Message::FreqChanged(s) => {
                self.freq_input = s;
                Task::none()
            }
            Message::RstSentChanged(s) => {
                self.rst_sent = s;
                Task::none()
            }
            Message::RstRcvdChanged(s) => {
                self.rst_rcvd = s;
                Task::none()
            }
            Message::LogPressed => self.submit_qso(),
            Message::QsoSelected(id) => {
                let Some(svc) = self.service.clone() else {
                    return Task::none();
                };
                if self.editing_qso.is_none() {
                    self.entry_draft = Some(EntryDraft {
                        call_input: self.call_input.clone(),
                        band: self.band,
                        mode: self.mode.clone(),
                        freq_input: self.freq_input.clone(),
                        rst_sent: self.rst_sent.clone(),
                        rst_rcvd: self.rst_rcvd.clone(),
                    });
                }
                self.editing_qso = Some(id);
                self.qso_detail = None;
                Task::perform(
                    async move {
                        match svc.get_qso_detail(&id).await {
                            Ok(Some(q)) => Ok(q),
                            Ok(None) => Err("qso not found".into()),
                            Err(e) => Err(e.to_string()),
                        }
                    },
                    Message::QsoLoadedForEdit,
                )
            }
            Message::QsoLoadedForEdit(Ok(detail)) => {
                let q = detail.qso.clone();
                self.qso_detail = Some(detail);
                self.call_input = q.call.as_str().to_string();
                self.band = q.band;
                self.mode = q.mode;
                self.freq_input = q
                    .freq_hz
                    .map(|hz| format!("{:.5}", hz as f64 / 1_000_000.0))
                    .unwrap_or_default();
                self.rst_sent = q.rst_sent.unwrap_or_default();
                self.rst_rcvd = q.rst_rcvd.unwrap_or_default();
                Task::none()
            }
            Message::QsoLoadedForEdit(Err(e)) => {
                self.fail(format!("load qso error: {e}"));
                self.end_edit()
            }
            Message::CancelEditPressed => Task::batch([self.end_edit(), focus_call()]),
            Message::DeletePressed => {
                let Some(svc) = self.service.clone() else {
                    return Task::none();
                };
                let Some(id) = self.editing_qso else {
                    return Task::none();
                };
                Task::perform(
                    async move { svc.delete_qso(&id).await.map_err(|e| e.to_string()) },
                    Message::QsoDeleted,
                )
            }
            Message::QsoDeleted(Ok(())) => {
                self.settle();
                Task::batch([self.end_edit(), self.refresh_task()])
            }
            Message::QsoDeleted(Err(e)) => {
                self.fail(format!("delete error: {e}"));
                Task::none()
            }
            Message::QsoUpdated(Ok(())) => {
                self.settle();
                Task::batch([self.end_edit(), self.refresh_task(), focus_call()])
            }
            Message::QsoUpdated(Err(e)) => {
                self.fail(format!("update error: {e}"));
                Task::none()
            }
            Message::WsjtxMessage(WsjtxMessage::LoggedAdif { id, adif }) => {
                let Some(svc) = self.service.clone() else {
                    return Task::none();
                };
                tracing::info!(instance = %id, "wsjtx logged a qso; importing");
                // A QSO made right now was made from the active station
                // location, the same as one typed into the entry form.
                // Without this the import would invent a location from
                // the record's MY_GRIDSQUARE.
                let location = self.active_location.as_ref().map(|l| l.id);
                Task::perform(
                    async move {
                        let mut outcome = match logbook_domain::parse_adif(&adif) {
                            Ok(o) => o,
                            Err(e) => return Err(e.to_string()),
                        };
                        if location.is_some() {
                            for cmd in &mut outcome.commands {
                                cmd.station_location_id = location;
                            }
                        }
                        let report = svc.import_qsos(outcome.commands).await;
                        Ok(report.created)
                    },
                    Message::WsjtxImportFinished,
                )
            }
            Message::WsjtxMessage(_) => Task::none(),
            Message::WsjtxImportFinished(Ok(count)) => {
                self.wsjtx_imported += count;
                self.settle();
                self.refresh_task()
            }
            Message::WsjtxImportFinished(Err(e)) => {
                self.fail(format!("wsjtx import error: {e}"));
                Task::none()
            }
            Message::RigSnapshot(tagged) => {
                let Some(entry) = self.rigs.get_mut(tagged.rig_index) else {
                    return Task::none();
                };
                let previous = entry.snapshot.replace(tagged.snapshot);
                if tagged.rig_index == self.active_rig {
                    self.follow_rig(previous.as_ref())
                } else {
                    Task::none()
                }
            }
            Message::ActiveRigChanged(idx) => {
                if idx >= self.rigs.len() {
                    return Task::none();
                }
                self.active_rig = idx;
                // The form now describes a different radio: resync it fully.
                let follow = self.follow_rig(None);
                // Active-radio abstraction: when SO2R is configured, the
                // same click that switches the entry-form / rig-command
                // target also moves the OTRSP TX line. Otherwise an
                // operator who clicked "R2" in the Station pane would
                // tune Radio 2 but transmit on Radio 1 — silent footgun.
                // The headphones follow too, so in mono the operator hears
                // the radio they just switched to.
                if let Some(handle) = self.so2r_handle.clone() {
                    let radio = (idx as u8) + 1;
                    let mode = self.so2r_rx_mode();
                    let so2r = Task::perform(
                        async move {
                            handle
                                .set_tx_radio(radio)
                                .await
                                .map_err(|e| format!("SO2R set_tx error: {e}"))?;
                            handle
                                .set_rx_audio(radio, mode)
                                .await
                                .map_err(|e| format!("SO2R set_rx error: {e}"))?;
                            Ok(format!("SO2R TX/RX → R{radio}"))
                        },
                        Message::SendToRigFinished,
                    );
                    return Task::batch([follow, so2r]);
                }
                follow
            }
            Message::So2rRxModeSelected(mode) => {
                let Some(handle) = self.so2r_handle.clone() else {
                    return Task::none();
                };
                let radio = (self.active_rig as u8) + 1;
                Task::perform(
                    async move {
                        handle
                            .set_rx_audio(radio, mode)
                            .await
                            .map(|()| format!("SO2R RX {mode}"))
                            .map_err(|e| format!("SO2R set_rx error: {e}"))
                    },
                    Message::SendToRigFinished,
                )
            }
            Message::UseRigPressed => self.use_rig_now(),
            Message::SendToRigPressed => self.send_to_rig(),
            Message::SendToRigFinished(Ok(note)) => {
                // Tuning the rig is visible on the rig; only a mode that
                // couldn't be sent is worth a line.
                if note.contains("skipped") {
                    self.notice(format!("rig: {note}"));
                } else {
                    self.settle();
                }
                Task::none()
            }
            Message::SendToRigFinished(Err(e)) => {
                self.fail(format!("rig set error: {e}"));
                Task::none()
            }
            Message::KeyerSnapshot(snap) => {
                self.keyer_snapshot = Some(snap);
                Task::none()
            }
            Message::So2rSnapshotMsg(snap) => {
                self.so2r_snapshot = Some(snap);
                Task::none()
            }
            Message::CondXSnapshot(snap) => {
                self.condx = Some(snap);
                Task::none()
            }
            Message::QsoCreated(Ok(_id)) => {
                self.settle();
                self.call_input.clear();
                self.dupe_match = None;
                // Refocus the Call input so the operator can immediately
                // type the next callsign without reaching for the mouse.
                Task::batch([self.refresh_task(), focus_call()])
            }
            Message::QsoCreated(Err(e)) => {
                self.fail(format!("log error: {e}"));
                Task::none()
            }
            Message::Refreshed(Ok(snap)) => {
                self.recent = snap.recent;
                self.pending_lotw = snap.pending_lotw;
                self.pending_eqsl = snap.pending_eqsl;
                self.pending_clublog = snap.pending_clublog;
                self.pending_qrz = snap.pending_qrz;
                self.pending_hrdlog = snap.pending_hrdlog;
                self.worked_by_band = build_worked_by_band(&snap.awards);
                self.awards = snap.awards;
                self.station_locations = snap.station_locations;
                Task::none()
            }
            Message::Refreshed(Err(e)) => {
                self.fail(format!("refresh error: {e}"));
                Task::none()
            }
            Message::AdifPathChanged(s) => {
                self.adif_path = s;
                Task::none()
            }
            Message::ImportPressed => {
                let (Some(svc), Some(_)) = (self.service.clone(), self.repo.clone()) else {
                    return Task::none();
                };
                let path = self.adif_path.trim().to_string();
                if path.is_empty() {
                    self.notice("ADIF path is empty");
                    return Task::none();
                }
                self.importing = true;
                self.say(format!("importing {path}…"));
                // An import can add thousands of QSOs and there is no
                // undo, so the log is backed up first; if that fails the
                // import does not run.
                let backups = self.backups.clone();
                Task::perform(
                    async move {
                        if let Some(backups) = backups {
                            backups.run().await.map_err(|e| {
                                format!("the backup before it failed, so nothing was imported: {e}")
                            })?;
                        }
                        import_adif_file(svc, path).await
                    },
                    Message::ImportFinished,
                )
            }
            Message::BackupPressed => {
                let Some(backups) = self.backups.clone() else {
                    return Task::none();
                };
                self.backing_up = true;
                self.say("backing up the logbook…");
                Task::perform(async move { backups.run().await }, Message::BackupFinished)
            }
            Message::BackupFinished(Ok(done)) => {
                self.backing_up = false;
                self.last_backup = Some(done.at);
                self.say(format!("logbook backed up ({} QSOs) to {}", done.qsos, done.snapshot.display()));
                Task::none()
            }
            Message::BackupFinished(Err(e)) => {
                self.backing_up = false;
                // Stays in the bar until dismissed: a log that is not
                // being backed up should not go unnoticed.
                self.warn(format!("logbook backup failed: {e}"));
                Task::none()
            }
            Message::ImportFinished(Ok(summary)) => {
                self.importing = false;
                if let Some(backups) = &self.backups {
                    self.last_backup = backups.latest();
                }
                let mut msg = format!(
                    "import: created {} / duplicates {} / skipped {} / parse-errors {}",
                    summary.created, summary.duplicates, summary.skipped, summary.parse_errors
                );
                if summary.locations_created > 0 {
                    msg.push_str(&format!(
                        " / new station locations {}",
                        summary.locations_created
                    ));
                }
                if let Some(first) = summary.first_errors.first() {
                    msg.push_str(&format!(" — first: {first}"));
                }
                self.say(msg);
                self.refresh_task()
            }
            Message::ImportFinished(Err(e)) => {
                self.importing = false;
                self.fail(format!("import error: {e}"));
                Task::none()
            }
            Message::ServicesUpdatePressed => self.start_services_update(),
            Message::ServicesUpdateFinished(summary) => {
                self.syncing = false;
                self.say(format_multi_summary(&summary));
                // Persist the summary so the QSL view's Service status
                // pane can render per-service detail (last error,
                // counts, etc.) without losing it the next time
                // self.status is overwritten.
                self.last_services_update = Some(summary);
                self.refresh_task()
            }
            Message::LotwFullResyncPressed => self.start_lotw_full_resync(),
            Message::LotwFullResyncFinished(result) => {
                self.syncing = false;
                let message = match &result {
                    Ok(f) => format!("LoTW: {}", format_lotw_fetch(f)),
                    Err(e) => format!("LoTW full resync failed: {e}"),
                };
                // The status bar clips; keep the whole result where it
                // can be read (QSL tab) and in the log.
                tracing::info!("{message}");
                self.last_lotw_resync = Some(message.clone());
                self.say(message);
                // The QSL view's LoTW row shows the latest sync; the
                // upload part of the last update still stands.
                if let Some(lotw) = self
                    .last_services_update
                    .as_mut()
                    .and_then(|s| s.lotw.as_mut())
                {
                    lotw.fetch_skipped_reason = None;
                    (lotw.fetch, lotw.fetch_error) = match result {
                        Ok(f) => (Some(f), None),
                        Err(e) => (None, Some(e)),
                    };
                }
                self.refresh_task()
            }
            Message::StationLocationSelected(opt) => self.select_station_location(opt.id),
            Message::EditStationPressed => {
                let current = self.active_location.clone();
                self.open_station_editor(current)
            }
            Message::NewStationPressed => self.open_station_editor(None),
            Message::StationEditor(msg) => self.station_editor_update(msg),
            Message::StationSaved(Ok(loc)) => {
                if matches!(self.modal, Some(Modal::StationEditor(_))) {
                    self.modal = None;
                }
                match self.station_locations.iter_mut().find(|l| l.id == loc.id) {
                    Some(existing) => *existing = loc.clone(),
                    None => self.station_locations.push(loc.clone()),
                }
                self.station_locations.sort_by(|a, b| a.name.cmp(&b.name));
                self.settle();
                let _ = self.select_station_location(loc.id);
                focus_call()
            }
            Message::StationSaved(Err(e)) => {
                match &mut self.modal {
                    Some(Modal::StationEditor(editor)) => {
                        editor.saving = false;
                        editor.error = Some(format!("save failed: {e}"));
                    }
                    _ => self.fail(format!("save station error: {e}")),
                }
                Task::none()
            }
            Message::SpotEvent(SpotEvent::Spot(spot)) => {
                self.spots.push_front(spot);
                while self.spots.len() > SPOT_HISTORY_LIMIT {
                    self.spots.pop_back();
                }
                Task::none()
            }
            Message::SpotEvent(SpotEvent::Withdrawn { call, freq_hz }) => {
                self.spots
                    .retain(|s| !(s.call == call && s.freq_hz == freq_hz));
                Task::none()
            }
            Message::SpotEvent(SpotEvent::SourceStatus { source_id, status }) => {
                self.spots_status = Some(format!("{source_id}: {status}"));
                Task::none()
            }
            Message::SpotEvent(SpotEvent::Error { message }) => {
                tracing::warn!(error = %message, "spot feed error");
                Task::none()
            }
            Message::SpotEvent(SpotEvent::FilterChanged { filter }) => {
                // Everything on screen passed the old filter. POTA spots
                // are kept: the filter never applied to them.
                self.spots.clear();
                self.spot_filter = filter;
                self.rescan_spot_filters();
                let name = match &self.spot_filter {
                    Some(path) => super::spot_filter::FilterChoice::for_path(path).label,
                    None => "none".to_string(),
                };
                match self.spot_filter_cautions().into_iter().next() {
                    Some(caution) => self.warn(caution),
                    None => self.say(format!("spot filter: {name}. Cluster spots cleared; reconnecting")),
                }
                self.save_panel_layout()
            }
            Message::SpotFilterPicked(choice) => self.switch_spot_filter(choice.path),
            Message::SpotFilterReload => self.switch_spot_filter(self.spot_filter.clone()),
            Message::SpotFiltersOpened => {
                self.rescan_spot_filters();
                Task::none()
            }
            Message::PotaSpots(spots) => {
                // A poll that was in flight when POTA was switched off.
                if self.pota_on {
                    self.pota = super::pota::refresh(&self.pota, spots, &self.pota_filter);
                }
                Task::none()
            }
            Message::TogglePota => {
                self.pota_on = !self.pota_on;
                if let Some(control) = &self.pota_control {
                    control.set_enabled(self.pota_on);
                }
                if !self.pota_on {
                    self.pota.clear();
                    // Its column goes with it, so a sort on it would be
                    // one the operator can no longer see or undo.
                    if self.spots_sort.is_some_and(|s| s.column == super::spots::SpotColumn::Pota) {
                        self.spots_sort = None;
                    }
                }
                self.save_panel_layout()
            }
            Message::SpotClicked(spot) => self.apply_spot(spot),
            Message::ToggleSpotsNeededOnly => {
                self.spots_needed_only = !self.spots_needed_only;
                Task::none()
            }
            Message::SpotsSortClicked(column) => {
                self.spots_sort = SpotSort::clicked(self.spots_sort, column);
                Task::none()
            }
            // ---- Floating panels ----
            Message::PanelPressed(kind) => {
                self.panels_with(kind).raise(kind);
                Task::none()
            }
            Message::PanelDragStarted { kind, mode, canvas } => {
                self.panels_with(kind).start_drag(kind, mode, canvas);
                Task::none()
            }
            Message::PanelPointerMoved(position) => {
                for panels in self.all_panels() {
                    panels.drag_to(position);
                }
                Task::none()
            }
            Message::PanelPointerReleased => {
                // Every set is asked, so none is left mid-drag.
                let mut ended = false;
                for panels in self.all_panels() {
                    ended |= panels.end_drag();
                }
                if ended { self.save_panel_layout() } else { Task::none() }
            }
            Message::PanelToggled(kind) => {
                self.panels_with(kind).toggle(kind);
                self.save_panel_layout()
            }
            Message::PanelsReset => {
                match self.current_view {
                    super::views::ViewKind::Operating => self.panels.reset(),
                    super::views::ViewKind::Qsl => self.qsl_panels.reset(),
                    super::views::ViewKind::Logbook => self.logbook_panels.reset(),
                }
                self.panels_menu_open = false;
                self.save_panel_layout()
            }
            Message::PanelsMenuToggled => {
                self.panels_menu_open = !self.panels_menu_open;
                Task::none()
            }
            Message::PanelsMenuClosed => {
                self.panels_menu_open = false;
                Task::none()
            }
            Message::LayoutSaveCompleted => Task::none(),

            // ---- Logbook drawer ----
            Message::LogbookCallPrefixChanged(s) => {
                self.logbook_search.call_prefix = s;
                Task::none()
            }
            Message::LogbookExactCallChanged(s) => {
                self.logbook_search.exact_call = s;
                Task::none()
            }
            Message::LogbookBandChanged(bf) => {
                self.logbook_search.band = bf;
                Task::none()
            }
            Message::LogbookModeChanged(mf) => {
                self.logbook_search.mode = mf;
                Task::none()
            }
            Message::LogbookLotwFilterChanged(lf) => {
                self.logbook_search.lotw_filter = lf;
                Task::none()
            }
            Message::LogbookLocationFilterChanged(opt) => {
                self.logbook_search.location_filter = opt;
                Task::none()
            }
            Message::LogbookAssignTargetChanged(opt) => {
                self.logbook_search.assign_target = Some(opt);
                Task::none()
            }
            Message::LogbookBulkAssignLocation => self.run_logbook_bulk_assign_location(),
            Message::LogbookSearchPressed => self.run_logbook_search(),
            Message::LogbookSearchFinished { generation, result } => {
                if generation != self.logbook_search.generation {
                    return Task::none();
                }
                self.logbook_search.searching = false;
                match result {
                    Ok(LogbookSearchResult { results, total }) => {
                        // Selection is per-id; preserve any selections
                        // that are still present in the new result set.
                        self.logbook_search
                            .selected
                            .retain(|id| results.iter().any(|q| q.id == *id));
                        self.logbook_search.results = results;
                        self.logbook_search.total_count = Some(total);
                    }
                    Err(e) => {
                        self.logbook_search.last_action =
                            Some(format!("search error: {e}"));
                    }
                }
                Task::none()
            }
            Message::LogbookRowToggle(id) => {
                if !self.logbook_search.selected.remove(&id) {
                    self.logbook_search.selected.insert(id);
                }
                Task::none()
            }
            Message::LogbookClearSelection => {
                self.logbook_search.selected.clear();
                Task::none()
            }
            Message::LogbookBulkDelete => self.run_logbook_bulk_delete(),
            Message::LogbookBulkMarkUploaded(service) => {
                self.run_logbook_bulk_mark_uploaded(service)
            }
            Message::AwardsKindChanged(kind) => {
                self.awards_drawer.selected_kind =
                    super::drawers::awards::AwardKindOpt(kind);
                // Clear any active spot-highlight target — it would point
                // at a unit of the old kind, which the spots panel can't
                // sensibly cross-reference against the new view.
                self.awards_drawer.target_unit = None;
                Task::none()
            }
            Message::AwardsBandFilterChanged(bf) => {
                self.awards_drawer.band_filter = bf;
                Task::none()
            }
            Message::AwardsSetTarget(target) => {
                self.awards_drawer.target_unit = Some(target);
                Task::none()
            }
            Message::AwardsClearTarget => {
                self.awards_drawer.target_unit = None;
                Task::none()
            }
            Message::KeyerSendMacro(text) => self.send_cw(text),
            Message::KeyerSendFinished(result) => {
                if let Err(e) = result {
                    self.fail(format!("keyer error: {e}"));
                }
                Task::none()
            }
            Message::Tick => {
                self.greyline_cache.clear();
                Task::none()
            }
            Message::FontScaleUp => self.set_font_scale(self.font_scale + theme::FONT_SCALE_STEP),
            Message::FontScaleDown => self.set_font_scale(self.font_scale - theme::FONT_SCALE_STEP),
            Message::FontScaleReset => self.set_font_scale(1.0),
            Message::FontPicked(kind, choice) => {
                match kind {
                    super::fonts::FontKind::Text => self.font_text = choice.to_saved(),
                    super::fonts::FontKind::Data => self.font_data = choice.to_saved(),
                }
                super::fonts::apply(self.font_text.as_deref(), self.font_data.as_deref());
                self.save_panel_layout()
            }
            Message::ColumnDragStarted(col) => {
                self.column_drag =
                    Some(super::columns::ColumnDrag::new(col, self.columns.get(col)));
                Task::none()
            }
            Message::ColumnDragMoved(x) => {
                if let Some(drag) = &mut self.column_drag {
                    let width = drag.width_at(x);
                    self.columns.set(drag.col, width);
                }
                Task::none()
            }
            Message::ColumnDragEnded => match self.column_drag.take() {
                Some(_) => self.save_panel_layout(),
                None => Task::none(),
            },
            Message::ColumnReset(col) => {
                self.column_drag = None;
                self.columns.reset(col);
                self.save_panel_layout()
            }
            Message::ThemeSelected(t) => {
                self.theme = t;
                self.theme_delete_armed = false;
                self.save_panel_layout()
            }
            Message::EditTheme { copy } => self.edit_theme(copy),
            Message::DeleteTheme => self.delete_theme(),
            Message::ThemeEditor(message) => self.update_theme_editor(message),
            Message::OpenModal(modal) => {
                if matches!(modal, super::modals::Modal::ThemePicker) {
                    // Pick up theme files added or edited since the last
                    // look, including edits to the theme in use.
                    self.reload_themes();
                    self.theme_delete_armed = false;
                    let current = self.theme.to_string();
                    if let Some(t) = theme::theme_by_name(&self.themes, &current) {
                        self.theme = t;
                    }
                }
                if matches!(modal, super::modals::Modal::Fonts) {
                    self.font_families = super::fonts::families();
                }
                self.modal = Some(modal);
                Task::none()
            }
            Message::CloseModal => {
                self.modal = None;
                Task::none()
            }
            Message::ModalClicked => Task::none(),
            Message::FocusNext => iced::widget::operation::focus_next(),
            Message::FocusPrevious => iced::widget::operation::focus_previous(),
            Message::EscapePressed => self.escape(),
            Message::FunctionKey(n) => {
                let Some(m) = self.keyer_macros().into_iter().nth(n as usize - 1) else {
                    return Task::none();
                };
                match self.expand_macro(&m) {
                    Ok(text) => self.send_cw(text),
                    Err(missing) => {
                        self.notice(format!(
                            "F{n} {}: nothing to send for {missing} yet",
                            m.label
                        ));
                        Task::none()
                    }
                }
            }
            Message::KeyerTextChanged(s) => {
                self.keyer_text = s.to_ascii_uppercase();
                Task::none()
            }
            Message::KeyerTextSubmitted => {
                let text = self.keyer_text.trim().to_string();
                if text.is_empty() || self.keyer_handle.is_none() {
                    // Keep the text if there's no keyer to send it to.
                    return self.send_cw(text);
                }
                self.keyer_text.clear();
                self.send_cw(text)
            }
            Message::KeyerAbortPressed => self.abort_cw(),
            Message::KeyerSetWpm(wpm) => {
                let Some(handle) = self.keyer_handle.clone() else {
                    return Task::none();
                };
                let wpm = wpm.clamp(5, 50);
                Task::perform(
                    async move {
                        handle.set_wpm(wpm).await.map(|()| wpm).map_err(|e| e.to_string())
                    },
                    Message::KeyerSetWpmFinished,
                )
            }
            Message::KeyerSetWpmFinished(Ok(wpm)) => {
                // Reflect the new speed immediately; the keyer only reports
                // speed changes made on its own pot.
                if let Some(snap) = self.keyer_snapshot.as_mut() {
                    snap.wpm = wpm;
                }
                Task::none()
            }
            Message::KeyerSetWpmFinished(Err(e)) => {
                self.fail(format!("keyer speed error: {e}"));
                Task::none()
            }
            Message::KeyerAbortFinished(result) => {
                match result {
                    Ok(()) => self.settle(),
                    Err(e) => self.fail(format!("keyer abort error: {e}")),
                }
                Task::none()
            }
            Message::ViewChanged(view) => {
                // An edit belongs to the tab it started in: leaving that
                // tab abandons it, so a QSO picked in the Logbook never
                // shows up in the Operating entry form (or the reverse).
                let ended = if view != self.current_view && self.editing_qso.is_some() {
                    self.end_edit()
                } else {
                    Task::none()
                };
                self.current_view = view;
                // The menu lists one tab's panels.
                self.panels_menu_open = false;
                // Auto-refresh the QSL Pending pane on first switch
                // into QSL so the operator sees fresh data immediately.
                let confirmations = if matches!(view, super::views::ViewKind::Qsl)
                    && self.qsl_view.confirmations.is_none()
                {
                    self.confirmations_task()
                } else {
                    Task::none()
                };
                if matches!(view, super::views::ViewKind::Qsl)
                    && self.qsl_view.pending.is_empty()
                    && !self.qsl_view.loading_pending
                {
                    return Task::batch([ended, confirmations, self.run_qsl_pending_refresh()]);
                }
                Task::batch([ended, confirmations])
            }
            Message::ConfirmationsLoaded(Ok(rows)) => {
                self.qsl_view.confirmations = Some(rows);
                self.qsl_view.confirmations_error = None;
                Task::none()
            }
            Message::ConfirmationsLoaded(Err(e)) => {
                // The list already shown, if any, stays up under the error.
                self.qsl_view.confirmations_error = Some(e);
                Task::none()
            }
            Message::ConfirmationClicked(id) => {
                // The Logbook tab is where one QSO is shown in full. Switch
                // first: the edit QsoSelected starts then belongs to that
                // tab, and ends when the operator leaves it.
                let switched = self.update(Message::ViewChanged(super::views::ViewKind::Logbook));
                let selected = self.update(Message::QsoSelected(id));
                Task::batch([switched, selected])
            }
            Message::QslServiceFilterChanged(filter) => {
                self.qsl_view.service_filter = filter;
                // Selection refers to QSO IDs from the previous filter;
                // those may not be in the new pending list, so clear.
                self.qsl_view.selected.clear();
                self.run_qsl_pending_refresh()
            }
            Message::QslPendingRefreshPressed => self.run_qsl_pending_refresh(),
            Message::QslPendingRefreshed(result) => {
                self.qsl_view.loading_pending = false;
                match result {
                    Ok(rows) => {
                        // Drop stale selections that aren't in the new list.
                        self.qsl_view
                            .selected
                            .retain(|id| rows.iter().any(|q| q.id == *id));
                        self.qsl_view.pending = rows;
                        self.qsl_view.last_action = None;
                    }
                    Err(e) => {
                        self.qsl_view.last_action = Some(format!("refresh error: {e}"));
                    }
                }
                Task::none()
            }
            Message::QslPendingRowToggle(id) => {
                if !self.qsl_view.selected.remove(&id) {
                    self.qsl_view.selected.insert(id);
                }
                Task::none()
            }
            Message::QslClearSelection => {
                self.qsl_view.selected.clear();
                Task::none()
            }
            Message::QslBulkMarkUploaded(service) => {
                let Some(svc) = self.service.clone() else {
                    return Task::none();
                };
                let ids: Vec<radio_core::QsoId> =
                    self.qsl_view.selected.iter().copied().collect();
                if ids.is_empty() {
                    return Task::none();
                }
                let attempted = ids.len();
                let now = Utc::now();
                Task::perform(
                    async move {
                        let marked = svc
                            .bulk_mark_uploaded(&ids, &service, now)
                            .await;
                        Ok(format!(
                            "marked {marked} / {attempted} as uploaded to {service}"
                        ))
                    },
                    Message::QslBulkFinished,
                )
            }
            Message::QslBulkDelete => {
                let Some(svc) = self.service.clone() else {
                    return Task::none();
                };
                let ids: Vec<radio_core::QsoId> =
                    self.qsl_view.selected.iter().copied().collect();
                if ids.is_empty() {
                    return Task::none();
                }
                let attempted = ids.len();
                Task::perform(
                    async move {
                        let deleted = svc.bulk_soft_delete(&ids).await;
                        Ok(format!("deleted {deleted} / {attempted} QSOs"))
                    },
                    Message::QslBulkFinished,
                )
            }
            Message::QslBulkFinished(result) => {
                self.qsl_view.last_action = Some(match result {
                    Ok(s) => s,
                    Err(e) => format!("bulk error: {e}"),
                });
                self.qsl_view.selected.clear();
                let refresh = self.run_qsl_pending_refresh();
                Task::batch([refresh, self.refresh_task()])
            }
            Message::LogbookBulkFinished { generation, result } => {
                if generation != self.logbook_search.generation {
                    return Task::none();
                }
                let message = match result {
                    Ok(m) => m,
                    Err(e) => format!("bulk error: {e}"),
                };
                self.logbook_search.last_action = Some(message);
                // After a bulk action the result list may be stale (rows
                // deleted, service state changed). Re-run the same search
                // to refresh + clear stale selections.
                self.logbook_search.selected.clear();
                let refresh = self.run_logbook_search();
                Task::batch([refresh, self.refresh_task()])
            }
            Message::DupeCheckFinished { generation, dupe } => {
                // Drop stale results: if the operator kept typing while
                // the debounced query was in flight, dupe_check_gen has
                // moved on and this answer no longer matches the form.
                if generation == self.dupe_check_gen {
                    self.dupe_match = dupe;
                }
                Task::none()
            }
        }
    }

    /// Esc. Stops CW first if the keyer is mid-message (the operator's
    /// reflex when something goes wrong on the air); otherwise, on the
    /// Operating view, cancels an edit or wipes the call and refocuses it.
    fn escape(&mut self) -> Task<Message> {
        let keying = self.keyer_snapshot.as_ref().is_some_and(|s| s.keying);
        if keying && self.keyer_handle.is_some() {
            return self.abort_cw();
        }
        if self.modal.take().is_some() {
            return Task::none();
        }
        if self.current_view != super::views::ViewKind::Operating {
            return Task::none();
        }
        if self.editing_qso.is_some() {
            return self.update(Message::CancelEditPressed);
        }
        self.call_input.clear();
        self.dupe_match = None;
        self.dupe_check_gen = self.dupe_check_gen.wrapping_add(1);
        focus_call()
    }

    /// The operator's own callsign: active station location first, then
    /// the `[station]` config fallback.
    pub(super) fn my_call(&self) -> Option<String> {
        self.active_location
            .as_ref()
            .and_then(|loc| loc.station_callsign.as_ref().map(|c| c.as_str().to_string()))
            .or_else(|| {
                self.config
                    .as_ref()
                    .and_then(|c| c.station.default_callsign.clone())
            })
    }

    /// The CW message buttons: `[[keyer.macro]]` from config, or the
    /// built-in set. Position in this list is the F-key number minus one.
    pub(super) fn keyer_macros(&self) -> Vec<KeyerMacro> {
        match &self.config {
            Some(cfg) => cfg.keyer.macros(),
            None => KeyerMacro::defaults(),
        }
    }

    /// Fills a message's placeholders from the live operating context.
    /// `Err` names the placeholder that has no value yet.
    pub(super) fn expand_macro(&self, m: &KeyerMacro) -> Result<String, &'static str> {
        let my_call = self.my_call();
        m.expand(MacroContext {
            my_call: my_call.as_deref(),
            call: Some(self.call_input.as_str()),
            rst_sent: Some(self.rst_sent.as_str()),
        })
    }

    /// Queue CW on the keyer.
    /// Finishes an edit (saved, deleted, cancelled or abandoned) and hands
    /// the entry form back: whatever it held before the edit is restored,
    /// then it is resynced with the rig, which may have moved meanwhile.
    fn end_edit(&mut self) -> Task<Message> {
        self.editing_qso = None;
        self.qso_detail = None;
        match self.entry_draft.take() {
            Some(draft) => {
                self.call_input = draft.call_input;
                self.band = draft.band;
                self.mode = draft.mode;
                self.freq_input = draft.freq_input;
                self.rst_sent = draft.rst_sent;
                self.rst_rcvd = draft.rst_rcvd;
            }
            None => self.call_input.clear(),
        }
        let follow = self.follow_rig(None);
        Task::batch([follow, self.schedule_dupe_check()])
    }

    /// The SO2R headphone mode as last reported by the switch: `"stereo"`
    /// (one radio per ear) or `"mono"` (the active radio in both ears).
    /// Reverse stereo counts as stereo; unknown counts as mono.
    pub(super) fn so2r_rx_mode(&self) -> &'static str {
        match self.so2r_snapshot.as_ref().map(|s| s.rx_mode.as_str()) {
            Some("stereo" | "reverse_stereo") => "stereo",
            _ => "mono",
        }
    }

    fn send_cw(&mut self, text: String) -> Task<Message> {
        if text.is_empty() {
            return Task::none();
        }
        let Some(handle) = self.keyer_handle.clone() else {
            self.notice("keyer not connected");
            return Task::none();
        };
        Task::perform(
            async move { handle.send_message(&text).await.map_err(|e| e.to_string()) },
            Message::KeyerSendFinished,
        )
    }

    /// Stop sending immediately and flush the keyer's buffer.
    fn abort_cw(&mut self) -> Task<Message> {
        let Some(handle) = self.keyer_handle.clone() else {
            return Task::none();
        };
        Task::perform(
            async move { handle.abort().await.map_err(|e| e.to_string()) },
            Message::KeyerAbortFinished,
        )
    }

    /// Builds a `QsoSearch` from the logbook drawer filter form and runs
    /// it. Bumps the generation so any in-flight result from a prior
    /// search is dropped.
    fn run_logbook_search(&mut self) -> Task<Message> {
        let Some(svc) = self.service.clone() else {
            return Task::none();
        };
        self.logbook_search.generation =
            self.logbook_search.generation.wrapping_add(1);
        let generation = self.logbook_search.generation;
        let search = self.build_logbook_search();
        self.logbook_search.last_search = Some(search.clone());
        self.logbook_search.searching = true;
        Task::perform(
            async move {
                let count = svc.count_matching(search.clone()).await.map_err(|e| e.to_string())?;
                let results = svc.search_qsos(search).await.map_err(|e| e.to_string())?;
                Ok(LogbookSearchResult {
                    results,
                    total: count,
                })
            },
            move |result| Message::LogbookSearchFinished { generation, result },
        )
    }

    /// Bulk soft-delete every currently-selected QSO. No-op if no rows
    /// are selected. Reports the success count via `last_action`.
    fn run_logbook_bulk_delete(&mut self) -> Task<Message> {
        let Some(svc) = self.service.clone() else {
            return Task::none();
        };
        let ids: Vec<QsoId> = self.logbook_search.selected.iter().copied().collect();
        if ids.is_empty() {
            return Task::none();
        }
        let generation = self.logbook_search.generation;
        let attempted = ids.len();
        Task::perform(
            async move {
                let deleted = svc.bulk_soft_delete(&ids).await;
                Ok(format!("deleted {deleted} / {attempted} QSOs"))
            },
            move |result| Message::LogbookBulkFinished { generation, result },
        )
    }

    /// Link every QSO the last search matched — the whole result, not
    /// the page shown or the rows selected — to the chosen location.
    fn run_logbook_bulk_assign_location(&mut self) -> Task<Message> {
        let (Some(svc), Some(search), Some(target)) = (
            self.service.clone(),
            self.logbook_search.last_search.clone(),
            self.logbook_search.assign_target.clone(),
        ) else {
            return Task::none();
        };
        let generation = self.logbook_search.generation;
        Task::perform(
            async move {
                let report = svc
                    .bulk_assign_location_by_search(search, target.id)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(format!(
                    "assigned {} / {} QSOs to {}",
                    report.succeeded, report.matched, target.label
                ))
            },
            move |result| Message::LogbookBulkFinished { generation, result },
        )
    }

    /// Bulk mark-uploaded against the given service for every selected
    /// QSO. Same shape as the delete path.
    fn run_logbook_bulk_mark_uploaded(&mut self, service: String) -> Task<Message> {
        let Some(svc) = self.service.clone() else {
            return Task::none();
        };
        let ids: Vec<QsoId> = self.logbook_search.selected.iter().copied().collect();
        if ids.is_empty() {
            return Task::none();
        }
        let generation = self.logbook_search.generation;
        let attempted = ids.len();
        let now = Utc::now();
        Task::perform(
            async move {
                let marked = svc
                    .bulk_mark_uploaded(&ids, &service, now)
                    .await;
                Ok(format!(
                    "marked {marked} / {attempted} as uploaded to {service}"
                ))
            },
            move |result| Message::LogbookBulkFinished { generation, result },
        )
    }

    /// Converts the drawer's filter form into a `QsoSearch`. Empty text
    /// fields become `None` filters; the result-row cap is set high
    /// enough for typical inspection workflows but bounded so we never
    /// load 100k rows into memory.
    fn build_logbook_search(&self) -> QsoSearch {
        let state = &self.logbook_search;
        let call_prefix = if state.call_prefix.trim().is_empty() {
            None
        } else {
            Some(state.call_prefix.trim().to_string())
        };
        let exact_call = Callsign::parse(state.exact_call.trim()).ok();
        let mut search = QsoSearch {
            call_prefix,
            exact_call,
            band: state.band.0,
            mode: state.mode.0.clone(),
            station_location: state.location_filter.filter,
            limit: Some(500),
            ..Default::default()
        };
        state.lotw_filter.apply(&mut search);
        search
    }

    /// Refreshes the Pending QSOs list in the QSL view from
    /// `repo.list_pending_uploads`. Called when the operator presses
    /// Refresh, switches into QSL, or after a bulk action. Filter
    /// `None` falls back to LotW since that's the most common workflow
    /// (filtering across all services would require a separate query).
    fn run_qsl_pending_refresh(&mut self) -> Task<Message> {
        let Some(repo) = self.repo.clone() else {
            return Task::none();
        };
        let Some(svc) = self.qsl_view.service_filter.0 else {
            // "Any" — clear the list; per-service is the operator's
            // explicit choice and the union view is a future refinement.
            self.qsl_view.pending = Vec::new();
            return Task::none();
        };
        let service_key = svc.key().to_string();
        self.qsl_view.loading_pending = true;
        Task::perform(
            async move {
                repo.list_pending_uploads(&service_key, Some(500))
                    .await
                    .map_err(|e| e.to_string())
            },
            Message::QslPendingRefreshed,
        )
    }

    /// Persists the current panel arrangement.
    /// Writes the panel layout, theme and text size to `ui-layout.json`.
    /// The tab's panel set that `kind` belongs to.
    fn panels_with(&mut self, kind: PanelKind) -> &mut Panels {
        if self.qsl_panels.has(kind) {
            &mut self.qsl_panels
        } else if self.logbook_panels.has(kind) {
            &mut self.logbook_panels
        } else {
            &mut self.panels
        }
    }

    fn all_panels(&mut self) -> [&mut Panels; 3] {
        [&mut self.panels, &mut self.qsl_panels, &mut self.logbook_panels]
    }

    /// Asks the feed to switch to `path` (`None` for no filter). A file
    /// that cannot be used is reported and the filter in force stays.
    /// The switch itself lands as `SpotEvent::FilterChanged`.
    fn switch_spot_filter(&mut self, path: Option<std::path::PathBuf>) -> Task<Message> {
        let Some(control) = &self.filter_control else {
            return Task::none();
        };
        if let Err(e) = control.set_filter(path) {
            self.fail(format!("{e}. The spot filter was not changed"));
        }
        Task::none()
    }

    fn rescan_spot_filters(&mut self) {
        let configured = self.config.as_ref().and_then(|c| c.dxcluster.filter_dir.clone());
        self.spot_filters = super::spot_filter::choices(
            super::spot_filter::directory(configured.as_deref()).as_deref(),
            self.spot_filter.as_deref(),
        );
    }

    /// Things about the filter in force that will not do what its
    /// author meant, though it loads.
    fn spot_filter_cautions(&self) -> Vec<String> {
        let Some(path) = &self.spot_filter else {
            return Vec::new();
        };
        let mut cautions = Vec::new();
        // Continent, zone and entity rules need the country file;
        // without it an allow list hides every spot.
        if !self.cty_loaded && spot_feed::filter_uses_geography(path) {
            cautions.push(format!(
                "spot filter {} has continent, zone or entity rules, but there is no cty.dat: \
                 those rules cannot work (an allow list hides every spot)",
                path.display()
            ));
        }
        // A key dxfeed doesn't know is ignored silently, which looks
        // exactly like a filter that isn't working.
        for key in spot_feed::unknown_filter_keys(path) {
            cautions.push(format!("spot filter {}: unknown key \"{key}\" is ignored", path.display()));
        }
        for caution in &cautions {
            tracing::warn!("{caution}");
        }
        cautions
    }

    pub(super) fn save_panel_layout(&self) -> Task<Message> {
        // A theme under edit has no name to come back to.
        if self.theme_editor.is_some() {
            return Task::none();
        }
        let ui = SavedUi {
            panels: self.panels.to_saved(),
            qsl_panels: self.qsl_panels.to_saved(),
            logbook_panels: self.logbook_panels.to_saved(),
            font_scale: Some(self.font_scale),
            theme: Some(self.theme.to_string()),
            font_text: self.font_text.clone(),
            font_data: self.font_data.clone(),
            column_widths: self.columns.to_saved(),
            pota: Some(self.pota_on),
            spot_filter: Some(super::spot_filter::to_saved(self.spot_filter.as_deref())),
        };
        Task::perform(save_layout(ui), |()| Message::LayoutSaveCompleted)
    }

    /// Changes the entry form's mode. A signal report still at the old
    /// mode's default follows to the new mode's (59 on phone, 599 on CW,
    /// RTTY and PSK);
    /// one the operator has typed is left alone.
    fn set_mode(&mut self, mode: Mode) {
        let old = default_rst(self.mode.as_ref());
        let new = default_rst(Some(&mode));
        for report in [&mut self.rst_sent, &mut self.rst_rcvd] {
            if report == old {
                *report = new.into();
            }
        }
        self.mode = Some(mode);
    }

    fn set_font_scale(&mut self, scale: f32) -> Task<Message> {
        // Round to the step so repeated presses don't drift (0.1 is not
        // exact in binary).
        let scale = (scale * 10.0).round() / 10.0;
        self.font_scale = scale.clamp(theme::FONT_SCALE_MIN, theme::FONT_SCALE_MAX);
        self.save_panel_layout()
    }

    /// Schedules a debounced dupe-check for the current (call, band).
    /// Called from `CallChanged` and `BandChanged`. Clears any stale match
    /// immediately so the UI doesn't show "DUP B4" against an outdated key
    /// while the new check is in flight.
    fn schedule_dupe_check(&mut self) -> Task<Message> {
        self.dupe_match = None;
        self.dupe_check_gen = self.dupe_check_gen.wrapping_add(1);
        let generation = self.dupe_check_gen;
        let Some(svc) = self.service.clone() else {
            return Task::none();
        };
        let Ok(call) = Callsign::parse(self.call_input.trim()) else {
            // Operator hasn't typed a valid callsign yet; nothing to check.
            return Task::none();
        };
        Task::perform(
            async move {
                tokio::time::sleep(Duration::from_millis(250)).await;
                // Newest first, any band: the last time this station
                // was worked at all.
                let qsos = svc
                    .search_qsos(QsoSearch {
                        exact_call: Some(call),
                        limit: Some(1),
                        ..Default::default()
                    })
                    .await
                    .ok();
                let dupe = qsos.and_then(|q| q.into_iter().next()).map(|q| DupeMatch {
                    qso_begin: q.qso_begin,
                });
                (generation, dupe)
            },
            |(generation, dupe)| Message::DupeCheckFinished { generation, dupe },
        )
    }

    pub(super) fn refresh_task(&self) -> Task<Message> {
        let refreshed = match (self.repo.clone(), self.station_repo.clone(), self.service.clone()) {
            (Some(repo), Some(stations), Some(svc)) => {
                Task::perform(refresh(repo, stations, svc), Message::Refreshed)
            }
            _ => Task::none(),
        };
        // Syncs, imports, deletes and edits all end here, so once the
        // QSL tab has shown the confirmations list it is kept current
        // from here too. Until then it waits for the tab to be opened.
        if self.qsl_view.confirmations.is_some() {
            Task::batch([refreshed, self.confirmations_task()])
        } else {
            refreshed
        }
    }

    /// Loads the QSL tab's recent-confirmations list. Entity names are
    /// resolved here, once per load, not per row on every frame.
    fn confirmations_task(&self) -> Task<Message> {
        let Some(repo) = self.repo.clone() else {
            return Task::none();
        };
        let resolver = self.resolver.clone();
        Task::perform(
            async move {
                let confirmations = repo
                    .list_recent_confirmations(RECENT_CONFIRMATIONS_LIMIT)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(confirmation_rows(confirmations, resolver.as_deref()))
            },
            Message::ConfirmationsLoaded,
        )
    }

    fn submit_qso(&mut self) -> Task<Message> {
        let Some(svc) = self.service.clone() else {
            return Task::none();
        };
        let call = match Callsign::parse(&self.call_input) {
            Ok(c) => c,
            Err(e) => {
                self.notice(format!("invalid callsign: {e}"));
                return Task::none();
            }
        };
        // Rig fallback: if the operator didn't type a freq/mode, take the
        // active rig's snapshot. Operator-typed values still win.
        let rig_freq_hz: Option<i64> = self
            .active_rig_snapshot()
            .and_then(|s| s.freq_hz)
            .map(|v| v as i64);
        let rig_mode: Option<Mode> = self
            .active_rig_snapshot()
            .and_then(|s| s.mode.as_deref())
            .map(Mode::from_adif);
        let freq_hz = parse_mhz_to_hz(&self.freq_input).or(rig_freq_hz);
        let band = self
            .band
            .or_else(|| freq_hz.and_then(Band::from_freq_hz));
        let station_callsign = self
            .active_location
            .as_ref()
            .and_then(|loc| loc.station_callsign.clone())
            .or_else(|| {
                self.config
                    .as_ref()
                    .and_then(|c| station_call_from_config(&c.station))
            });
        let mode = self.mode.clone().or(rig_mode);
        let cmd = CreateQsoCommand {
            band,
            freq_hz,
            mode,
            rst_sent: option_from_str(&self.rst_sent),
            rst_rcvd: option_from_str(&self.rst_rcvd),
            station_callsign,
            station_location_id: self.active_location.as_ref().map(|l| l.id),
            ..CreateQsoCommand::minimal(call, Utc::now())
        };

        // Editing path: route through update_qso, preserving the original
        // qso_begin so we don't accidentally re-time the contact.
        if let Some(id) = self.editing_qso {
            // update_qso replaces the whole record, and the form only
            // edits a few fields. Start from the stored QSO so everything
            // else (imported name, contest exchange, station location, …)
            // survives the edit; the form's fields go on top.
            let mut edit_cmd = match self.qso_detail.as_ref().filter(|d| d.qso.id == id) {
                Some(detail) => CreateQsoCommand {
                    call: cmd.call,
                    band: cmd.band,
                    freq_hz: cmd.freq_hz,
                    mode: cmd.mode,
                    rst_sent: cmd.rst_sent,
                    rst_rcvd: cmd.rst_rcvd,
                    ..CreateQsoCommand::from_qso(&detail.qso)
                },
                None => cmd,
            };
            // A corrected call is a different station: drop the entity
            // details the old call had so the resolver derives new ones.
            if let Some(detail) = self.qso_detail.as_ref().filter(|d| d.qso.id == id) {
                if detail.qso.call != edit_cmd.call {
                    edit_cmd.dxcc_id = None;
                    edit_cmd.dxcc_prefix = None;
                    edit_cmd.wpx_prefix = None;
                    edit_cmd.continent = None;
                    edit_cmd.cq_zone = None;
                    edit_cmd.itu_zone = None;
                }
            }
            // For edits, keep original qso_begin from the form's bound
            // record. submit_qso doesn't currently surface that — we
            // approximate by reusing the loaded value via Utc::now() as
            // last resort, but UI loads qso_begin from get_qso when the
            // edit starts. Future improvement: editable timestamp.
            edit_cmd.qso_begin = self
                .recent
                .iter()
                .find(|q| q.id == id)
                .map(|q| q.qso_begin)
                .unwrap_or(edit_cmd.qso_begin);
            return Task::perform(
                async move { svc.update_qso(id, edit_cmd).await.map_err(|e| e.to_string()) },
                Message::QsoUpdated,
            );
        }

        Task::perform(create_qso(svc, cmd), Message::QsoCreated)
    }

    fn select_station_location(&mut self, id: StationLocationId) -> Task<Message> {
        let Some(loc) = self.station_locations.iter().find(|l| l.id == id).cloned() else {
            return Task::none();
        };
        self.active_location = Some(loc);
        Task::none()
    }

    /// Returns the active rig's handle if one is connected.
    pub(super) fn active_rig_handle(&self) -> Option<RigHandle> {
        self.rigs
            .get(self.active_rig)
            .and_then(|e| e.handle.clone())
    }

    /// Returns the active rig's most recent snapshot, if any.
    pub(super) fn active_rig_snapshot(&self) -> Option<&RigSnapshot> {
        self.rigs.get(self.active_rig).and_then(|e| e.snapshot.as_ref())
    }

    /// Push the form's freq + mode to the active rig. Operator-driven;
    /// we do nothing automatically. Conflict policy with WSJT-X / other
    /// apps: last writer wins. Slogger doesn't try to coordinate.
    fn send_to_rig(&mut self) -> Task<Message> {
        let Some(handle) = self.active_rig_handle() else {
            self.notice("active rig not connected");
            return Task::none();
        };
        let freq_hz = parse_mhz_to_hz(&self.freq_input).map(|v| v as u64);
        let mode_adif: Option<String> = self.mode.as_ref().map(|m| m.as_adif().to_string());
        if freq_hz.is_none() && mode_adif.is_none() {
            self.notice("nothing to send (set freq or mode in the form)");
            return Task::none();
        }
        Task::perform(
            async move {
                let mut parts: Vec<String> = Vec::new();
                if let Some(hz) = freq_hz {
                    handle
                        .set_frequency_hz(hz)
                        .await
                        .map_err(|e| format!("set freq: {e}"))?;
                    parts.push(format!("freq → {:.5} MHz", hz as f64 / 1_000_000.0));
                }
                if let Some(mode) = mode_adif {
                    match handle.set_mode_adif(&mode).await {
                        Ok(()) => parts.push(format!("mode → {mode}")),
                        Err(rig_control::CommandError::UnsupportedMode(m)) => {
                            parts.push(format!("mode {m} not mappable to rig — skipped"));
                        }
                        Err(e) => return Err(format!("set mode: {e}")),
                    }
                }
                Ok(parts.join(", "))
            },
            Message::SendToRigFinished,
        )
    }

    /// Keeps the entry form tracking the active rig. Called whenever the
    /// active rig reports a new snapshot; `previous` is the snapshot it
    /// replaced (None for the first report, or to force a full resync).
    ///
    /// Only what actually changed on the rig is copied, so values the
    /// operator set by hand survive until the rig itself moves:
    /// picking FT8 in the form sticks while tuning around, because the
    /// rig's own mode (USB) hasn't changed. Editing a logged QSO pauses
    /// following entirely — that form describes a past contact.
    fn follow_rig(&mut self, previous: Option<&RigSnapshot>) -> Task<Message> {
        if self.editing_qso.is_some() {
            return Task::none();
        }
        let Some(snap) = self.active_rig_snapshot().cloned() else {
            return Task::none();
        };
        let mut band_changed = false;
        if let Some(hz) = snap.freq_hz
            && previous.and_then(|p| p.freq_hz) != Some(hz)
        {
            self.freq_input = format!("{:.5}", hz as f64 / 1_000_000.0);
            if let Some(band) = Band::from_freq_hz(hz as i64)
                && self.band != Some(band)
            {
                self.band = Some(band);
                band_changed = true;
            }
        }
        if let Some(mode_str) = snap.mode.as_deref()
            && previous.and_then(|p| p.mode.as_deref()) != Some(mode_str)
        {
            // A rig mode with no logbook equivalent would blank the picker;
            // leave the operator's choice alone instead.
            let mode = Mode::from_adif(mode_str);
            if !matches!(mode, Mode::Other(_)) {
                self.set_mode(mode);
            }
        }
        if band_changed {
            // Dupe status is per band.
            self.schedule_dupe_check()
        } else {
            Task::none()
        }
    }

    /// Copy the active rig's state into the entry form. Doesn't touch
    /// `call_input` (that's the operator's working call) or RST fields.
    fn use_rig_now(&mut self) -> Task<Message> {
        let Some(snap) = self.active_rig_snapshot() else {
            self.notice("active rig has no snapshot yet");
            return Task::none();
        };
        let snap = snap.clone();
        if let Some(hz) = snap.freq_hz {
            self.freq_input = format!("{:.5}", hz as f64 / 1_000_000.0);
            if let Some(b) = Band::from_freq_hz(hz as i64) {
                self.band = Some(b);
            }
        }
        if let Some(mode_str) = snap.mode.as_deref() {
            self.set_mode(Mode::from_adif(mode_str));
        }
        Task::none()
    }

    /// Apply a clicked spot to the entry form: copy the call, freq, mode,
    /// and derive the band. Operator can edit before pressing Log.
    /// When a rig is connected, ALSO send freq/mode to the rig — this is
    /// the "click and the radio tunes" UX that DXLab popularized.
    fn apply_spot(&mut self, spot: Spot) -> Task<Message> {
        // Guard: if the operator is editing an existing QSO, don't
        // silently overwrite their form. They likely meant to cancel the
        // edit first — show a hint and skip rather than wreck the edit.
        if self.editing_qso.is_some() {
            self.notice(format!(
                "spot {} ignored — finish or cancel the QSO edit first",
                spot.call
            ));
            return Task::none();
        }
        self.call_input = spot.call.clone();
        let freq_hz_u64 = spot.freq_hz;
        let freq_i64 = freq_hz_u64 as i64;
        self.freq_input = format!("{:.5}", freq_i64 as f64 / 1_000_000.0);
        if let Some(b) = Band::from_freq_hz(freq_i64) {
            self.band = Some(b);
        }
        if let Some(mode_str) = spot.mode.as_deref() {
            self.set_mode(Mode::from_adif(mode_str));
        }

        // If the active rig is connected, push freq + mode immediately.
        // Failure is non-fatal — we already updated the form, so the
        // operator can still log the QSO; the rig just won't be tuned.
        if let Some(handle) = self.active_rig_handle() {
            let mode_adif = spot.mode.clone();
            return Task::perform(
                async move {
                    let mut parts: Vec<String> = Vec::new();
                    if let Err(e) = handle.set_frequency_hz(freq_hz_u64).await {
                        return Err(format!("rig set freq: {e}"));
                    }
                    parts.push(format!("freq → {:.5} MHz", freq_hz_u64 as f64 / 1_000_000.0));
                    if let Some(m) = mode_adif {
                        match handle.set_mode_adif(&m).await {
                            Ok(()) => parts.push(format!("mode → {m}")),
                            Err(rig_control::CommandError::UnsupportedMode(_)) => {
                                // Spot lacked a rig-mappable mode — fine,
                                // operator can adjust by hand.
                            }
                            Err(e) => return Err(format!("rig set mode: {e}")),
                        }
                    }
                    Ok(parts.join(", "))
                },
                Message::SendToRigFinished,
            );
        }
        Task::none()
    }

    /// Opens the station editor on `location` (or a blank one). TQSL's
    /// location list is re-read on every open — it's a small local file —
    /// so locations just added in TQSL show up without a restart.
    fn open_station_editor(&mut self, location: Option<StationLocation>) -> Task<Message> {
        let path = self
            .config
            .as_ref()
            .and_then(|c| c.lotw.tqsl_station_data.clone());
        let tqsl = TqslStationData::load(path.as_deref());
        self.modal = Some(Modal::StationEditor(StationEditor::new(location, tqsl)));
        iced::widget::operation::focus(iced::widget::Id::new(station::NAME_INPUT_ID))
    }

    fn station_editor_update(&mut self, msg: StationEditorMsg) -> Task<Message> {
        let Some(Modal::StationEditor(editor)) = &mut self.modal else {
            return Task::none();
        };
        if !matches!(msg, StationEditorMsg::Save) {
            editor.update(msg);
            return Task::none();
        }
        if editor.saving {
            return Task::none();
        }
        let loc = match editor.form.to_location(editor.editing.as_ref(), Utc::now()) {
            Ok(loc) => loc,
            Err(e) => {
                editor.error = Some(e);
                return Task::none();
            }
        };
        let Some(repo) = self.station_repo.clone() else {
            editor.error = Some("the database isn't open yet".into());
            return Task::none();
        };
        editor.error = None;
        editor.saving = true;
        let is_new = editor.editing.is_none();
        Task::perform(save_location(repo, loc, is_new), Message::StationSaved)
    }

    fn start_services_update(&mut self) -> Task<Message> {
        let (Some(repo), Some(station_repo)) = (self.repo.clone(), self.station_repo.clone())
        else {
            return Task::none();
        };
        let Some(cfg) = self.config.clone() else {
            self.notice("config not loaded");
            return Task::none();
        };
        let lotw_configured = super::lotw_upload::upload_configured(&self.station_locations)
            || cfg.lotw.is_configured_for_fetch();
        let eqsl_configured = cfg.eqsl.is_configured();
        let clublog_configured = cfg.clublog.is_configured();
        let qrz_configured = cfg.qrz.is_configured();
        let hrdlog_configured = cfg.hrdlog.is_configured();
        if !lotw_configured
            && !eqsl_configured
            && !clublog_configured
            && !qrz_configured
            && !hrdlog_configured
        {
            self.notice(
                "no service configured (set a TQSL location on a station location for LoTW, \
                 or configure [lotw], [eqsl], [clublog], [qrz] or [hrdlog] in config.toml)",
            );
            return Task::none();
        }
        if self.syncing {
            return Task::none();
        }
        self.syncing = true;
        self.say("updating services…");
        Task::perform(
            run_services_update(repo, station_repo, cfg),
            Message::ServicesUpdateFinished,
        )
    }

    /// LoTW sync from the beginning, ignoring the stored watermarks: for
    /// when the log and LoTW have drifted apart (a restored database, QSOs
    /// edited after upload). Uploads and other services aren't touched.
    fn start_lotw_full_resync(&mut self) -> Task<Message> {
        let Some(repo) = self.repo.clone() else {
            return Task::none();
        };
        let Some(cfg) = self.config.clone() else {
            self.notice("config not loaded");
            return Task::none();
        };
        if !cfg.lotw.is_configured_for_fetch() {
            self.notice("LoTW sync needs [lotw] username and password in config.toml");
            return Task::none();
        }
        if self.syncing {
            return Task::none();
        }
        self.syncing = true;
        self.say("LoTW full resync: reading everything LoTW holds…");
        Task::perform(
            async move { run_lotw_sync(repo, &cfg.lotw, true).await },
            Message::LotwFullResyncFinished,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::types::RigEntry;

    fn snapshot(freq_hz: u64, mode: &str) -> RigSnapshot {
        RigSnapshot {
            vendor: "icom".into(),
            model: "IC-7300".into(),
            freq_hz: Some(freq_hz),
            mode: Some(mode.into()),
            at: Utc::now(),
        }
    }

    fn app_with_rig() -> App {
        let (mut app, _) = App::init();
        app.rigs.push(RigEntry {
            label: "Main".into(),
            config: Default::default(),
            handle: None,
            snapshot: None,
            status: String::new(),
        });
        app
    }

    fn report(app: &mut App, freq_hz: u64, mode: &str) {
        let _ = app.update(Message::RigSnapshot(crate::app::types::TaggedRigSnapshot {
            rig_index: 0,
            snapshot: snapshot(freq_hz, mode),
        }));
    }

    #[test]
    fn keyer_messages_fill_in_from_the_entry_form() {
        let (mut app, _) = App::init();
        let report = KeyerMacro::new("Report", "{CALL} UR {RST}");
        assert_eq!(app.expand_macro(&report), Err("{CALL}"));
        let _ = app.update(Message::CallChanged("ja1nut".into()));
        app.rst_sent = "599".into();
        assert_eq!(app.expand_macro(&report).unwrap(), "JA1NUT UR 5NN");
    }

    #[test]
    fn unsent_keyer_text_is_kept_when_no_keyer_is_connected() {
        let (mut app, _) = App::init();
        let _ = app.update(Message::KeyerTextChanged("qrl?".into()));
        let _ = app.update(Message::KeyerTextSubmitted);
        assert_eq!(app.keyer_text, "QRL?");
        assert_eq!(app.status.as_ref().map(|s| s.text.as_str()), Some("keyer not connected"));
    }

    #[test]
    fn form_follows_rig_frequency_band_and_mode() {
        let mut app = app_with_rig();
        report(&mut app, 7_005_000, "CW");
        assert_eq!(app.freq_input, "7.00500");
        assert_eq!(app.band, Some(Band::M40));
        assert_eq!(app.mode, Some(Mode::CW));
    }

    #[test]
    fn untouched_signal_reports_follow_the_mode() {
        let mut app = app_with_rig();
        assert_eq!((app.rst_sent.as_str(), app.rst_rcvd.as_str()), ("59", "59"));
        let _ = app.update(Message::ModeChanged(Mode::CW));
        assert_eq!((app.rst_sent.as_str(), app.rst_rcvd.as_str()), ("599", "599"));
        // A report the operator typed stays; the other still follows.
        app.rst_rcvd = "579".into();
        report(&mut app, 14_250_000, "USB");
        assert_eq!(app.mode, Some(Mode::SSB));
        assert_eq!((app.rst_sent.as_str(), app.rst_rcvd.as_str()), ("59", "579"));
        report(&mut app, 14_030_000, "CW");
        assert_eq!((app.rst_sent.as_str(), app.rst_rcvd.as_str()), ("599", "579"));
        // RTTY and PSK take 599 too; FT8 does not.
        for (mode, sent) in [(Mode::SSB, "59"), (Mode::RTTY, "599"), (Mode::FT8, "59"), (Mode::PSK, "599")] {
            let _ = app.update(Message::ModeChanged(mode));
            assert_eq!(app.rst_sent, sent);
        }
    }

    #[test]
    fn hand_picked_mode_survives_tuning_until_rig_mode_changes() {
        let mut app = app_with_rig();
        report(&mut app, 14_074_000, "USB");
        app.mode = Some(Mode::FT8);
        report(&mut app, 14_076_000, "USB");
        assert_eq!(app.freq_input, "14.07600");
        assert_eq!(app.mode, Some(Mode::FT8));
        report(&mut app, 14_030_000, "CW");
        assert_eq!(app.mode, Some(Mode::CW));
    }

    #[test]
    fn form_does_not_follow_rig_while_editing_a_qso() {
        let mut app = app_with_rig();
        report(&mut app, 14_074_000, "USB");
        app.editing_qso = Some(QsoId::new());
        report(&mut app, 7_005_000, "CW");
        assert_eq!(app.freq_input, "14.07400");
        assert_eq!(app.band, Some(Band::M20));
    }

    #[test]
    fn ending_an_edit_restores_the_form_as_it_was() {
        let (mut app, _) = App::init();
        app.call_input = "K1ABC".into();
        app.freq_input = "14.02500".into();
        app.rst_sent = "579".into();
        app.entry_draft = Some(EntryDraft {
            call_input: app.call_input.clone(),
            band: app.band,
            mode: app.mode.clone(),
            freq_input: app.freq_input.clone(),
            rst_sent: app.rst_sent.clone(),
            rst_rcvd: app.rst_rcvd.clone(),
        });
        app.editing_qso = Some(QsoId::new());
        // The edit loads an old QSO over the form.
        app.call_input = "DL1XYZ".into();
        app.freq_input = "7.01000".into();
        app.rst_sent = "599".into();

        let _ = app.end_edit();

        assert!(app.editing_qso.is_none());
        assert!(app.entry_draft.is_none());
        assert_eq!(app.call_input, "K1ABC");
        assert_eq!(app.freq_input, "14.02500");
        assert_eq!(app.rst_sent, "579");
    }

    #[test]
    fn dragging_a_divider_resizes_its_column_and_a_double_click_resets_it() {
        use super::super::columns::Col;
        let (mut app, _) = App::init();
        let before = app.columns.get(Col::SpotCall);
        let _ = app.update(Message::ColumnDragStarted(Col::SpotCall));
        let _ = app.update(Message::ColumnDragMoved(400.0));
        let _ = app.update(Message::ColumnDragMoved(430.0));
        assert_eq!(app.columns.get(Col::SpotCall), before + 30.0);
        let _ = app.update(Message::ColumnDragEnded);
        assert!(app.column_drag.is_none());
        // With no drag under way, pointer movement changes nothing.
        let _ = app.update(Message::ColumnDragMoved(900.0));
        assert_eq!(app.columns.get(Col::SpotCall), before + 30.0);
        let _ = app.update(Message::ColumnReset(Col::SpotCall));
        assert_eq!(app.columns.get(Col::SpotCall), before);
    }

    /// What the app is told when the CALL box is clicked and typed in,
    /// then the keyer's text box is clicked, typed in, and Enter pressed,
    /// with `front` the panel on top.
    fn typing_in_the_keyer_box(front: PanelKind) -> Vec<String> {
        use iced::keyboard::key::Named;
        use iced_test::simulator::click;
        let mut app = super::super::preview::sample_app();
        if !app.panels.is_open(PanelKind::Keyer) {
            app.panels.toggle(PanelKind::Keyer);
        }
        app.panels.raise(front);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(1240.0, 800.0),
            app.view(),
        );
        // The CALL box, then the keyer's text box, in the default layout.
        ui.point_at(iced::Point::new(858.0, 80.0));
        ui.simulate(click());
        ui.typewrite("K1");
        ui.point_at(iced::Point::new(988.0, 308.0));
        ui.simulate(click());
        ui.typewrite("TU");
        ui.tap_key(Named::Enter);
        ui.into_messages().map(|m| format!("{m:?}")).collect()
    }

    /// Enter in the keyer's text box sends CW. It must not also reach the
    /// entry form, whichever of the two panels is on top.
    #[test]
    fn enter_in_the_keyer_box_sends_and_does_not_log() {
        for front in [PanelKind::Entry, PanelKind::Keyer] {
            let told = typing_in_the_keyer_box(front);
            assert!(told.contains(&"CallChanged(\"JA1NUTK1\")".to_string()), "{front:?}: {told:?}");
            assert!(told.contains(&"KeyerTextChanged(\"TU\")".to_string()), "{front:?}: {told:?}");
            assert!(told.contains(&"KeyerTextSubmitted".to_string()), "{front:?}: {told:?}");
            assert!(!told.contains(&"LogPressed".to_string()), "{front:?}: {told:?}");
        }
    }

    #[test]
    fn leaving_the_tab_abandons_an_edit() {
        let (mut app, _) = App::init();
        app.current_view = super::super::views::ViewKind::Logbook;
        app.call_input = "K1ABC".into();
        app.entry_draft = Some(EntryDraft {
            call_input: app.call_input.clone(),
            band: app.band,
            mode: app.mode.clone(),
            freq_input: app.freq_input.clone(),
            rst_sent: app.rst_sent.clone(),
            rst_rcvd: app.rst_rcvd.clone(),
        });
        app.editing_qso = Some(QsoId::new());
        app.call_input = "DL1XYZ".into();

        let _ = app.update(Message::ViewChanged(super::super::views::ViewKind::Operating));

        assert!(app.editing_qso.is_none());
        assert_eq!(app.call_input, "K1ABC");
    }

    #[test]
    fn escape_closes_an_open_modal_and_nothing_else() {
        let (mut app, _) = App::init();
        app.call_input = "K1ABC".into();
        app.modal = Some(crate::app::modals::Modal::ThemePicker);

        let _ = app.update(Message::EscapePressed);
        assert!(app.modal.is_none());
        assert_eq!(app.call_input, "K1ABC", "the form under the modal is untouched");
    }

    fn open_editor(app: &App) -> &StationEditor {
        match &app.modal {
            Some(Modal::StationEditor(editor)) => editor,
            other => panic!("expected the station editor, got {other:?}"),
        }
    }

    #[test]
    fn station_editor_shows_errors_in_the_modal_and_esc_discards_it() {
        use crate::app::modals::station::Field;
        let (mut app, _) = App::init();
        let _ = app.update(Message::NewStationPressed);
        let _ = app.update(Message::StationEditor(StationEditorMsg::Changed(
            Field::StationCall,
            "W1 ABC".into(),
        )));
        let _ = app.update(Message::StationEditor(StationEditorMsg::Save));
        let editor = open_editor(&app);
        assert!(editor.error.as_deref().unwrap().contains("Name"));
        assert!(!editor.saving);
        assert_eq!(editor.form.station_call, "W1 ABC", "typing reaches the modal's fields");

        let _ = app.update(Message::EscapePressed);
        assert!(app.modal.is_none());
        assert!(app.station_locations.is_empty());
    }

    #[test]
    fn a_saved_station_replaces_its_old_copy_and_becomes_active() {
        let (mut app, _) = App::init();
        let now = Utc::now();
        let old = StationLocation {
            id: StationLocationId::new(),
            name: "Home".into(),
            station_callsign: None,
            owner_callsign: None,
            city: None,
            county: None,
            state: None,
            country: None,
            grid: None,
            latitude: None,
            longitude: None,
            cq_zone: None,
            itu_zone: None,
            iota: None,
            lotw_station_location: None,
            eqsl_account: None,
            created_at: now,
            updated_at: now,
        };
        app.station_locations = vec![old.clone()];
        let _ = app.update(Message::EditStationPressed);
        assert!(open_editor(&app).editing.is_none(), "no active location: nothing to edit");
        app.active_location = Some(old.clone());
        let _ = app.update(Message::EditStationPressed);
        assert_eq!(open_editor(&app).editing.as_ref().map(|l| l.id), Some(old.id));

        let saved = StationLocation {
            lotw_station_location: Some("Home QTH".into()),
            ..old.clone()
        };
        let _ = app.update(Message::StationSaved(Ok(saved)));
        assert!(app.modal.is_none());
        assert_eq!(app.station_locations.len(), 1);
        assert_eq!(app.station_locations[0].lotw_station_location.as_deref(), Some("Home QTH"));
        assert_eq!(
            app.active_location.as_ref().unwrap().lotw_station_location.as_deref(),
            Some("Home QTH")
        );
    }

    #[test]
    fn a_modal_blocks_keyboard_shortcuts_for_the_ui_underneath() {
        let (mut app, _) = App::init();
        app.modal = Some(crate::app::modals::Modal::ThemePicker);

        let _ = app.update(Message::ViewChanged(super::super::views::ViewKind::Logbook));
        assert_eq!(app.current_view, super::super::views::ViewKind::Operating);
        assert!(app.modal.is_some());
    }

    #[test]
    fn clicking_a_confirmation_opens_the_logbook_tab() {
        let (mut app, _) = App::init();
        app.current_view = super::super::views::ViewKind::Qsl;
        let _ = app.update(Message::ConfirmationClicked(QsoId::new()));
        assert_eq!(app.current_view, super::super::views::ViewKind::Logbook);
    }

    #[test]
    fn a_failed_confirmations_reload_keeps_the_list_shown() {
        let (mut app, _) = App::init();
        let _ = app.update(Message::ConfirmationsLoaded(Ok(vec![])));
        assert_eq!(app.qsl_view.confirmations, Some(vec![]));
        let _ = app.update(Message::ConfirmationsLoaded(Err("disk on fire".into())));
        assert_eq!(app.qsl_view.confirmations, Some(vec![]));
        assert_eq!(app.qsl_view.confirmations_error.as_deref(), Some("disk on fire"));
        let _ = app.update(Message::ConfirmationsLoaded(Ok(vec![])));
        assert!(app.qsl_view.confirmations_error.is_none());
    }
}
