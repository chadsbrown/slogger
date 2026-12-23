//! CW keyer wrapper around `winkey`. Mirrors the rig-control pattern:
//! initial-connect synchronous, then auto-reconnect with exponential
//! backoff on disconnect; `KeyerHandle` survives reconnects via a
//! shared RwLock; commands during a disconnect window return a clean
//! "keyer not connected" error.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use thiserror::Error;
use tokio::sync::mpsc;

use winkey::{Keyer, KeyerEvent, WinKeyerBuilder};

#[derive(Debug, Clone)]
pub struct KeyerConfig {
    /// Serial device path (e.g. `/dev/ttyUSB1`).
    pub serial_port: String,
    /// Initial CW speed in WPM. Operators usually set this once at boot
    /// and adjust mid-QSO via the speed pot or set_wpm. Default 25.
    pub initial_wpm: u8,
    /// Whether the WinKeyer makes its own sidetone.
    pub sidetone: bool,
}

#[derive(Debug, Clone)]
pub struct KeyerSnapshot {
    pub wpm: u8,
    /// True while the keyer is actively transmitting (between busy=true
    /// and busy=false StatusChanged events).
    pub keying: bool,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Error)]
pub enum ConnectError {
    #[error("winkey build error: {0}")]
    Build(String),
}

#[derive(Debug, Error)]
pub enum CommandError {
    #[error("keyer command failed: {0}")]
    Command(String),
}

/// Cheap-to-clone handle. The inner `Arc<dyn Keyer>` is held under an
/// async RwLock so the auto-reconnect task can swap it on the fly.
#[derive(Clone)]
pub struct KeyerHandle {
    inner: Arc<tokio::sync::RwLock<Option<Arc<dyn Keyer + Send + Sync>>>>,
    /// The state last reported to the UI. Shared with the event task so a
    /// speed set from here is the speed its later snapshots carry.
    snapshot: Arc<tokio::sync::Mutex<KeyerSnapshot>>,
}

impl std::fmt::Debug for KeyerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyerHandle").finish_non_exhaustive()
    }
}

impl KeyerHandle {
    pub async fn is_connected(&self) -> bool {
        self.inner.read().await.is_some()
    }

    /// Queue CW for transmission. Blocks if the keyer's XOFF flow control
    /// is asserted. For long messages, prefer breaking into chunks so the
    /// operator can abort cleanly.
    pub async fn send_message(&self, text: &str) -> Result<(), CommandError> {
        let k = self.current().await?;
        k.send_message(text)
            .await
            .map_err(|e| CommandError::Command(format!("{e:?}")))
    }

    /// Immediately stop sending and clear the buffer.
    pub async fn abort(&self) -> Result<(), CommandError> {
        let k = self.current().await?;
        k.abort()
            .await
            .map_err(|e| CommandError::Command(format!("{e:?}")))
    }

    pub async fn set_wpm(&self, wpm: u8) -> Result<(), CommandError> {
        let k = self.current().await?;
        k.set_speed(wpm)
            .await
            .map_err(|e| CommandError::Command(format!("{e:?}")))?;
        // The keyer reports only its pot, never a speed the host set, so
        // record it here: otherwise the next status event would carry the
        // old speed back to the UI.
        self.snapshot.lock().await.wpm = wpm;
        Ok(())
    }

    /// Hold the key down (test transmit, antenna tuning, etc.). Caller
    /// must turn it off explicitly with `set_tune(false)`.
    pub async fn set_tune(&self, on: bool) -> Result<(), CommandError> {
        let k = self.current().await?;
        k.set_tune(on)
            .await
            .map_err(|e| CommandError::Command(format!("{e:?}")))
    }

    async fn current(&self) -> Result<Arc<dyn Keyer + Send + Sync>, CommandError> {
        let g = self.inner.read().await;
        g.as_ref()
            .map(Arc::clone)
            .ok_or_else(|| CommandError::Command("keyer not connected".into()))
    }
}

