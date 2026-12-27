//! Only expose the first main window once its actual content is ready. A
//! pre-WebView Windows intro and initialization run concurrently, never in series.
#[cfg(windows)]
mod motion;
#[cfg(windows)]
mod native;

use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(windows)]
use std::sync::Mutex;
use tauri::{Manager, WebviewWindow, Wry};

#[derive(Default)]
struct StartupWindow {
    ready: AtomicBool,
    requested: AtomicBool,
    #[cfg(windows)]
    intro: Mutex<Option<native::Splash>>,
    #[cfg(windows)]
    native: bool,
}

pub(crate) fn install(
    builder: tauri::Builder<Wry>,
    context: &mut tauri::Context<Wry>,
    foreground: bool,
) -> tauri::Builder<Wry> {
    #[cfg(windows)]
    let state = {
        let enabled = foreground;
        let intro = enabled.then(native::Splash::start).flatten();
        let native = intro.is_some();
        if native {
            for window in &mut context.config_mut().app.windows {
                if window.label == "main" {
                    window.visible = false;
                }
            }
        }
        StartupWindow {
            native,
            intro: Mutex::new(intro),
            ..Default::default()
        }
    };
    #[cfg(not(windows))]
    let state = {
        let _ = (context, foreground);
        StartupWindow::default()
    };
    #[cfg(windows)]
    let builder = if state.native {
        builder.append_invoke_initialization_script("\n;window.__GEOD_DESKTOP_INTRO__=true;\n")
    } else {
        builder
    };
    builder.manage(state)
}

pub(crate) fn ready(app: &tauri::AppHandle) -> bool {
    app.try_state::<StartupWindow>()
        .is_some_and(|state| state.ready.load(Ordering::Acquire))
}

pub(crate) fn native(app: &tauri::AppHandle) -> bool {
    #[cfg(windows)]
    {
        app.state::<StartupWindow>().native
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        false
    }
}

// A missing script or failed IPC must not strand a hidden desktop. On the
// normal path this timer sees an already-open gate and has no effect.
pub(crate) fn guard(app: &tauri::AppHandle) {
    if !native(app) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        if !ready(&app) {
            if let Some(window) = app.get_webview_window("main") {
                let _ = show_first(&window);
            }
        }
    });
}

fn reveal(window: &WebviewWindow) -> Result<bool, String> {
    let state = window.state::<StartupWindow>();
    if state.ready.swap(true, Ordering::AcqRel) {
        return Ok(false);
    }
    if let Err(error) = window.show() {
        state.ready.store(false, Ordering::Release);
        state.requested.store(false, Ordering::Release);
        return Err(error.to_string());
    }
    let _ = window.set_focus();
    #[cfg(debug_assertions)]
    eprintln!("GEOD_STARTUP_WINDOW_SHOWN");
    Ok(true)
}

pub(crate) fn show_first(window: &WebviewWindow) -> Result<bool, String> {
    if window.label() != "main" {
        return Err("Startup window is not main".into());
    }
    let state = window.state::<StartupWindow>();
    if state.requested.swap(true, Ordering::AcqRel) {
        return Ok(false);
    }
    #[cfg(windows)]
    if let Some(intro) = state.intro.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let window = window.clone();
        tauri::async_runtime::spawn_blocking(move || {
            intro.dismiss();
            if let Some(main) = window.app_handle().get_webview_window("main") {
                if let Err(error) = reveal(&main) {
                    eprintln!("Could not show desktop: {error}");
                }
            }
        });
        return Ok(true);
    }
    reveal(window)
}

#[tauri::command]
pub(crate) fn desktop_boot_ready(window: WebviewWindow) -> Result<bool, String> {
    show_first(&window)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visibility_gate_is_initially_closed_and_does_not_reopen_on_reload() {
        let state = StartupWindow::default();
        assert!(!state.requested.swap(true, Ordering::AcqRel));
        assert!(state.requested.swap(true, Ordering::AcqRel));
        assert!(!state.ready.load(Ordering::Acquire));
        assert!(!state.ready.swap(true, Ordering::AcqRel));
        assert!(state.ready.swap(true, Ordering::AcqRel));
    }
}
