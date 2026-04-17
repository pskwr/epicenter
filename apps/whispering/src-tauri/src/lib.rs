use log::{info, warn};
use tauri::{Emitter, Manager};
use tauri_plugin_aptabase::EventTracker;
use tauri_plugin_log::{Target, TargetKind};

pub mod recorder;
use recorder::commands::{
    cancel_recording, close_recording_session, enumerate_recording_devices,
    get_current_recording_id, init_recording_session, start_recording, stop_recording, AppData,
};

pub mod transcription;
use transcription::{
    transcribe_audio_moonshine, transcribe_audio_parakeet, transcribe_audio_whisper, ModelManager,
};

pub mod windows_path;
use windows_path::fix_windows_path;

pub mod graceful_shutdown;
use graceful_shutdown::send_sigint;

pub mod command;
use command::{execute_command, spawn_command};

pub mod markdown;
use markdown::{bulk_delete_files, count_markdown_files, read_markdown_files, write_markdown_files};

#[cfg(target_os = "linux")]
pub mod dbus;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
#[tokio::main]
pub async fn run() {
    // Set up panic hook to capture crash information before the app exits.
    // The previous hook is preserved so default panic reporting still occurs.
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        use std::backtrace::Backtrace;
        let payload = panic_info.payload();
        let location = panic_info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown location".to_string());
        let thread_name = std::thread::current()
            .name()
            .map(|s| s.to_string())
            .unwrap_or_else(|| "unnamed thread".to_string());

        let message = if let Some(s) = payload.downcast_ref::<&str>() {
            s.to_string()
        } else if let Some(s) = payload.downcast_ref::<String>() {
            s.clone()
        } else {
            "Unknown panic payload".to_string()
        };

        let backtrace = Backtrace::force_capture();

        eprintln!(
            "[panic] thread={} location={} message={}",
            thread_name, location, message
        );
        eprintln!("{}", backtrace);

        // Write crash log to temp directory (works on all platforms)
        {
            use std::fs::OpenOptions;
            use std::io::Write;
            let crash_log_path = std::env::temp_dir().join("whispering-crash.log");
            if let Ok(mut file) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&crash_log_path)
            {
                let timestamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let _ = writeln!(
                    file,
                    "[{}] thread={} location={} message={}",
                    timestamp, thread_name, location, message
                );
                let _ = writeln!(file, "{}", backtrace);
                let _ = writeln!(file, "-----");
            }
        }

        previous_hook(panic_info);
    }));

    // Fix PATH environment for GUI applications on macOS and Linux
    // This ensures commands like ffmpeg installed via Homebrew are accessible
    let _ = fix_path_env::fix();

    // Fix Windows PATH inheritance bug
    // This ensures child processes can find ffmpeg on Windows
    fix_windows_path();

    let log_plugin = tauri_plugin_log::Builder::new()
        .level(log::LevelFilter::Info)
        .level_for("whispering::transcription", log::LevelFilter::Debug)
        .target(Target::new(TargetKind::Stdout))
        .target(Target::new(TargetKind::LogDir {
            file_name: Some("whispering".to_string()),
        }))
        .build();

    let mut builder = tauri::Builder::default().plugin(log_plugin);

    // Try to get APTABASE_KEY from environment, use empty string if not found
    let aptabase_key = option_env!("APTABASE_KEY").unwrap_or("");

    // Only add Aptabase plugin if key is not empty
    if !aptabase_key.is_empty() {
        info!("Aptabase analytics enabled");
        builder = builder.plugin(tauri_plugin_aptabase::Builder::new(aptabase_key).build());
    } else {
        warn!("APTABASE_KEY not found, analytics disabled");
    }

    builder = builder
        .plugin(tauri_plugin_macos_permissions::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .manage(AppData::new())
        .manage(ModelManager::new());

    #[cfg(desktop)]
    {
        builder = builder
            .plugin(tauri_plugin_autostart::init(
                tauri_plugin_autostart::MacosLauncher::LaunchAgent,
                None,
            ))
            .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
                // If the second invocation carries a known CLI command, just
                // forward it and let the user keep their current window focus
                // — stealing focus back to the main window is jarring when
                // the user is typing somewhere else.
                if args.len() >= 2 && is_known_cli_command(&args[1]) {
                    handle_cli_args(app, &args);
                    return;
                }
                // Second invocation without a CLI command (user launched from
                // GNOME apps menu / dock / .desktop file). Un-hide and
                // un-minimize so clicking the launcher restores a tray-hidden
                // window instead of silently no-op'ing.
                let main = app
                    .get_webview_window("main")
                    .expect("no main window");
                let _ = main.unminimize();
                let _ = main.show();
                let _ = main.set_focus();
                handle_cli_args(app, &args);
            }));
    }

    // Setup hook: handle CLI args on cold-start (before any single-instance forward).
    // Delays emission so the frontend has time to attach its `cli:command` listener.
    builder = builder.setup(|app| {
        let args: Vec<String> = std::env::args().collect();
        if args.len() >= 2 {
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(2000));
                handle_cli_args(&handle, &args);
            });
        }

        // On Linux, expose the same command set over D-Bus so Wayland users
        // can bind GNOME shortcuts to a fast `gdbus call` instead of the
        // slow `whispering <cmd>` CLI path.
        //
        // zbus is used with its default async-io backend (not tokio) to
        // avoid any interaction with the outer `#[tokio::main]` and Tauri's
        // async runtime; the blocking API starts its own executor thread
        // internally and we just keep the Connection alive for the process.
        #[cfg(target_os = "linux")]
        {
            let handle = app.handle().clone();
            std::thread::Builder::new()
                .name("whispering-dbus".into())
                .spawn(move || {
                    if let Err(e) = dbus::start(handle) {
                        warn!("[dbus] failed to start service: {e}");
                    }
                })
                .ok();
        }

        Ok(())
    });

    // Register command handlers (same for all platforms now)
    let builder = builder.invoke_handler(tauri::generate_handler![
        write_text,
        simulate_enter_keystroke,
        linux_clipboard_write_text,
        linux_clipboard_read_text,
        // Audio recorder commands
        get_current_recording_id,
        enumerate_recording_devices,
        init_recording_session,
        close_recording_session,
        start_recording,
        stop_recording,
        cancel_recording,
        transcribe_audio_whisper,
        transcribe_audio_parakeet,
        transcribe_audio_moonshine,
        send_sigint,
        // Command execution (prevents console window flash on Windows)
        execute_command,
        spawn_command,
        // Filesystem utilities
        read_markdown_files,
        count_markdown_files,
        bulk_delete_files,
        write_markdown_files,
    ]);

    let app = builder
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|handler, event| {
        // Only track events if Aptabase is enabled (key is not empty)
        if !aptabase_key.is_empty() {
            match event {
                tauri::RunEvent::Exit { .. } => {
                    let _ = handler.track_event("app_exited", None);
                    handler.flush_events_blocking();
                }
                tauri::RunEvent::Ready { .. } => {
                    let _ = handler.track_event("app_started", None);
                }
                _ => {}
            }
        }
    });
}

