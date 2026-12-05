fn main() -> Result<(), Box<dyn std::error::Error>> {
    mc_rt_surface::compile_ray_programs(
        "shaders/path_trace.slang",
        &[
            (atmosphere::SHADER_DIR, "atmosphere_sampling"),
            (atmosphere::SHADER_DIR, "atmosphere_volume"),
            (atmosphere::SHADER_DIR, "atmosphere_view_fog"),
            (atmosphere::SHADER_DIR, "atmosphere_spectrum"),
            (offline_pt::SHADER_DIR, "offline_pt"),
            (mers::SHADER_DIR, "mers"),
            (laser_engine::openpbr::SHADER_DIR, "api"),
            (laser_engine::color::SHADER_DIR, "color"),
            (laser_engine::color::SHADER_DIR, "rgb_spectrum"),
            (laser_engine::color::SHADER_DIR, "visible_wavelengths"),
            (laser_engine::light_tree::SHADER_DIR, "light_tree"),
            (laser_engine::pt::SHADER_DIR, "pt"),
            (laser_engine::shader_math::SHADER_DIR, "math"),
            (laser_engine::sampling::SHADER_DIR, "sampling"),
            (laser_engine::brdf::SHADER_DIR, "brdf"),
        ],
        true,
    )
}