const SNAPSHOT_DEPTH: usize = 16;

pub async fn connect(
    cfg: &KeyerConfig,
) -> Result<(mpsc::Receiver<KeyerSnapshot>, KeyerHandle), ConnectError> {
    let initial = build_keyer(cfg).await?;
    Ok(serve(cfg, initial).await)
}

/// Reports `initial`'s state and events, reconnecting from `cfg` if it
/// drops.
async fn serve(
    cfg: &KeyerConfig,
    initial: Arc<dyn Keyer + Send + Sync>,
) -> (mpsc::Receiver<KeyerSnapshot>, KeyerHandle) {
    let initial_wpm = cfg.initial_wpm.max(5).min(50);

    let handle_inner: Arc<tokio::sync::RwLock<Option<Arc<dyn Keyer + Send + Sync>>>> =
        Arc::new(tokio::sync::RwLock::new(Some(initial.clone())));

    let (tx, rx) = mpsc::channel::<KeyerSnapshot>(SNAPSHOT_DEPTH);
    let snapshot = Arc::new(tokio::sync::Mutex::new(KeyerSnapshot {
        wpm: initial_wpm,
        keying: false,
        at: Utc::now(),
    }));
    let handle = KeyerHandle {
        inner: handle_inner.clone(),
        snapshot: snapshot.clone(),
    };
    // Best-effort initial wpm read.
    if let Ok(actual) = initial.get_speed().await {
        snapshot.lock().await.wpm = actual;
    }
    let _ = tx.send(snapshot.lock().await.clone()).await;

    let cfg_for_task = cfg.clone();
    let snapshot_for_task = snapshot.clone();
    tokio::spawn(async move {
        let mut current_keyer: Option<Arc<dyn Keyer + Send + Sync>> = Some(initial);
        let mut backoff_secs: u64 = 1;
        loop {
            let keyer = match current_keyer.take() {
                Some(k) => k,
                None => match build_keyer(&cfg_for_task).await {
                    Ok(k) => {
                        backoff_secs = 1;
                        *handle_inner.write().await = Some(k.clone());
                        if let Ok(wpm) = k.get_speed().await {
                            snapshot_for_task.lock().await.wpm = wpm;
                        }
                        snapshot_for_task.lock().await.at = Utc::now();
                        if tx.send(snapshot_for_task.lock().await.clone()).await.is_err() {
                            return;
                        }
                        tracing::info!("keyer reconnected");
                        k
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, backoff_secs, "keyer reconnect failed; sleeping");
                        tokio::time::sleep(std::time::Duration::from_secs(backoff_secs)).await;
                        backoff_secs = (backoff_secs * 2).min(30);
                        continue;
                    }
                },
            };

            let mut events = keyer.subscribe();
            // Forward events until disconnect.
            loop {
                match events.recv().await {
                    Ok(KeyerEvent::StatusChanged(status)) => {
                        let mut s = snapshot_for_task.lock().await;
                        s.keying = status.busy;
                        s.at = Utc::now();
                        if tx.send(s.clone()).await.is_err() {
                            return;
                        }
                    }
                    Ok(KeyerEvent::SpeedPotChanged { wpm }) => {
                        let mut s = snapshot_for_task.lock().await;
                        s.wpm = wpm;
                        s.at = Utc::now();
                        if tx.send(s.clone()).await.is_err() {
                            return;
                        }
                    }
                    Ok(_) => {
                        // Other events (CharacterSent etc.) don't change
                        // the snapshot we surface to the UI. winkey's
                        // listeners that need them can subscribe directly.
                    }
                    Err(_) => {
                        tracing::warn!("keyer event channel closed; will reconnect");
                        break;
                    }
                }
            }

            *handle_inner.write().await = None;
        }
    });

    (rx, handle)
}

