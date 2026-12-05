//! Procedural RGBA / ARGB32 tray icon bitmaps for Oort (zero binary asset bloat).
//!
//! The icon is the Oort mark from `web/public/favicon.svg` (`OortMark` in the web UI): an outer
//! ring, solid on its upper-left half and faint on its lower-right half, around an inner arc.
//! As in the Stitch tray design (#115) it is drawn in one ink that suits the panel, with a
//! status dot cut into its lower-right corner:
//! - [`TrayIconState::Idle`]: ok green (`#1B7A43`)
//! - [`TrayIconState::Active`]: Oort accent (`#2F6B52` on light panels, `#5FA987` on dark ones)
//! - [`TrayIconState::NeedsApproval`]: warn amber (`#B45309`)

use crate::TrayIconState;

/// Default bitmap size (Linux and Windows); macOS uses [`ICON_SIZE_MACOS`].
pub const ICON_SIZE: u32 = 32;
/// macOS draws status items about 22 pt high: 44 px stays sharp on Retina displays.
pub const ICON_SIZE_MACOS: u32 = 44;

/// The color of the mark, chosen for the panel it sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    /// `#F4F4F5`, for dark panels (the default on Linux).
    Light,
    /// `#18181B`, for light panels.
    Dark,
}

impl Ink {
    fn rgb(self) -> [u8; 3] {
        match self {
            Self::Light => [0xF4, 0xF4, 0xF5],
            Self::Dark => [0x18, 0x18, 0x1B],
        }
    }

    fn badge(self, state: TrayIconState) -> [u8; 3] {
        match (state, self) {
            (TrayIconState::Idle, _) => [0x1B, 0x7A, 0x43],
            (TrayIconState::Active, Self::Dark) => [0x2F, 0x6B, 0x52],
            (TrayIconState::Active, Self::Light) => [0x5F, 0xA9, 0x87],
            (TrayIconState::NeedsApproval, _) => [0xB4, 0x53, 0x09],
        }
    }
}

/// One arc of the mark in favicon units (24×24 viewBox, centred on 12,12): a half circle split
/// along the top-right/bottom-left diagonal, with round caps.
struct Arc {
    radius: f32,
    width: f32,
    /// `-1`: the upper-left half, `1`: the lower-right half.
    side: f32,
    opacity: f32,
}

const ARCS: [Arc; 3] = [
    // Outer ring: `M18.364 5.636A9 9 0 0 0 5.636 18.364` (solid) and its faint other half.
    Arc {
        radius: 9.0,
        width: 2.4,
        side: -1.0,
        opacity: 1.0,
    },
    Arc {
        radius: 9.0,
        width: 2.4,
        side: 1.0,
        opacity: 0.32,
    },
    // Inner arc: `M15.182 8.818A4.5 4.5 0 0 1 8.818 15.182`.
    Arc {
        radius: 4.5,
        width: 2.2,
        side: 1.0,
        opacity: 1.0,
    },
];

/// Status dot centre and radius, and the transparent gap cut around it (favicon units).
const BADGE_CENTER: f32 = 19.4;
const BADGE_RADIUS: f32 = 3.6;
const BADGE_GAP: f32 = 1.6;

