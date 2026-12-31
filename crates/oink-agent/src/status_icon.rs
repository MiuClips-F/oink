//! Status Trio-style composite menu bar glyph.
//!
//! The real Status Trio main icon is not a text readout.  It composes three
//! live system indicators: a battery ring around the centre, a network glyph
//! in the middle, and four volume dots along the bottom.  We render the same
//! vector composition into a small RGBA bitmap so the native status item keeps
//! a single clickable target while the readings stay live.

use std::io::Cursor;

#[derive(Clone, Debug, PartialEq)]
pub struct StatusIconState {
    pub battery_percent: Option<f32>,
    pub battery_plugged: bool,
    /// Actively increasing charge, as opposed to merely connected to power.
    pub battery_charging: bool,
    pub network_connected: bool,
    pub network_is_wifi: bool,
    pub volume_percent: Option<f32>,
    pub muted: bool,
}

impl Default for StatusIconState {
    fn default() -> Self {
        Self {
            battery_percent: None,
            battery_plugged: false,
            battery_charging: false,
            network_connected: false,
            network_is_wifi: false,
            volume_percent: None,
            muted: false,
        }
    }
}

impl StatusIconState {
    pub fn volume_dots(&self) -> usize {
        if self.muted {
            return 0;
        }
        self.volume_percent
            .map(|value| ((value.clamp(0.0, 100.0) / 25.0).round() as usize).min(4))
            .unwrap_or(0)
    }

    pub fn accessibility_description(&self) -> String {
        let battery = match self.battery_percent {
            Some(value) => format!(
                "电池 {:.0}%（{}）",
                value.clamp(0.0, 100.0),
                if self.battery_charging {
                    "正在充电"
                } else if self.battery_plugged {
                    "已连接电源"
                } else {
                    "使用电池"
                }
            ),
            None => "电池状态未知".to_owned(),
        };
        let network = if self.network_connected {
            if self.network_is_wifi {
                "Wi-Fi 已连接"
            } else {
                "以太网已连接"
            }
            .to_owned()
        } else {
            "网络未连接".to_owned()
        };
        let volume = if self.muted {
            "已静音 · 0 格".to_owned()
        } else if let Some(value) = self.volume_percent {
            format!("音量 {:.0}% · {} 格", value.clamp(0.0, 100.0), self.volume_dots())
        } else {
            "音量状态未知".to_owned()
        };
        format!("{battery}，{network}，{volume}")
    }
}

type Rgb = [f64; 3];

struct Palette {
    foreground: Rgb,
    inactive: Rgb,
    green: Rgb,
}

fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            foreground: [0.95, 0.95, 0.96],
            inactive: [0.43, 0.43, 0.46],
            green: [0.396, 0.769, 0.400],
        }
    } else {
        Palette {
            foreground: [0.02, 0.02, 0.03],
            inactive: [0.718, 0.718, 0.737],
            green: [0.396, 0.769, 0.400],
        }
    }
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

fn sd_circle(p: (f64, f64), c: (f64, f64), radius: f64) -> f64 {
    dist(p, c) - radius
}

