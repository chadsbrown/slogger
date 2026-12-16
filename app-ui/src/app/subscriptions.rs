use std::sync::{Mutex, OnceLock};

use iced::Subscription;
use condx_feed::CondXSnapshot;
use iced::futures::SinkExt;
use keyer_control::KeyerSnapshot;
use pota_feed::PotaSpot;
use so2r_control::So2rSnapshot;
use spot_feed::SpotEvent;
use tokio::sync::mpsc;
use wsjtx_bridge::WsjtxMessage;

use super::message::Message;
use super::state::App;
use super::types::TaggedRigSnapshot;
use super::views::ViewKind;

/// Receiver-stash for the spot feed. iced 0.14's `Subscription::run`
/// takes a `fn` pointer, so the streaming closure can't capture state —
/// it has to fetch the receiver from a static. Set by `boot_app` when the
/// `[dxcluster]` config is present; consumed once by `spot_events_stream`
/// on the first subscription tick.
pub(super) static SPOT_RX: OnceLock<Mutex<Option<mpsc::Receiver<SpotEvent>>>> = OnceLock::new();

/// POTA activator spots: each item is the whole current list.
pub(super) static POTA_RX: OnceLock<Mutex<Option<mpsc::Receiver<Vec<PotaSpot>>>>> =
    OnceLock::new();

/// Same pattern as `SPOT_RX` but for the WSJT-X bridge.
pub(super) static WSJTX_RX: OnceLock<Mutex<Option<mpsc::Receiver<WsjtxMessage>>>> =
    OnceLock::new();

/// Unified snapshot channel for all rigs. Each rig's per-rig forwarder
/// task wraps its `RigSnapshot` with its index and pushes here.
pub(super) static RIG_RX: OnceLock<Mutex<Option<mpsc::Receiver<TaggedRigSnapshot>>>> =
    OnceLock::new();

/// And for the keyer snapshot stream.
pub(super) static KEYER_RX: OnceLock<Mutex<Option<mpsc::Receiver<KeyerSnapshot>>>> =
    OnceLock::new();

/// And for the SO2R switch snapshot stream.
pub(super) static SO2R_RX: OnceLock<Mutex<Option<mpsc::Receiver<So2rSnapshot>>>> =
    OnceLock::new();

/// And for the CondX solar/propagation snapshots.
pub(super) static CONDX_RX: OnceLock<Mutex<Option<mpsc::Receiver<CondXSnapshot>>>> =
    OnceLock::new();

impl App {
    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = Vec::with_capacity(8);
        subs.push(iced::event::listen_with(key_event));
        subs.push(iced::time::every(std::time::Duration::from_secs(1)).map(|_| Message::Tick));
        // Pointer tracking is only subscribed while a panel is being
        // dragged, so idle mouse movement costs nothing.
        if self.panels.is_dragging()
            || self.qsl_panels.is_dragging()
            || self.logbook_panels.is_dragging()
        {
            subs.push(iced::event::listen_with(panel_drag_event));
        }
        // Likewise while a table column is being dragged.
        if self.column_drag.is_some() {
            subs.push(iced::event::listen_with(column_drag_event));
        }
        if self.spots_active {
            subs.push(Subscription::run(spot_events_stream).map(Message::SpotEvent));
        }
        if self.wsjtx_active {
            subs.push(Subscription::run(wsjtx_events_stream).map(Message::WsjtxMessage));
        }
        if !self.rigs.is_empty() {
            subs.push(Subscription::run(rig_events_stream).map(Message::RigSnapshot));
        }
        if self.keyer_active {
            subs.push(Subscription::run(keyer_events_stream).map(Message::KeyerSnapshot));
        }
        if self.so2r_active {
            subs.push(Subscription::run(so2r_events_stream).map(Message::So2rSnapshotMsg));
        }
        if self.condx_active {
            subs.push(Subscription::run(condx_events_stream).map(Message::CondXSnapshot));
        }
        // Subscribed whenever the poller exists; it is silent while off.
        if self.pota_control.is_some() {
            subs.push(Subscription::run(pota_events_stream).map(Message::PotaSpots));
        }
        Subscription::batch(subs)
    }
}

/// Global keyboard layer. Runs for every key press whether or not a widget
/// captured it, so the shortcuts work while a text field has focus.
fn key_event(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    use iced::keyboard::key::Named;
    use iced::keyboard::{Event, Key};

    let iced::Event::Keyboard(Event::KeyPressed { key, modifiers, .. }) = event else {
        return None;
    };
    match key.as_ref() {
        Key::Named(Named::Escape) => Some(Message::EscapePressed),
        Key::Named(Named::Tab) if modifiers.shift() => Some(Message::FocusPrevious),
        Key::Named(Named::Tab) => Some(Message::FocusNext),
        Key::Named(named) if function_key_number(named).is_some() => {
            function_key_number(named).map(Message::FunctionKey)
        }
        Key::Character(c) if modifiers.control() => match c {
            "+" | "=" => Some(Message::FontScaleUp),
            "-" | "_" => Some(Message::FontScaleDown),
            "0" => Some(Message::FontScaleReset),
            _ => ViewKind::ALL
                .iter()
                .find(|v| v.shortcut_digit() == c)
                .map(|v| Message::ViewChanged(*v)),
        },
        _ => None,
    }
}

