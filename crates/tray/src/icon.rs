//! Procedural RGBA / ARGB32 tray icon bitmaps for Oort (zero binary asset bloat).
//!
//! Renders a crisp 32x32 Forest Sage (`#2F6B52`) Oort orbital ring with an optional status badge:
//! - [`TrayIconState::Idle`]: clean Forest Sage ring + center dot
//! - [`TrayIconState::Active`]: emerald activity indicator dot (`#34D399`)
//! - [`TrayIconState::NeedsApproval`]: prominent amber badge dot (`#F59E0B`)

use crate::TrayIconState;

pub const ICON_SIZE: u32 = 32;

/// Generates a 32x32 RGBA8888 bitmap (row-major, 4 bytes per pixel).
pub fn render_rgba(state: TrayIconState) -> Vec<u8> {
    let size = ICON_SIZE as usize;
    let mut buf = vec![0u8; size * size * 4];

    // Oort Forest Sage (#2F6B52)
    let sage = [0x2Fu8, 0x6Bu8, 0x52u8];
    let light_sage = [0x52u8, 0xA8u8, 0x82u8];
    let cx = 15.5_f32;
    let cy = 15.5_f32;

    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let dist = (dx * dx + dy * dy).sqrt();

            // Outer orbital ring (radius 9.5..13.0) with soft anti-aliased edges.
            let ring_alpha = smooth_band(dist, 9.2, 13.2, 1.0);
            // Inner core dot (radius 0..4.2).
            let core_alpha = smooth_circle(dist, 4.2, 1.0);

            let alpha = ring_alpha.max(core_alpha);
            if alpha > 0.0 {
                let color = if core_alpha > ring_alpha {
                    light_sage
                } else {
                    sage
                };
                blend_pixel(&mut buf, size, x, y, color[0], color[1], color[2], alpha);
            }
        }
    }

    // Optional top-right status badge dot.
    let badge = match state {
        TrayIconState::Idle => None,
        TrayIconState::Active => Some([0x34u8, 0xD3u8, 0x99u8]),
        TrayIconState::NeedsApproval => Some([0xF5u8, 0x9Eu8, 0x0Bu8]),
    };

    if let Some(color) = badge {
        let bx = 24.5_f32;
        let by = 7.5_f32;
        for y in 0..size {
            for x in 0..size {
                let dx = x as f32 - bx;
                let dy = y as f32 - by;
                let dist = (dx * dx + dy * dy).sqrt();
                let halo = smooth_circle(dist, 6.2, 0.9);
                if halo > 0.0 {
                    blend_pixel(&mut buf, size, x, y, 0x16, 0x1B, 0x18, halo * 0.85);
                }
                let dot = smooth_circle(dist, 4.7, 0.9);
                if dot > 0.0 {
                    blend_pixel(&mut buf, size, x, y, color[0], color[1], color[2], dot);
                }
            }
        }
    }

    buf
}

/// Converts RGBA8888 to ARGB32 network byte order (big-endian) required by `ksni::Icon`.
pub fn rgba_to_argb_network_order(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.as_chunks::<4>().0 {
        out.push(px[3]); // A
        out.push(px[0]); // R
        out.push(px[1]); // G
        out.push(px[2]); // B
    }
    out
}

fn smooth_circle(dist: f32, radius: f32, feather: f32) -> f32 {
    if dist <= radius - feather {
        1.0
    } else if dist >= radius + feather {
        0.0
    } else {
        1.0 - (dist - (radius - feather)) / (2.0 * feather)
    }
}

fn smooth_band(dist: f32, inner: f32, outer: f32, feather: f32) -> f32 {
    let outer_a = smooth_circle(dist, outer, feather);
    let inner_a = 1.0 - smooth_circle(dist, inner, feather);
    outer_a.min(inner_a)
}

#[allow(clippy::too_many_arguments)]
fn blend_pixel(buf: &mut [u8], width: usize, x: usize, y: usize, r: u8, g: u8, b: u8, a: f32) {
    let idx = (y * width + x) * 4;
    let src_a = a.clamp(0.0, 1.0);
    let dst_a = buf[idx + 3] as f32 / 255.0;
    let out_a = src_a + dst_a * (1.0 - src_a);
    if out_a <= 0.0 {
        return;
    }
    let blend = |src: u8, dst: u8| -> u8 {
        let v = (src as f32 * src_a + dst as f32 * dst_a * (1.0 - src_a)) / out_a;
        v.round().clamp(0.0, 255.0) as u8
    };
    buf[idx] = blend(r, buf[idx]);
    buf[idx + 1] = blend(g, buf[idx + 1]);
    buf[idx + 2] = blend(b, buf[idx + 2]);
    buf[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_have_expected_dimensions_and_differ_by_state() {
        let idle = render_rgba(TrayIconState::Idle);
        let active = render_rgba(TrayIconState::Active);
        let approval = render_rgba(TrayIconState::NeedsApproval);
        assert_eq!(idle.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
        assert_ne!(idle, active);
        assert_ne!(active, approval);
        assert_ne!(idle, approval);

        let argb = rgba_to_argb_network_order(&approval);
        assert_eq!(argb.len(), approval.len());
    }
}
