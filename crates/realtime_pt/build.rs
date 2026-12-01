#[path = "../../../laser-engine/crates/atmosphere/table_build.rs"]
mod table_build;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    for (name, width, height, bits) in [
        ("earth-source", 3200, 240, 16),
        ("earth-mean", 160, 40, 32),
        ("earth-high", 800, 21, 32),
        ("earth-ground", 160, 1, 32),
        ("earth-tau", 512, 128, 16),
    ] {
        table_build::pack(name, width, height, bits, &out)?;
    }
    mc_rt_surface::compile_ray_programs(
        "shaders/path_trace.slang",
        &[
            (atmosphere::SHADER_DIR, "atmosphere_sampling"),
            (offline_pt::SHADER_DIR, "offline_pt"),
            (mers::SHADER_DIR, "mers"),
            (laser_engine::openpbr::SHADER_DIR, "api"),
            (laser_engine::color::SHADER_DIR, "color"),
            (laser_engine::light_tree::SHADER_DIR, "light_tree"),
            (laser_engine::pt::SHADER_DIR, "pt"),
            (laser_engine::shader_math::SHADER_DIR, "math"),
            (laser_engine::sampling::SHADER_DIR, "sampling"),
            (laser_engine::brdf::SHADER_DIR, "brdf"),
        ],
        true,
    )
}
