//! Linux-only D-Bus service for low-latency keyboard shortcut dispatch.
//!
//! The regular CLI (`whispering push-to-talk-start`) works everywhere but on
//! GNOME/Wayland it pays ~500ms binary cold-start + ~500ms pipewire init
//! for every keypress, which feels sluggish on a global shortcut.
//!
//! On Linux we additionally register `com.bradenwong.whispering.Control` on
//! the session bus. Users bind their GNOME custom shortcut to:
//!
//! ```text
//! gdbus call --session \
//!   --dest com.bradenwong.whispering \
//!   --object-path /com/bradenwong/whispering/Control \
//!   --method com.bradenwong.whispering.Control.ToggleRecording
//! ```
//!
//! `gdbus` itself starts in ~15ms, the D-Bus roundtrip is ~5ms, and the
//! already-running Whispering process dispatches the event immediately —
//! end-to-end ~30-80ms vs. ~1-2s for the CLI path.

use log::{info, warn};
use tauri::{AppHandle, Emitter};
use zbus::blocking::connection;
use zbus::interface;

pub const SERVICE_NAME: &str = "com.bradenwong.whispering";
pub const OBJECT_PATH: &str = "/com/bradenwong/whispering/Control";

struct Control {
    app: AppHandle,
}

impl Control {
    fn dispatch(&self, command_id: &'static str) {
        if let Err(e) = self.app.emit("cli:command", command_id) {
            warn!("[dbus] failed to emit cli:command ({command_id}): {e}");
        }
    }
}

#[interface(name = "com.bradenwong.whispering.Control")]
impl Control {
    fn toggle_recording(&self) {
        self.dispatch("toggleManualRecording");
    }

    fn start_recording(&self) {
        self.dispatch("startManualRecording");
    }

    fn stop_recording(&self) {
        self.dispatch("stopManualRecording");
    }

    fn cancel_recording(&self) {
        self.dispatch("cancelManualRecording");
    }

    fn push_to_talk_start(&self) {
        self.dispatch("pushToTalkStart");
    }

    fn push_to_talk_stop(&self) {
        self.dispatch("pushToTalkStop");
    }

    fn toggle_vad(&self) {
        self.dispatch("toggleVadRecording");
    }
}

/// Starts the D-Bus service synchronously. Returns `Ok` once registered;
/// failures are logged but not surfaced, since the CLI path still works
/// as a fallback.
///
/// Uses zbus's blocking API so we don't need to manage a tokio runtime on
/// this thread — zbus's own async-io-backed executor runs internally.
pub fn start(app: AppHandle) -> zbus::Result<()> {
    let service = Control { app };
    let conn = connection::Builder::session()?
        .name(SERVICE_NAME)?
        .serve_at(OBJECT_PATH, service)?
        .build()?;
    info!("[dbus] registered {SERVICE_NAME} at {OBJECT_PATH}");
    // The connection must outlive this function for the service to remain
    // reachable; leaking it intentionally ties its lifetime to the process.
    std::mem::forget(conn);
    Ok(())
}
