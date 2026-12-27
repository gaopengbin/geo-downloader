//! Geometry is rendered from the shipping SVG by scripts/render-brand-icons.mjs.
//! Keep the master and its moving crossbar separate until composition. All
//! pixels below are premultiplied BGRA, as required by UpdateLayeredWindow.
use image::{imageops, RgbaImage};

pub(super) const HOLD_MS: u64 = 1650;
pub(super) const FADE_MS: u64 = 165;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Frame {
    pub alpha: u8,
    offset: f32,
    bar: u16,
    light: Option<(f32, f32)>,
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

impl Frame {
    pub fn at(ms: u64, reduce: bool, ready: Option<u64>) -> Self {
        if reduce {
            return Self {
                alpha: if ready.is_some() { 0 } else { 255 },
                offset: 0.,
                bar: 255,
                light: None,
            };
        }
        let exit = ready.map_or(0., |t| {
            ease(ms.saturating_sub(t.max(HOLD_MS)) as f32 / FADE_MS as f32)
        });
        let entry = 0.56 + 0.44 * ease(ms as f32 / 460.);
        let t = (ms.saturating_sub(180) as f32 / 840.).min(1.);
        let offset = if t < 0.72 {
            0.154 - 0.163 * ease(t / 0.72)
        } else {
            -0.009 * (1. - ease((t - 0.72) / 0.28))
        };
        // After the first pass, leave the silhouette still. A quieter reflection
        // keeps long initializations visibly alive without replaying the entrance.
        let (phase, strength) = if ms < 2000 {
            (ms as f32 - 360., 0.48)
        } else {
            (((ms - 2000) % 2300) as f32 - 120., 0.24)
        };
        Self {
            alpha: (255. * entry * (1. - exit)).round() as u8,
            offset,
            bar: (255. * ease(t * 1.43)).round() as u16,
            light: (0.0..1120.)
                .contains(&phase)
                .then(|| (-0.14 + 1.28 * ease(phase / 1120.), strength)),
        }
    }
}

type Pixel = [u8; 4];

pub(super) struct Artwork {
    side: usize,
    body: Vec<Pixel>,
    bar: Vec<Pixel>,
    bar_rows: std::ops::Range<usize>,
}

impl Artwork {
    pub fn new(side: usize) -> Self {
        let atlas = tauri::include_image!("icons/startup-layers.png");
        let w = atlas.width();
        let mut source = RgbaImage::from_raw(w, w * 2, atlas.rgba().to_vec())
            .expect("two square startup layers");
        for pixel in source.pixels_mut() {
            let [r, g, b, a] = pixel.0;
            let mul = |v| (u16::from(v) * u16::from(a) / 255) as u8;
            pixel.0 = [mul(b), mul(g), mul(r), a];
        }
        let scaled = if w as usize == side {
            source
        } else {
            imageops::resize(
                &source,
                side as u32,
                2 * side as u32,
                imageops::FilterType::Triangle,
            )
        };
        let mut body: Vec<_> = scaled.pixels().map(|p| p.0).collect();
        let bar = body.split_off(side * side);
        let first = bar.iter().position(|p| p[3] > 0).unwrap_or(0) / side;
        let last = bar.iter().rposition(|p| p[3] > 0).unwrap_or(0) / side;
        Self {
            side,
            body,
            bar,
            bar_rows: first..last + 1,
        }
    }

    pub fn paint(&self, frame: Frame, target: &mut [Pixel]) {
        target.copy_from_slice(&self.body);
        let side = self.side;
        if frame.bar != 0 {
            // Fractional translation avoids a stair-step on 100% displays.
            let dx = frame.offset * side as f32;
            let whole = dx.floor() as isize;
            let frac = ((dx - dx.floor()) * 256.).round() as u16;
            let start = (1 + whole).max(0) as usize;
            let end = (side as isize + whole).min(side as isize) as usize;
            for y in self.bar_rows.clone() {
                let row = y * side;
                for x in start..end {
                    let i = row + (x as isize - whole) as usize;
                    let (a, b) = (self.bar[i], self.bar[i - 1]);
                    if a[3] == 0 && b[3] == 0 {
                        continue;
                    }
                    let channel = |i: usize| {
                        let sample = (a[i] as u16 * (256 - frac) + b[i] as u16 * frac) >> 8;
                        (sample * frame.bar + 127) / 255
                    };
                    let behind = 255 - channel(3);
                    for (i, value) in target[row + x].iter_mut().enumerate() {
                        *value = (channel(i) + (*value as u16 * behind + 127) / 255) as u8;
                    }
                }
            }
        }
        if let Some((position, strength)) = frame.light {
            let n = side as f32;
            let radius = 0.145 * n;
            for (y, row) in target.chunks_exact_mut(side).enumerate() {
                let center = position * n - 0.46 * (y as f32 - n * 0.5);
                let x0 = (center - radius).clamp(0., n) as usize;
                let x1 = (center + radius).clamp(0., n) as usize;
                for (x, p) in row[x0..x1].iter_mut().enumerate() {
                    let alpha = p[3];
                    if alpha < 85 {
                        continue;
                    }
                    let k = 1. - ((x0 + x) as f32 - center).abs() / radius;
                    let mix = (strength * ease(k) * 255.) as u16;
                    for c in &mut p[..3] {
                        *c += ((u16::from(alpha.saturating_sub(*c)) * mix) / 255) as u8;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_and_minimum_overlap_and_no_entrance_replays() {
        assert_eq!(Frame::at(0, false, None).bar, 0);
        assert!(Frame::at(0, false, None).alpha > 0);
        assert_eq!(Frame::at(HOLD_MS, false, Some(40)).alpha, 255);
        assert_eq!(Frame::at(HOLD_MS + FADE_MS, false, Some(40)).alpha, 0);
        assert_eq!(Frame::at(4200, false, Some(4200)).alpha, 255);
        assert_eq!(Frame::at(4200 + FADE_MS, false, Some(4200)).alpha, 0);
        assert_eq!(Frame::at(2800, false, None).bar, 255);
        assert!(Frame::at(2800, false, None).light.is_some());
        assert_eq!(Frame::at(0, true, None), Frame::at(4200, true, None));
        assert_eq!(Frame::at(1, true, Some(1)).alpha, 0);
    }

    #[test]
    fn layers_are_transparent_premultiplied_and_centered() {
        let side = 192;
        let art = Artwork::new(side);
        let mut pixels = vec![[0; 4]; side * side];
        for t in [0, 365, 791, 1120, HOLD_MS, 2510] {
            art.paint(Frame::at(t, false, None), &mut pixels);
            assert!(pixels.iter().all(|p| p[..3].iter().all(|&v| v <= p[3])));
            assert!(pixels[..side].iter().all(|p| p[3] == 0));
            assert_eq!(pixels[side * 95 + 48][3], 255);
            let crossbar = pixels[side * 91 + 122][3];
            if t == 0 {
                assert!(crossbar < 60);
            }
            if t >= 791 {
                assert_eq!(crossbar, 255);
            }
        }
    }
}