use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use tauri_plugin_clipboard_manager::ClipboardExt;

/// Writes text at the cursor position using the clipboard sandwich technique
///
/// This method preserves the user's existing clipboard content by:
/// 1. Saving the current clipboard content
/// 2. Writing the new text to clipboard
/// 3. Simulating a paste operation (Cmd+V on macOS, Ctrl+V elsewhere)
/// 4. Restoring the original clipboard content
///
/// This approach is faster than typing character-by-character and preserves
/// the user's clipboard, making it ideal for inserting transcribed text.
#[tauri::command]
async fn write_text(app: tauri::AppHandle, text: String) -> Result<(), String> {
    // Linux: arboard fails on GNOME/Mutter and enigo can't inject keys into
    // native Wayland apps, so route through wl-copy (clipboard) + ydotool
    // (keystroke via /dev/uinput). Falls through to the cross-platform path
    // if ydotool isn't installed so the failure surfaces clearly.
    #[cfg(target_os = "linux")]
    {
        match linux_paste_via_ydotool(&text).await {
            Ok(()) => return Ok(()),
            Err(e) => return Err(e),
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
    // 1. Save current clipboard content
    let original_clipboard = app.clipboard().read_text().ok();

    // 2. Write new text to clipboard
    app.clipboard()
        .write_text(&text)
        .map_err(|e| format!("Failed to write to clipboard: {}", e))?;

    // Small delay to ensure clipboard is updated
    tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;

    // 3. Simulate paste operation using virtual key codes (layout-independent)
    let mut enigo = Enigo::new(&Settings::default()).map_err(|e| e.to_string())?;

    // Use virtual key codes for V to work with any keyboard layout
    #[cfg(target_os = "macos")]
    let (modifier, v_key) = (Key::Meta, Key::Other(9)); // Virtual key code for V on macOS
    #[cfg(target_os = "windows")]
    let (modifier, v_key) = (Key::Control, Key::Other(0x56)); // VK_V on Windows
    #[cfg(target_os = "linux")]
    let (modifier, v_key) = (Key::Control, Key::Unicode('v')); // Fallback for Linux

    // Press modifier + V
    enigo
        .key(modifier, Direction::Press)
        .map_err(|e| format!("Failed to press modifier key: {}", e))?;
    enigo
        .key(v_key, Direction::Press)
        .map_err(|e| format!("Failed to press V key: {}", e))?;

    // Release V + modifier (in reverse order for proper cleanup)
    enigo
        .key(v_key, Direction::Release)
        .map_err(|e| format!("Failed to release V key: {}", e))?;
    enigo
        .key(modifier, Direction::Release)
        .map_err(|e| format!("Failed to release modifier key: {}", e))?;

    // Small delay to ensure paste completes
    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;

    // 4. Restore original clipboard content
    if let Some(content) = original_clipboard {
        app.clipboard()
            .write_text(&content)
            .map_err(|e| format!("Failed to restore clipboard: {}", e))?;
    }

    Ok(())
    }
}

/// Linux paste path: wl-copy (clipboard) + ydotool (Ctrl+V via /dev/uinput).
/// Requires: `sudo apt install wl-clipboard ydotool ydotoold`
/// Setup: `systemctl --user enable --now ydotoold`
/// User must be in the `input` group and /dev/uinput must be group-accessible.
#[cfg(target_os = "linux")]
async fn linux_paste_via_ydotool(text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    eprintln!("[paste] linux_paste_via_ydotool called, text len={}", text.len());

    // 1. Capture current clipboard for later restoration (best-effort).
    let original = Command::new("wl-paste")
        .arg("--no-newline")
        .output()
        .ok()
        .and_then(|o| if o.status.success() { String::from_utf8(o.stdout).ok() } else { None });

    // 2. Put transcript into clipboard via wl-copy.
    {
        let mut child = Command::new("wl-copy")
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to spawn wl-copy (install with `sudo apt install wl-clipboard`): {e}"))?;
        child
            .stdin
            .as_mut()
            .ok_or_else(|| "wl-copy stdin unavailable".to_string())?
            .write_all(text.as_bytes())
            .map_err(|e| format!("failed to write to wl-copy stdin: {e}"))?;
        let status = child
            .wait()
            .map_err(|e| format!("failed to wait for wl-copy: {e}"))?;
        if !status.success() {
            return Err(format!("wl-copy exited with {status}"));
        }
    }

    // Longer delay so the Wayland clipboard fully propagates before paste
    // (GNOME's portal-based clipboard can be slow; 50ms wasn't enough).
    tokio::time::sleep(tokio::time::Duration::from_millis(200)).await;

    // Verify clipboard has our text before firing paste.
    if let Ok(out) = Command::new("wl-paste").arg("--no-newline").output() {
        let got = String::from_utf8_lossy(&out.stdout);
        eprintln!(
            "[paste] clipboard check: got {} bytes (expected {} bytes)",
            got.len(), text.len()
        );
    }

    // Log the currently focused window (XWayland only — gives insight when
    // paste lands in the wrong app). Best-effort: silently skip if xdotool
    // isn't available or the target is a native Wayland window.
    if let Ok(out) = Command::new("xdotool").args(["getactivewindow", "getwindowname"]).output() {
        if out.status.success() {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
            eprintln!("[paste] active window: {name}");
        }
    }

    // 3. Inject Ctrl+V via ydotool.
    eprintln!("[paste] firing ydotool key ctrl+v");
    let status = Command::new("ydotool")
        .args(["key", "ctrl+v"])
        .status()
        .map_err(|e| format!(
            "failed to spawn ydotool (install with `sudo apt install ydotool ydotoold` \
             and run `systemctl --user enable --now ydotoold`): {e}"
        ))?;
    eprintln!("[paste] ydotool exited with {status}");
    if !status.success() {
        return Err(format!(
            "ydotool exited with {status} — is ydotoold running? \
             Run: systemctl --user enable --now ydotoold"
        ));
    }

    // Wait for the target app to finish processing the paste before restoring
    // the original clipboard — otherwise the restore can race the paste and
    // the old content gets pasted instead.
    tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;

    // 4. Restore original clipboard (best-effort — ignore failures).
    if let Some(orig) = original {
        if !orig.is_empty() {
            if let Ok(mut child) = Command::new("wl-copy").stdin(Stdio::piped()).spawn() {
                if let Some(stdin) = child.stdin.as_mut() {
                    let _ = stdin.write_all(orig.as_bytes());
                }
                let _ = child.wait();
            }
        }
    }

    Ok(())
}

/// Simulates pressing the Enter/Return key
///
/// This is useful for automatically submitting text in chat applications
/// after transcription has been pasted.
#[tauri::command]
async fn simulate_enter_keystroke() -> Result<(), String> {
    // Linux: ydotool v0.1.x named key syntax.
    #[cfg(target_os = "linux")]
    {
        use std::process::Command;
        let status = Command::new("ydotool")
            .args(["key", "Return"])
            .status()
            .map_err(|e| format!("failed to spawn ydotool: {e}"))?;
        if !status.success() {
            return Err(format!("ydotool exited with {status}"));
        }
        return Ok(());
    }

    #[cfg(not(target_os = "linux"))]
    {
        let mut enigo = Enigo::new(&Settings::default()).map_err(|e| e.to_string())?;

        // Use Direction::Click for a combined press+release action
        enigo
            .key(Key::Return, Direction::Click)
            .map_err(|e| format!("Failed to simulate Enter key: {}", e))?;

        Ok(())
    }
}

/// Writes text to the Wayland/X11 clipboard via `wl-copy`.
/// Used on Linux where `tauri-plugin-clipboard-manager` (arboard) fails on
/// compositors that do not expose `wlr-data-control` (e.g. GNOME Mutter).
#[tauri::command]
async fn linux_clipboard_write_text(text: String) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut child = Command::new("wl-copy")
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to spawn wl-copy: {}", e))?;
        {
            let stdin = child
                .stdin
                .as_mut()
                .ok_or_else(|| "wl-copy stdin unavailable".to_string())?;
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| format!("failed to write to wl-copy stdin: {}", e))?;
        }
        let status = child
            .wait()
            .map_err(|e| format!("failed to wait for wl-copy: {}", e))?;
        if !status.success() {
            return Err(format!("wl-copy exited with {}", status));
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = text;
        Err("linux_clipboard_write_text is only available on Linux".to_string())
    }
}

