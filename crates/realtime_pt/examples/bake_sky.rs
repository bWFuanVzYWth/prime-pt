//! 用引擎的八阶 Earth 求解器烘焙地形高度范围内的天空和太阳光学深度。
//! cargo run --release -p realtime_pt --features bake-sky --example bake_sky
use atmosphere::{
    View,
    gpu::{Atmosphere, Context},
};
use laser_compute::Image;
use std::{error::Error, fs, path::Path};

#[path = "../src/earth_grid.rs"]
mod grid;
use grid::*;
// 三个 chart 单独重采样，避免穿过球形地平线插值。
fn sky_slice(sky: &Atmosphere, image: &[u8], out: &mut Vec<u8>) {
    let map = &sky.sky_mapping()[12..];
    for (chart, (start, end)) in [(0, 96), (96, 192), (192, 256)].into_iter().enumerate() {
        let rows = &map[start..end];
        for j in 0..ROWS {
            let t = j as f32 / (ROWS - 1) as f32;
            let t = match chart {
                1 => t * t,
                2 => 1. - (1. - t) * (1. - t),
                _ => t,
            };
            let angle = rows[0][1] + t * (rows[rows.len() - 1][1] - rows[0][1]);
            let y = rows
                .partition_point(|v| v[1] < angle)
                .saturating_sub(1)
                .min(rows.len() - 2);
            let fy = ((angle - rows[y][1]) / (rows[y + 1][1] - rows[y][1])).clamp(0., 1.);
            for i in 0..WIDTH {
                let x = i as f32 * 255. / (WIDTH - 1) as f32;
                let ix = (x as usize).min(254);
                for c in 0..3 {
                    let fetch = |x: usize, y: usize| {
                        let o = ((start + y) * 256 + x) * 16 + c * 4;
                        f32::from_le_bytes(image[o..o + 4].try_into().unwrap())
                    };
                    let at = |y| fetch(ix, y) + (x - ix as f32) * (fetch(ix + 1, y) - fetch(ix, y));
                    let value = at(y) + fy * (at(y + 1) - at(y));
                    assert!(value.is_finite());
                    out.extend_from_slice(&half::f16::from_f32(value).to_le_bytes());
                }
                out.extend_from_slice(&[0; 2]);
            }
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
    fs::create_dir_all(&target)?;
    let (ctx, _) = pollster::block_on(Context::headless(Default::default()))?;
    let mut sky = Atmosphere::new(&ctx)?;
    let mut encoder = ctx.encoder();
    sky.initialize(&mut encoder)?;
    ctx.submit_and_wait(encoder)?;
    sky.release_initialization();
    let tau = Image::from_texture(sky.bindings().optical_depth.clone())?.download(&ctx)?;
    let mut out = Vec::new();
    for height in HEIGHTS {
        for degrees in ELEVATIONS {
            let (s, c) = degrees.to_radians().sin_cos();
            sky.prepare(View {
                altitude_km: height,
                sun_direction: [0., s, c],
                ..Default::default()
            })?;
            let mut encoder = ctx.encoder();
            sky.record_into(&mut encoder);
            ctx.submit_and_wait(encoder)?;
            let image = Image::from_texture(sky.bindings().sky.clone())?.download(&ctx)?;
            sky_slice(&sky, &image, &mut out);
        }
    }
    fs::write(target.join("earth-sky.le"), out)?;
    fs::write(target.join("earth-tau.le"), tau)?;
    Ok(())
}