async fn build_keyer(cfg: &KeyerConfig) -> Result<Arc<dyn Keyer + Send + Sync>, ConnectError> {
    let initial_wpm = cfg.initial_wpm.max(5).min(50);
    let keyer = WinKeyerBuilder::new(&cfg.serial_port)
        .speed(initial_wpm)
        .sidetone_enabled(cfg.sidetone)
        .build()
        .await
        .map_err(|e| ConnectError::Build(format!("{e:?}")))?;
    Ok(Arc::new(keyer) as Arc<dyn Keyer + Send + Sync>)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_carries_port_and_speed() {
        let cfg = KeyerConfig {
            serial_port: "/dev/ttyUSB1".into(),
            initial_wpm: 28,
            sidetone: true,
        };
        assert_eq!(cfg.initial_wpm, 28);
    }

    /// A keyer that accepts everything and lets the test raise events.
    struct FakeKeyer {
        info: winkey::KeyerInfo,
        capabilities: winkey::KeyerCapabilities,
        speed: std::sync::atomic::AtomicU8,
        events: tokio::sync::broadcast::Sender<KeyerEvent>,
    }

    #[async_trait::async_trait]
    impl Keyer for FakeKeyer {
        fn info(&self) -> &winkey::KeyerInfo {
            &self.info
        }
        fn capabilities(&self) -> &winkey::KeyerCapabilities {
            &self.capabilities
        }
        async fn send_message(&self, _text: &str) -> winkey::Result<()> {
            Ok(())
        }
        async fn abort(&self) -> winkey::Result<()> {
            Ok(())
        }
        async fn set_speed(&self, wpm: u8) -> winkey::Result<()> {
            self.speed.store(wpm, std::sync::atomic::Ordering::Release);
            Ok(())
        }
        async fn get_speed(&self) -> winkey::Result<u8> {
            Ok(self.speed.load(std::sync::atomic::Ordering::Acquire))
        }
        async fn set_tune(&self, _on: bool) -> winkey::Result<()> {
            Ok(())
        }
        async fn set_ptt(&self, _on: bool) -> winkey::Result<()> {
            Ok(())
        }
        async fn send_raw(&self, _data: &[u8]) -> winkey::Result<()> {
            Ok(())
        }
        fn subscribe(&self) -> tokio::sync::broadcast::Receiver<KeyerEvent> {
            self.events.subscribe()
        }
        async fn close(&self) -> winkey::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_speed_set_by_the_host_survives_the_next_status_event() {
        let cfg = KeyerConfig {
            serial_port: "unused".into(),
            initial_wpm: 25,
            sidetone: true,
        };
        let (events, _keep) = tokio::sync::broadcast::channel(8);
        let keyer = Arc::new(FakeKeyer {
            info: winkey::KeyerInfo {
                name: "fake".into(),
                version: "0".into(),
                port: None,
            },
            capabilities: winkey::KeyerCapabilities::default(),
            speed: std::sync::atomic::AtomicU8::new(25),
            events: events.clone(),
        });
        let (mut snapshots, handle) = serve(&cfg, keyer).await;
        assert_eq!(snapshots.recv().await.unwrap().wpm, 25);
        // Let the event task subscribe before anything is raised.
        while events.receiver_count() < 2 {
            tokio::task::yield_now().await;
        }

        handle.set_wpm(30).await.unwrap();
        // Sending starts: the keyer reports busy.
        let busy = winkey::KeyerStatus {
            xoff: false,
            breakin: false,
            busy: true,
            keydown: false,
            waiting: false,
        };
        events.send(KeyerEvent::StatusChanged(busy)).unwrap();
        let during = snapshots.recv().await.unwrap();
        assert!(during.keying);
        assert_eq!(during.wpm, 30);

        // The pot still wins when the operator turns it.
        events.send(KeyerEvent::SpeedPotChanged { wpm: 22 }).unwrap();
        assert_eq!(snapshots.recv().await.unwrap().wpm, 22);
    }
}