/// Reads the Wayland/X11 clipboard via `wl-paste`.
#[tauri::command]
async fn linux_clipboard_read_text() -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        use std::process::Command;
        let out = Command::new("wl-paste")
            .arg("--no-newline")
            .output()
            .map_err(|e| format!("failed to spawn wl-paste: {}", e))?;
        if !out.status.success() {
            return Err(format!("wl-paste exited with {}", out.status));
        }
        String::from_utf8(out.stdout).map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("linux_clipboard_read_text is only available on Linux".to_string())
    }
}

/// Maps the first CLI arg to a frontend command id, or `None` if unrecognised.
/// Used both for dispatching the event and for deciding whether to steal focus
/// on a single-instance re-launch.
fn cli_command_id(arg: &str) -> Option<&'static str> {
    match arg {
        "toggle-recording" => Some("toggleManualRecording"),
        "start-recording" => Some("startManualRecording"),
        "stop-recording" => Some("stopManualRecording"),
        "cancel-recording" => Some("cancelManualRecording"),
        "push-to-talk-start" => Some("pushToTalkStart"),
        "push-to-talk-stop" => Some("pushToTalkStop"),
        "toggle-vad" => Some("toggleVadRecording"),
        _ => None,
    }
}

fn is_known_cli_command(arg: &str) -> bool {
    cli_command_id(arg).is_some()
}

/// Parses CLI argv and emits a `cli:command` event to the frontend.
fn handle_cli_args(app: &tauri::AppHandle, args: &[String]) {
    if args.len() < 2 {
        return;
    }
    let Some(command_id) = cli_command_id(args[1].as_str()) else {
        return;
    };
    if let Err(e) = app.emit("cli:command", command_id) {
        warn!("failed to emit cli:command event: {}", e);
    }
}
