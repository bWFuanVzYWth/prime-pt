//! 用引擎的八阶 Earth 求解器烘焙与视角无关的散射场和太阳光学深度。
//! cargo run --release -p realtime_pt --features bake-sky --example bake_sky
use atmosphere::gpu::{Atmosphere, Context};
use laser_compute::Image;
use std::{
    error::Error,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

fn main() -> Result<(), Box<dyn Error>> {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
    let (ctx, _) = pollster::block_on(Context::headless(Default::default()))?;
    let mut sky = Atmosphere::new(&ctx)?;
    let mut encoder = ctx.encoder();
    sky.initialize(&mut encoder)?;
    ctx.submit_and_wait(encoder)?;
    sky.release_initialization();
    for (name, texture) in ["source", "mean", "ground", "high", "tau"].into_iter().zip(
        sky.scattering_fields()
            .into_iter()
            .chain([sky.bindings().optical_depth]),
    ) {
        let image = Image::from_texture(texture.clone())?;
        let [width, height, _] = image.extent();
        let bits = if matches!(name, "source" | "tau") {
            16
        } else {
            32
        };
        let mut out = BufWriter::new(File::create(target.join(format!("earth-{name}.txt")))?);
        writeln!(out, "# {width} {height} RGBA{bits}F")?;
        let data = image.download(&ctx)?;
        let size = bits / 8;
        for texel in data.chunks_exact(4 * size) {
            for (i, c) in texel.chunks_exact(size).enumerate() {
                if i != 0 {
                    write!(out, " ")?;
                }
                let v = if bits == 16 {
                    half::f16::from_le_bytes(c.try_into()?).to_f32()
                } else {
                    f32::from_le_bytes(c.try_into()?)
                };
                write!(out, "{v}")?;
            }
            writeln!(out)?;
        }
        out.flush()?;
        eprintln!("{name}: {:?}", image.extent());
    }
    Ok(())
}
