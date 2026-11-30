use super::{Renderer, Result, empty_scene};
use laser_engine::vulkan::{RayDispatch, Translation};
use std::{fs, path::Path};
use winit::dpi::PhysicalSize;

/// 一个捕获 region 的局部 quad 和与游戏相同的按列打包的命中属性。
pub struct ReplayRegion {
    pub positions: Vec<[[f32; 3]; 4]>,
    pub attributes: Vec<u32>,
    pub offset: [f32; 3],
}

/// 捕获文件解码后的静态场景。图集像素按 RGBA8 紧密排列。
pub struct ReplayScene {
    pub camera: [[f32; 4]; 4],
    pub extent: [u32; 2],
    pub atlas_size: [u32; 2],
    pub atlas: Vec<u8>,
    pub regions: Vec<ReplayRegion>,
}

/// 使用游戏管线渲染一帧，将最终颜色按 PNG 行序读回。
pub fn replay(
    mode: Renderer,
    capture: ReplayScene,
    width: u32,
    validate: bool,
    output: &Path,
) -> Result<()> {
    if width == 0 || capture.extent.contains(&0) {
        return Err("empty replay extent".into());
    }
    let height = u32::try_from(
        u64::from(width) * u64::from(capture.extent[1]) / u64::from(capture.extent[0]),
    )?;
    let (program, any_hit) = mode.program();
    let mut dispatch = RayDispatch::new_instanced(
        None,
        PhysicalSize::new(width, height),
        validate,
        empty_scene(),
        &[],
        program,
        Some(any_hit),
        mode.uniform_bytes(),
        mode.output(),
    )?;
    let [w, h] = capture.atlas_size;
    dispatch.set_shared_atlas(w, h, &capture.atlas)?;
    let mut geometries = Vec::with_capacity(capture.regions.len());
    let mut placements = Vec::with_capacity(capture.regions.len());
    for region in capture.regions {
        let count = region.positions.len();
        if count == 0
            || region.attributes.first().copied() != Some(u32::try_from(count)?)
            || region.attributes.len() < 1 + 9 * count
        {
            return Err("invalid quad attribute buffer".into());
        }
        placements.push(Translation {
            template: geometries.len().try_into()?,
            offset: region.offset,
        });
        geometries.push(dispatch.build_quads_with_opacity(
            &region.positions,
            bytemuck::cast_slice(&region.attributes),
            mode.opaque_quads(&region.attributes[1..=region.positions.len()]),
        )?);
    }
    dispatch.replace_translations(&geometries.iter().collect::<Vec<_>>(), &placements)?;
    let uniforms = mode.uniforms(capture.camera, [0.5, 1., 0.8, 0.8, 0.6, 0.6]);
    dispatch.submit(uniforms.bytes())?;
    let pixels = dispatch.read_display()?;
    dispatch.close()?;
    let stride = width as usize * 4;
    let png = pixels
        .rchunks_exact(stride)
        .flatten()
        .copied()
        .collect::<Vec<_>>();
    fs::create_dir_all(output)?;
    laser_engine::capture::write_png(
        &output.join("first-hit.png"),
        width as usize,
        height as usize,
        &png,
    )?;
    Ok(())
}
