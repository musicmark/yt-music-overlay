/// Generates a crisp 32x32 RGBA YouTube-Music-inspired icon
/// (red disc with white inner ring and play triangle).
pub fn generate_rgba_icon() -> (Vec<u8>, u32, u32) {
    let size: u32 = 32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let center = (size as f32 - 1.0) / 2.0;
    let outer_r = 15.0_f32;
    let ring_outer_r = 10.6_f32;
    let ring_inner_r = 9.0_f32;

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 - center;
            let fy = y as f32 - center;
            let dist = (fx * fx + fy * fy).sqrt();
            let idx = ((y * size + x) * 4) as usize;

            if dist > outer_r + 0.7 {
                continue;
            }

            // Anti-aliased outer disc alpha
            let disc_alpha = ((outer_r + 0.5 - dist).clamp(0.0, 1.0) * 255.0) as u8;

            // Base YouTube Music red (#FF0033)
            let mut r: f32 = 242.0;
            let mut g: f32 = 18.0;
            let mut b: f32 = 46.0;

            // Inner white ring
            let ring_cov = if dist >= ring_inner_r - 0.5 && dist <= ring_outer_r + 0.5 {
                let inner_a = (dist - (ring_inner_r - 0.5)).clamp(0.0, 1.0);
                let outer_a = ((ring_outer_r + 0.5) - dist).clamp(0.0, 1.0);
                inner_a.min(outer_a)
            } else {
                0.0
            };

            // Centered play triangle: x in [-3.2, 5.2], |y| <= (5.2 - x) * 0.62
            let in_tri = (-3.2..=5.2).contains(&fx) && fy.abs() <= (5.2 - fx) * 0.62;
            let white_blend = if in_tri { 1.0 } else { ring_cov };

            r = r * (1.0 - white_blend) + 255.0 * white_blend;
            g = g * (1.0 - white_blend) + 255.0 * white_blend;
            b = b * (1.0 - white_blend) + 255.0 * white_blend;

            rgba[idx] = r.round() as u8;
            rgba[idx + 1] = g.round() as u8;
            rgba[idx + 2] = b.round() as u8;
            rgba[idx + 3] = disc_alpha;
        }
    }

    (rgba, size, size)
}