/// Renders a `size`×`size` RGBA8888 bitmap (row-major, 4 bytes per pixel, straight alpha).
pub fn render_rgba(state: TrayIconState, ink: Ink, size: u32) -> Vec<u8> {
    let n = size as usize;
    let mut buf = vec![0u8; n * n * 4];
    let unit = size as f32 / 24.0;
    // Half a pixel of anti-aliasing, in favicon units.
    let feather = 0.5 / unit;
    let ink_rgb = ink.rgb();
    let badge_rgb = ink.badge(state);

    for y in 0..n {
        for x in 0..n {
            // Pixel centre in favicon units.
            let ux = (x as f32 + 0.5) / unit;
            let uy = (y as f32 + 0.5) / unit;

            // The mark: the most opaque arc covering this pixel.
            let mut mark = 0.0_f32;
            for arc in &ARCS {
                let d = arc_distance(ux - 12.0, uy - 12.0, arc);
                mark = mark.max(coverage(d, feather) * arc.opacity);
            }

            let badge_d = (ux - BADGE_CENTER).hypot(uy - BADGE_CENTER) - BADGE_RADIUS;
            // Clear the mark around the dot so it reads as a separate badge.
            mark *= 1.0 - coverage(badge_d - BADGE_GAP, feather);
            let dot = coverage(badge_d, feather);

            let alpha = dot + mark * (1.0 - dot);
            if alpha <= 0.0 {
                continue;
            }
            let i = (y * n + x) * 4;
            for c in 0..3 {
                let v = (f32::from(badge_rgb[c]) * dot
                    + f32::from(ink_rgb[c]) * mark * (1.0 - dot))
                    / alpha;
                buf[i + c] = v.round().clamp(0.0, 255.0) as u8;
            }
            buf[i + 3] = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    buf
}

/// Signed distance from `(dx, dy)` (relative to the centre) to a round-capped half-circle stroke.
fn arc_distance(dx: f32, dy: f32, arc: &Arc) -> f32 {
    let on_arc = (dx + dy) * arc.side >= 0.0;
    let d = if on_arc {
        (dx.hypot(dy) - arc.radius).abs()
    } else {
        // The end points sit on the diagonal at (e, -e) and (-e, e).
        let e = arc.radius / std::f32::consts::SQRT_2;
        (dx - e).hypot(dy + e).min((dx + e).hypot(dy - e))
    };
    d - arc.width / 2.0
}

/// Anti-aliased coverage of a signed distance (negative = inside).
fn coverage(d: f32, feather: f32) -> f32 {
    (0.5 - d / (2.0 * feather)).clamp(0.0, 1.0)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(buf: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    #[test]
    fn icons_have_expected_dimensions_and_differ_by_state() {
        let idle = render_rgba(TrayIconState::Idle, Ink::Light, ICON_SIZE);
        let active = render_rgba(TrayIconState::Active, Ink::Light, ICON_SIZE);
        let approval = render_rgba(TrayIconState::NeedsApproval, Ink::Light, ICON_SIZE);
        assert_eq!(idle.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
        assert_ne!(idle, active);
        assert_ne!(active, approval);
        assert_ne!(idle, approval);

        let argb = rgba_to_argb_network_order(&approval);
        assert_eq!(argb.len(), approval.len());
    }

    #[test]
    fn draws_the_mark_in_the_requested_ink_with_a_status_dot() {
        let s = ICON_SIZE_MACOS;
        let at = |state, ink, ux: f32, uy: f32| {
            let buf = render_rgba(state, ink, s);
            let u = s as f32 / 24.0;
            pixel(&buf, s, (ux * u) as u32, (uy * u) as u32)
        };
        // Upper-left of the outer ring (12 - 9/√2): solid ink.
        assert_eq!(
            at(TrayIconState::Idle, Ink::Dark, 5.64, 5.64),
            [0x18, 0x18, 0x1B, 255]
        );
        assert_eq!(
            at(TrayIconState::Idle, Ink::Light, 5.64, 5.64),
            [0xF4, 0xF4, 0xF5, 255]
        );
        // Centre of the mark: empty.
        assert_eq!(at(TrayIconState::Idle, Ink::Dark, 12.0, 12.0)[3], 0);
        // Status dot.
        assert_eq!(
            at(
                TrayIconState::NeedsApproval,
                Ink::Light,
                BADGE_CENTER,
                BADGE_CENTER
            ),
            [0xB4, 0x53, 0x09, 255]
        );
        assert_eq!(
            at(TrayIconState::Active, Ink::Dark, BADGE_CENTER, BADGE_CENTER),
            [0x2F, 0x6B, 0x52, 255]
        );
    }
}