/// Follows the pointer for a panel move/resize. Listens at the window
/// level (not on the panel) so the drag keeps tracking when the pointer
/// outruns the panel or leaves the canvas, and always sees the release.
fn panel_drag_event(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    use iced::mouse::{Button, Event};
    match event {
        iced::Event::Mouse(Event::CursorMoved { position }) => {
            Some(Message::PanelPointerMoved(position))
        }
        iced::Event::Mouse(Event::ButtonReleased(Button::Left) | Event::CursorLeft) => {
            Some(Message::PanelPointerReleased)
        }
        _ => None,
    }
}

fn column_drag_event(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    use iced::mouse::{Button, Event};
    match event {
        iced::Event::Mouse(Event::CursorMoved { position }) => {
            Some(Message::ColumnDragMoved(position.x))
        }
        iced::Event::Mouse(Event::ButtonReleased(Button::Left) | Event::CursorLeft) => {
            Some(Message::ColumnDragEnded)
        }
        _ => None,
    }
}

fn function_key_number(key: iced::keyboard::key::Named) -> Option<u8> {
    use iced::keyboard::key::Named;
    const KEYS: [Named; 12] = [
        Named::F1,
        Named::F2,
        Named::F3,
        Named::F4,
        Named::F5,
        Named::F6,
        Named::F7,
        Named::F8,
        Named::F9,
        Named::F10,
        Named::F11,
        Named::F12,
    ];
    KEYS.iter().position(|k| *k == key).map(|i| i as u8 + 1)
}

fn spot_events_stream() -> impl iced::futures::Stream<Item = SpotEvent> {
    iced::stream::channel(64, async |mut output| {
        let Some(slot) = SPOT_RX.get() else {
            tracing::warn!("SPOT_RX not initialized; spot subscription idle");
            std::future::pending::<()>().await;
            return;
        };
        let Some(mut rx) = slot.lock().ok().and_then(|mut g| g.take()) else {
            tracing::warn!("SPOT_RX already taken; spot subscription idle");
            std::future::pending::<()>().await;
            return;
        };
        while let Some(ev) = rx.recv().await {
            if output.send(ev).await.is_err() {
                break;
            }
        }
    })
}

fn wsjtx_events_stream() -> impl iced::futures::Stream<Item = WsjtxMessage> {
    iced::stream::channel(64, async |mut output| {
        let Some(slot) = WSJTX_RX.get() else {
            std::future::pending::<()>().await;
            return;
        };
        let Some(mut rx) = slot.lock().ok().and_then(|mut g| g.take()) else {
            std::future::pending::<()>().await;
            return;
        };
        while let Some(ev) = rx.recv().await {
            if output.send(ev).await.is_err() {
                break;
            }
        }
    })
}

fn so2r_events_stream() -> impl iced::futures::Stream<Item = So2rSnapshot> {
    iced::stream::channel(16, async |mut output| {
        let Some(slot) = SO2R_RX.get() else {
            std::future::pending::<()>().await;
            return;
        };
        let Some(mut rx) = slot.lock().ok().and_then(|mut g| g.take()) else {
            std::future::pending::<()>().await;
            return;
        };
        while let Some(s) = rx.recv().await {
            if output.send(s).await.is_err() {
                break;
            }
        }
    })
}

fn pota_events_stream() -> impl iced::futures::Stream<Item = Vec<PotaSpot>> {
    iced::stream::channel(4, async |mut output| {
        let Some(slot) = POTA_RX.get() else {
            std::future::pending::<()>().await;
            return;
        };
        let Some(mut rx) = slot.lock().ok().and_then(|mut g| g.take()) else {
            std::future::pending::<()>().await;
            return;
        };
        while let Some(spots) = rx.recv().await {
            if output.send(spots).await.is_err() {
                break;
            }
        }
    })
}

fn condx_events_stream() -> impl iced::futures::Stream<Item = CondXSnapshot> {
    iced::stream::channel(4, async |mut output| {
        let Some(slot) = CONDX_RX.get() else {
            std::future::pending::<()>().await;
            return;
        };
        let Some(mut rx) = slot.lock().ok().and_then(|mut g| g.take()) else {
            std::future::pending::<()>().await;
            return;
        };
        while let Some(s) = rx.recv().await {
            if output.send(s).await.is_err() {
                break;
            }
        }
    })
}

fn keyer_events_stream() -> impl iced::futures::Stream<Item = KeyerSnapshot> {
    iced::stream::channel(16, async |mut output| {
        let Some(slot) = KEYER_RX.get() else {
            std::future::pending::<()>().await;
            return;
        };
        let Some(mut rx) = slot.lock().ok().and_then(|mut g| g.take()) else {
            std::future::pending::<()>().await;
            return;
        };
        while let Some(s) = rx.recv().await {
            if output.send(s).await.is_err() {
                break;
            }
        }
    })
}

fn rig_events_stream() -> impl iced::futures::Stream<Item = TaggedRigSnapshot> {
    iced::stream::channel(64, async |mut output| {
        let Some(slot) = RIG_RX.get() else {
            std::future::pending::<()>().await;
            return;
        };
        let Some(mut rx) = slot.lock().ok().and_then(|mut g| g.take()) else {
            std::future::pending::<()>().await;
            return;
        };
        while let Some(s) = rx.recv().await {
            if output.send(s).await.is_err() {
                break;
            }
        }
    })
}
