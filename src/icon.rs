//! The app icon is drawn in code: a rounded square with two arrows pointing
//! at each other. Saves us from shipping image files and an image decoder.

pub const ACCENT: [u8; 3] = [0xFF, 0x46, 0x55];
pub const IDLE: [u8; 3] = [0x6B, 0x72, 0x80];

/// Returns `size * size` RGBA pixels.
pub fn render(size: u32, color: [u8; 3]) -> Vec<u8> {
    const SS: u32 = 4; // supersampling per axis
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let mut bg = 0u32;
            let mut fg = 0u32;
            for sy in 0..SS {
                for sx in 0..SS {
                    // Normalized coordinates in 0..1
                    let u = (x as f32 + (sx as f32 + 0.5) / SS as f32) / size as f32;
                    let v = (y as f32 + (sy as f32 + 0.5) / SS as f32) / size as f32;
                    if in_rounded_square(u, v) {
                        bg += 1;
                        if in_arrows(u, v) {
                            fg += 1;
                        }
                    }
                }
            }
            let total = (SS * SS) as f32;
            let coverage = bg as f32 / total;
            let white = if bg == 0 { 0.0 } else { fg as f32 / bg as f32 };
            for c in color {
                let c = c as f32 * (1.0 - white) + 255.0 * white;
                out.push(c.round() as u8);
            }
            out.push((coverage * 255.0).round() as u8);
        }
    }
    out
}

fn in_rounded_square(u: f32, v: f32) -> bool {
    let (lo, hi, r) = (0.04, 0.96, 0.22);
    if !(lo..=hi).contains(&u) || !(lo..=hi).contains(&v) {
        return false;
    }
    let cx = u.clamp(lo + r, hi - r);
    let cy = v.clamp(lo + r, hi - r);
    (u - cx).powi(2) + (v - cy).powi(2) <= r * r
}

fn in_arrows(u: f32, v: f32) -> bool {
    // Upper arrow points right, lower arrow points left.
    arrow(u, v, 0.37, true) || arrow(u, v, 0.63, false)
}

fn arrow(u: f32, v: f32, cy: f32, right: bool) -> bool {
    let x = if right { u } else { 1.0 - u };
    let shaft = (0.2..=0.62).contains(&x) && (v - cy).abs() <= 0.045;
    let head = (0.56..=0.8).contains(&x) && (v - cy).abs() <= (0.8 - x) * 0.55;
    shaft || head
}

#[cfg(test)]
mod tests {
    #[test]
    fn has_right_size_and_transparent_corners() {
        let px = super::render(32, super::ACCENT);
        assert_eq!(px.len(), 32 * 32 * 4);
        assert_eq!(px[3], 0, "top-left corner should be transparent");
        let center = ((16 * 32 + 16) * 4 + 3) as usize;
        assert_eq!(px[center], 255);
    }
}
