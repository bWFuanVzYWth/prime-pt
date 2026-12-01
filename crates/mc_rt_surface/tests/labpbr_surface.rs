use std::{env, path::Path, process::Command};

#[test]
fn labpbr_reflection_color_is_reinterpreted_only_for_the_thin_lobe() {
    let output_dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(output_dir).unwrap();
    let executable = output_dir.join(format!(
        "labpbr-surface-{}{}",
        std::process::id(),
        env::consts::EXE_SUFFIX
    ));
    let compilation = Command::new(env::var_os("SLANGC").unwrap_or_else(|| "slangc".into()))
        .args([
            "-O3",
            "tests/thin_subsurface.slang",
            "-I",
            mc_rt_surface::SHADER_DIR,
            "-I",
            laser_engine::openpbr::SHADER_DIR,
            "-I",
            laser_engine::shader_math::SHADER_DIR,
            "-target",
            "exe",
            "-o",
        ])
        .arg(&executable)
        .output()
        .expect("compile Slang material test");
    assert!(
        compilation.status.success(),
        "{}",
        String::from_utf8_lossy(&compilation.stderr)
    );
    let status = Command::new(&executable)
        .status()
        .expect("run material test");
    assert!(status.success(), "LabPBR adapter {status}");
}
