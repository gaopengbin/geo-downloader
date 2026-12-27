//! The taskbar follows the window. The notification area follows the primary display.
use tauri::{image::Image, tray::TrayIcon, AppHandle, Manager, WindowEvent};

fn scaled(base: u32, scale: f64) -> Image<'static> {
    // Pick the next available size up at non-standard display scales.
    match (base as f64 * scale).ceil() as u32 {
        0..=16 => tauri::include_image!("icons/16x16.png"),
        17..=20 => tauri::include_image!("icons/20x20.png"),
        21..=24 => tauri::include_image!("icons/24x24.png"),
        25..=30 => tauri::include_image!("icons/30x30.png"),
        31..=32 => tauri::include_image!("icons/32x32.png"),
        33..=36 => tauri::include_image!("icons/36x36.png"),
        37..=40 => tauri::include_image!("icons/40x40.png"),
        41..=48 => tauri::include_image!("icons/48x48.png"),
        49..=60 => tauri::include_image!("icons/60x60.png"),
        61..=64 => tauri::include_image!("icons/64x64.png"),
        65..=72 => tauri::include_image!("icons/72x72.png"),
        73..=96 => tauri::include_image!("icons/96x96.png"),
        _ => tauri::include_image!("icons/128x128.png"),
    }
}

pub(crate) fn tray_icon(app: &AppHandle) -> Image<'static> {
    let scale = app.primary_monitor().ok().flatten().map_or(1.0, |m| m.scale_factor());
    scaled(16, scale)
}

pub(crate) fn follow_display(tray: &TrayIcon) {
    let Some(window) = tray.app_handle().get_webview_window("main") else {
        return;
    };
    // These windows draw their own title bars. The native window icon is the
    // fallback for running, unpinned apps. Pinned shortcuts use the EXE's ICO.
    if let Ok(scale) = window.scale_factor() {
        let _ = window.set_icon(scaled(24, scale));
    }
    let tray = tray.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::ScaleFactorChanged { scale_factor, .. } = event {
            let app = tray.app_handle();
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_icon(scaled(24, *scale_factor));
            }
            let _ = tray.set_icon(Some(tray_icon(app)));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_and_taskbar_use_their_own_dpi_frames() {
        for (scale, tray, taskbar) in [
            (1.0, 16, 24), (1.25, 20, 30), (1.5, 24, 36), (2.0, 32, 48),
            (2.5, 40, 60), (3.0, 48, 72), (4.0, 64, 96),
        ] {
            for (base, px) in [(16, tray), (24, taskbar)] {
                let image = scaled(base, scale);
                assert_eq!((image.width(), image.height()), (px, px));
                assert_eq!(image.rgba()[3], 0);
                assert!(image.rgba().chunks_exact(4).any(|p| p[3] == 255));
            }
        }
    }
}