fn sd_segment(p: (f64, f64), a: (f64, f64), b: (f64, f64), radius: f64) -> f64 {
    let ab = (b.0 - a.0, b.1 - a.1);
    let ap = (p.0 - a.0, p.1 - a.1);
    let length2 = ab.0 * ab.0 + ab.1 * ab.1;
    let t = if length2 > f64::EPSILON {
        ((ap.0 * ab.0 + ap.1 * ab.1) / length2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let nearest = (a.0 + ab.0 * t, a.1 + ab.1 * t);
    dist(p, nearest) - radius
}

fn sd_round_box(p: (f64, f64), center: (f64, f64), half: (f64, f64), radius: f64) -> f64 {
    let qx = (p.0 - center.0).abs() - (half.0 - radius);
    let qy = (p.1 - center.1).abs() - (half.1 - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - radius
}

fn angle_degrees(p: (f64, f64), center: (f64, f64)) -> f64 {
    let x = p.0 - center.0;
    let y = -(p.1 - center.1);
    let mut degrees = y.atan2(x).to_degrees();
    if degrees < 0.0 {
        degrees += 360.0;
    }
    degrees
}

/// Signed distance to a circular arc with rounded caps.  `start` and `end` are
/// standard counter-clockwise degrees in [0, 360], with `start <= end`.
fn sd_arc(p: (f64, f64), center: (f64, f64), radius: f64, start: f64, end: f64, half_width: f64) -> f64 {
    let angle = angle_degrees(p, center);
    if angle >= start && angle <= end {
        return (dist(p, center) - radius).abs() - half_width;
    }
    let start_point = (
        center.0 + radius * start.to_radians().cos(),
        center.1 - radius * start.to_radians().sin(),
    );
    let end_point = (
        center.0 + radius * end.to_radians().cos(),
        center.1 - radius * end.to_radians().sin(),
    );
    dist(p, start_point).min(dist(p, end_point)) - half_width
}

fn sd_right_arc(p: (f64, f64), center: (f64, f64), radius: f64, half_width: f64) -> f64 {
    // Right-hand ring arc runs from 62 degrees clockwise to -35 degrees.
    sd_arc(p, center, radius, 0.0, 62.0, half_width).min(sd_arc(p, center, radius, 325.0, 360.0, half_width))
}

fn sd_left_arc(p: (f64, f64), center: (f64, f64), radius: f64, half_width: f64) -> f64 {
    sd_arc(p, center, radius, 112.0, 210.0, half_width)
}

fn sd_plug(p: (f64, f64)) -> f64 {
    // Two prongs, rounded plug body, and a short stem pointing downwards.
    let prongs =
        sd_segment(p, (10.85, 0.55), (10.85, 2.15), 0.45).min(sd_segment(p, (13.15, 0.55), (13.15, 2.15), 0.45));
    let body = sd_round_box(p, (12.0, 3.15), (2.05, 1.45), 0.9);
    let stem = sd_round_box(p, (12.0, 5.15), (0.95, 1.55), 0.55);
    prongs.min(body).min(stem)
}

/// Filled lightning bolt shown above the network glyph while the battery is
/// charging.  The polygon follows the compact zig-zag used in the original
/// menu-bar artwork; supersampling in `render_rgba` smooths its diagonal edges.
fn in_lightning_bolt(p: (f64, f64)) -> bool {
    const POLYGON: [(f64, f64); 6] = [
        (13.55, 0.25),
        (8.85, 5.05),
        (11.65, 5.05),
        (10.25, 8.65),
        (15.45, 3.45),
        (12.45, 3.45),
    ];
    let mut inside = false;
    let mut previous = POLYGON.len() - 1;
    for current in 0..POLYGON.len() {
        let (xi, yi) = POLYGON[current];
        let (xj, yj) = POLYGON[previous];
        if (yi > p.1) != (yj > p.1) && p.0 < (xj - xi) * (p.1 - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        previous = current;
    }
    inside
}

fn sd_network_glyph(p: (f64, f64)) -> f64 {
    let stroke = 0.52;
    let left = sd_segment(p, (9.4, 10.15), (7.0, 12.75), stroke).min(sd_segment(p, (7.0, 12.75), (9.4, 15.45), stroke));
    let right =
        sd_segment(p, (14.6, 10.15), (17.0, 12.75), stroke).min(sd_segment(p, (17.0, 12.75), (14.6, 15.45), stroke));
    let dots = sd_circle(p, (10.0, 12.75), 0.72)
        .min(sd_circle(p, (12.0, 12.75), 0.72))
        .min(sd_circle(p, (14.0, 12.75), 0.72));
    left.min(right).min(dots)
}

fn volume_dot_centers() -> [(f64, f64); 4] {
    let center = (12.0, 12.0);
    let radius = 10.0;
    [240.0_f64, 260.0, 280.0, 300.0].map(|degrees| {
        (
            center.0 + radius * degrees.to_radians().cos(),
            center.1 - radius * degrees.to_radians().sin(),
        )
    })
}

fn sample_color(rendered: (f64, f64), state: &StatusIconState, colors: &Palette) -> Option<Rgb> {
    // Keep the complete ring and glyph inset from the 24 pt image edges.
    // The charging bolt and plug previously reached within 0.1 pt of the top
    // and were clipped by the menu-bar boundary at some backing scales. Map
    // output coordinates into the original artwork with a small optical inset;
    // the two horizontal and vertical scales differ by only 1%.
    let point = (
        12.0 + (rendered.0 - 12.0) / 0.96,
        12.0 + (rendered.1 - 12.0 - 0.35) / 0.95,
    );
    let center = (12.0, 12.0);
    let ring_radius = 10.25;
    let ring_half_width = 0.78;
    let percent = state.battery_percent.unwrap_or(0.0).clamp(0.0, 100.0) as f64 / 100.0;
    let sweep = 195.0;
    let filled = percent * sweep;

    // The ring is drawn clockwise starting at the lower-left gap: 210° → 112°
    // on the left, then 62° → -35° on the right.  The unfilled remainder is
    // neutral gray, matching Status Trio's charging/battery ring.
    let mut color: Option<Rgb> = None;
    let left_gray = sd_left_arc(point, center, ring_radius, ring_half_width);
    let right_gray = sd_right_arc(point, center, ring_radius, ring_half_width);
    if left_gray < 0.0 || right_gray < 0.0 {
        color = Some(colors.inactive);
    }
    if filled > 0.0 {
        let green = if filled <= 98.0 {
            sd_arc(point, center, ring_radius, 210.0 - filled, 210.0, ring_half_width)
        } else {
            let right_filled = (filled - 98.0).min(97.0);
            let split_angle = 62.0 - right_filled;
            let right_green = if split_angle >= 0.0 {
                sd_arc(point, center, ring_radius, split_angle, 62.0, ring_half_width)
            } else {
                sd_arc(point, center, ring_radius, 0.0, 62.0, ring_half_width).min(sd_arc(
                    point,
                    center,
                    ring_radius,
                    360.0 + split_angle,
                    360.0,
                    ring_half_width,
                ))
            };
            left_gray.min(right_green)
        };
        if green < 0.0 {
            color = Some(colors.green);
        }
    }

    if state.battery_charging && in_lightning_bolt(point) {
        color = Some(colors.foreground);
    } else if state.battery_plugged && !state.battery_charging && sd_plug(point) < 0.0 {
        color = Some(colors.foreground);
    }
    if sd_network_glyph(point) < 0.0 {
        color = Some(if state.network_connected {
            colors.foreground
        } else {
            colors.inactive
        });
    }
    let active_dots = state.volume_dots();
    for (index, dot) in volume_dot_centers().into_iter().enumerate() {
        if sd_circle(point, dot, 1.15) < 0.0 {
            color = Some(if index < active_dots {
                colors.foreground
            } else {
                colors.inactive
            });
        }
    }
    color
}

fn render_rgba(size: u32, state: &StatusIconState, dark: bool) -> Vec<u8> {
    let colors = palette(dark);
    let scale = size as f64 / 24.0;
    let samples = 4_u32;
    let mut out = vec![0_u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let mut accum = [0.0_f64; 4];
            for sy in 0..samples {
                for sx in 0..samples {
                    let px = (x as f64 + (sx as f64 + 0.5) / samples as f64) / scale;
                    let py = (y as f64 + (sy as f64 + 0.5) / samples as f64) / scale;
                    if let Some(rgb) = sample_color((px, py), state, &colors) {
                        accum[0] += rgb[0];
                        accum[1] += rgb[1];
                        accum[2] += rgb[2];
                        accum[3] += 1.0;
                    }
                }
            }
            let count = (samples * samples) as f64;
            let alpha = accum[3] / count;
            let index = ((y * size + x) * 4) as usize;
            if alpha > 0.0 {
                out[index] = ((accum[0] / accum[3]) * 255.0).round() as u8;
                out[index + 1] = ((accum[1] / accum[3]) * 255.0).round() as u8;
                out[index + 2] = ((accum[2] / accum[3]) * 255.0).round() as u8;
                out[index + 3] = (alpha * 255.0).round() as u8;
            }
        }
    }
    out
}

pub fn render_png(size: u32, state: &StatusIconState, dark: bool) -> Vec<u8> {
    let rgba = render_rgba(size, state, dark);
    let buffer = image::RgbaImage::from_raw(size, size, rgba).expect("icon buffer matches dimensions");
    let mut output = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(buffer)
        .write_to(&mut output, image::ImageFormat::Png)
        .expect("encode status icon PNG");
    output.into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_uses_four_status_dots() {
        let mut state = StatusIconState::default();
        state.volume_percent = Some(50.0);
        assert_eq!(state.volume_dots(), 2);
        state.volume_percent = Some(100.0);
        assert_eq!(state.volume_dots(), 4);
        state.muted = true;
        assert_eq!(state.volume_dots(), 0);
    }

    #[test]
    fn accessibility_summary_matches_status_trio_fields() {
        let state = StatusIconState {
            battery_percent: Some(80.0),
            battery_plugged: true,
            battery_charging: false,
            network_connected: true,
            network_is_wifi: false,
            volume_percent: Some(50.0),
            muted: false,
        };
        assert_eq!(
            state.accessibility_description(),
            "电池 80%（已连接电源），以太网已连接，音量 50% · 2 格"
        );
    }

    #[test]
    fn renders_transparent_rgba_with_green_ring_and_dark_glyphs() {
        let state = StatusIconState {
            battery_percent: Some(80.0),
            battery_plugged: true,
            battery_charging: false,
            network_connected: true,
            network_is_wifi: false,
            volume_percent: Some(50.0),
            muted: false,
        };
        let rgba = render_rgba(48, &state, false);
        assert!(
            rgba.chunks_exact(4).any(|pixel| pixel[3] == 0),
            "corners stay transparent"
        );
        assert!(
            rgba.chunks_exact(4)
                .any(|pixel| pixel[3] > 240 && pixel[1] > pixel[0] + 50),
            "green battery arc is present"
        );
        assert!(
            rgba.chunks_exact(4).any(|pixel| pixel[3] > 240 && pixel[0] < 30),
            "dark centre glyph is present"
        );
        assert!(render_png(48, &state, false).starts_with(&[0x89, b'P', b'N', b'G']));
    }

    #[test]
    fn charging_replaces_plug_with_white_lightning() {
        let mut state = StatusIconState {
            battery_percent: Some(93.0),
            battery_plugged: true,
            battery_charging: true,
            network_connected: true,
            network_is_wifi: false,
            volume_percent: Some(50.0),
            muted: false,
        };
        assert!(state.accessibility_description().starts_with("电池 93%（正在充电）"));
        let rgba = render_rgba(48, &state, true);
        // The lightning body at the top centre is bright; the plug-on-power
        // variant is absent in this state.
        let bright_in_top_band = |pixels: &[u8]| {
            (0..13).any(|y| {
                (0..48).any(|x| {
                    let i = ((y * 48 + x) * 4) as usize;
                    pixels[i + 3] > 220 && pixels[i] > 210 && pixels[i + 1] > 210
                })
            })
        };
        assert!(
            bright_in_top_band(&rgba),
            "white lightning is visible above the network glyph"
        );
        // (21, 3) samples the left plug prong after the optical inset.
        assert_eq!(
            rgba[((3 * 48 + 21) * 4 + 3) as usize],
            0,
            "plug is not drawn while charging"
        );
        state.battery_charging = false;
        let plugged = render_rgba(48, &state, true);
        assert!(
            plugged[((3 * 48 + 21) * 4 + 3) as usize] > 220,
            "white plug prong appears after charging stops"
        );
    }

    #[test]
    fn artwork_stays_inside_menu_bar_safe_area() {
        for charging in [false, true] {
            let state = StatusIconState {
                battery_percent: Some(80.0),
                battery_plugged: true,
                battery_charging: charging,
                network_connected: true,
                network_is_wifi: false,
                volume_percent: Some(100.0),
                muted: false,
            };
            let rgba = render_rgba(48, &state, true);
            let (mut left, mut right, mut top, mut bottom) = (48_u32, 0_u32, 48_u32, 0_u32);
            for y in 0..48 {
                for x in 0..48 {
                    if rgba[((y * 48 + x) * 4 + 3) as usize] > 0 {
                        left = left.min(x);
                        right = right.max(x);
                        top = top.min(y);
                        bottom = bottom.max(y);
                    }
                }
            }
            // Two transparent pixels on every edge at 2x keep every antialiased
            // piece inside the 24 pt canvas (44 px of artwork at most).
            assert_eq!((left, right, top, bottom), (2, 45, 2, 45), "charging={charging}");
        }
    }

    #[test]
    #[ignore = "writes a local preview image for visual inspection"]
    fn preview_png() {
        let mut state = StatusIconState {
            battery_percent: Some(80.0),
            battery_plugged: true,
            battery_charging: false,
            network_connected: true,
            network_is_wifi: false,
            volume_percent: Some(50.0),
            muted: false,
        };
        std::fs::write("/tmp/oink-status-icon-preview.png", render_png(240, &state, true)).unwrap();
        state.battery_charging = true;
        std::fs::write(
            "/tmp/oink-status-icon-charging-preview.png",
            render_png(240, &state, true),
        )
        .unwrap();
    }
}
