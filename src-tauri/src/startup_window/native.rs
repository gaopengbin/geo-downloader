//! A transparent, input-pass-through Windows surface. The worker owns all USER
//! and GDI objects. It neither starts WebView2 nor borrows the UI message loop.
use super::motion::{Artwork, Frame};
use std::{
    io,
    mem::size_of,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{HWND, POINT, SIZE},
        Graphics::Gdi::*,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
};

pub(super) struct Splash {
    ready: Sender<()>,
    closed: Receiver<()>,
}

impl Splash {
    pub fn start() -> Option<Self> {
        let (ready, wait) = mpsc::channel();
        let (done, closed) = mpsc::channel();
        std::thread::Builder::new()
            .name("geod-launch".into())
            .spawn(move || {
                if let Err(error) = animate(wait) {
                    eprintln!("Desktop startup artwork unavailable: {error}");
                }
                let _ = done.send(());
            })
            .ok()?;
        Some(Self { ready, closed })
    }

    // Only called from a blocking worker. Never hold the Tauri event loop for
    // an animation. If painting fails, the closed channel releases immediately.
    pub fn dismiss(self) {
        if self.ready.send(()).is_ok() {
            let _ = self.closed.recv_timeout(Duration::from_millis(2450));
        }
    }
}

fn animate(wait: Receiver<()>) -> io::Result<()> {
    #[cfg(debug_assertions)]
    let created = Instant::now();
    let mut surface = Surface::create()?;
    let reduce = reduced_motion();
    let artwork = Artwork::new(surface.side);
    let mut ready = None;
    let mut previous = None;
    let start = Instant::now();
    while surface.pump() && start.elapsed() < Duration::from_secs(18) {
        let tick = Instant::now();
        let elapsed = start.elapsed().as_millis() as u64;
        let frame = Frame::at(elapsed, reduce, ready);
        if frame.alpha == 0 {
            break;
        }
        if previous != Some(frame) {
            surface.paint(&artwork, frame)?;
            if previous.is_none() {
                surface.show()?;
                #[cfg(debug_assertions)]
                eprintln!(
                    "GEOD_NATIVE_INTRO first_ms={} px={} reduced={}",
                    created.elapsed().as_millis(),
                    surface.side,
                    reduce
                );
            }
            previous = Some(frame);
        }
        let interval = if reduce { 60 } else { 16 };
        let pause = Duration::from_millis(interval).saturating_sub(tick.elapsed());
        match wait.recv_timeout(pause) {
            Ok(()) => {
                ready.get_or_insert(start.elapsed().as_millis() as u64);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    #[cfg(debug_assertions)]
    eprintln!(
        "GEOD_NATIVE_INTRO close_ms={} ready_ms={:?}",
        start.elapsed().as_millis(),
        ready
    );
    Ok(())
}

fn reduced_motion() -> bool {
    let mut enabled = 1i32;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to the given address.
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        );
    }
    enabled == 0
}

struct Surface {
    window: HWND,
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    pixels: *mut [u8; 4],
    origin: POINT,
    side: usize,
}

impl Surface {
    fn create() -> io::Result<Self> {
        // SAFETY: this private thread creates one hidden STATIC popup. All
        // handles stay on this thread; Drop also cleans up partial construction.
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let window = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                w!("STATIC"),
                w!("GeoD Startup"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            if window.is_null() {
                return Err(io::Error::last_os_error());
            }
            let dpi = GetDpiForWindow(window).clamp(96, 288);
            let side = 2 * dpi as i32;
            let mut surface = Self {
                window,
                dc: CreateCompatibleDC(null_mut()),
                bitmap: null_mut(),
                previous: null_mut(),
                pixels: null_mut(),
                origin: POINT {
                    x: (GetSystemMetrics(SM_CXSCREEN) - side) / 2,
                    y: (GetSystemMetrics(SM_CYSCREEN) - side) / 2,
                },
                side: side as usize,
            };
            if surface.dc.is_null() {
                return Err(io::Error::last_os_error());
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: side,
                    biHeight: -side,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = null_mut();
            surface.bitmap =
                CreateDIBSection(surface.dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if surface.bitmap.is_null() || bits.is_null() {
                return Err(io::Error::last_os_error());
            }
            surface.pixels = bits.cast();
            surface.previous = SelectObject(surface.dc, surface.bitmap);
            if surface.previous.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(surface)
        }
    }

    fn paint(&mut self, artwork: &Artwork, frame: Frame) -> io::Result<()> {
        let side = self.side as i32;
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: frame.alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: the top-down 32-bit DIB has exactly side * side tightly
        // packed pixels. The exclusive slice ends before Windows reads the DC.
        unsafe {
            let pixels = std::slice::from_raw_parts_mut(self.pixels, self.side * self.side);
            artwork.paint(frame, pixels);
            if UpdateLayeredWindow(
                self.window,
                null_mut(),
                &self.origin,
                &SIZE { cx: side, cy: side },
                self.dc,
                &POINT { x: 0, y: 0 },
                0,
                &blend,
                ULW_ALPHA,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn show(&self) -> io::Result<()> {
        // Populate the alpha bitmap before making the popup visible. Never
        // activate it or place it in the topmost band.
        unsafe {
            if SetWindowPos(
                self.window,
                HWND_TOP,
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn pump(&self) -> bool {
        // SAFETY: only dispatch messages on the overlay's thread.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    return false;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            IsWindow(self.window) != 0
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: restore the original selection before deleting the DIB.
        unsafe {
            if !self.previous.is_null() {
                SelectObject(self.dc, self.previous);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
            if IsWindow(self.window) != 0 {
                DestroyWindow(self.window);
            }
        }
    }
}
