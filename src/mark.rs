//! A rounded Q with a four-point glint. Shared by the UI, Windows resources and macOS icon.
pub fn rgba(size: u32) -> Vec<u8> {
    let mut raw = Vec::with_capacity((size * size * 4) as usize);
    let samples = if size > 96 { 2 } else { 4 };
    for row in 0..size {
        for col in 0..size {
            let mut rgb = [0f32; 3];
            let mut coverage = 0u32;
            for i in 0..samples {
                for j in 0..samples {
                    let x = (col as f32 + (i as f32 + 0.5) / samples as f32) / size as f32;
                    let y = (row as f32 + (j as f32 + 0.5) / samples as f32) / size as f32;
                    if ((x - 0.5).abs() - 0.25)
                        .max(0.)
                        .hypot(((y - 0.5).abs() - 0.25).max(0.))
                        > 0.244
                    {
                        continue;
                    }
                    coverage += 1;
                    let ring = ((x - 0.472).hypot(y - 0.487) - 0.249).abs() < 0.068;
                    let gap = x > 0.513 && y < 0.425 && (x - 0.717).hypot(y - 0.241) < 0.170;
                    let t = (((x - 0.541) * 0.205 + (y - 0.570) * 0.190)
                        / (0.205 * 0.205 + 0.190 * 0.190))
                        .clamp(0., 1.);
                    let slash = (x - 0.541 - t * 0.205).hypot(y - 0.570 - t * 0.190) < 0.063;
                    let sparkle = ((x - 0.718).abs() / 0.147).sqrt()
                        + ((y - 0.243).abs() / 0.155).sqrt()
                        < 1.05;
                    let a = (x * 0.37 + y * 0.63).clamp(0., 1.);
                    let pixel = if (ring && !gap) || slash || sparkle {
                        [255., 255., 255.]
                    } else {
                        [148. - 83. * a, 88. - 39. * a, 255. - 44. * a]
                    };
                    for k in 0..3 {
                        rgb[k] += pixel[k]
                    }
                }
            }
            for component in rgb {
                raw.push((component / coverage.max(1) as f32).round() as u8)
            }
            raw.push((255 * coverage / (samples * samples)) as u8)
        }
    }
    raw
}
