use super::{Result, TriangleInstance, TriangleScene, create_dispatch};
use pre_trace::Params;
use std::{collections::BTreeSet, fs, path::Path, sync::atomic::Ordering};
use winit::dpi::PhysicalSize;

/// 已解码的首命中回放输入。
pub struct ReplayScene {
    pub camera: [[f32; 4]; 4],
    pub sun: [f32; 3],
    pub extent: [u32; 2],
    pub triangles: Vec<[[f32; 4]; 3]>,
    pub instances: Vec<TriangleInstance>,
    pub storage: Vec<u8>,
}

/// 渲染各诊断视图并将像素与命中记录写入输出目录。
pub fn replay(capture: ReplayScene, width: u32, validate: bool, output: &Path) -> Result<()> {
    let height = u32::try_from(
        u64::from(width) * u64::from(capture.extent[1]) / u64::from(capture.extent[0]),
    )?;
    let mut dispatch = create_dispatch(
        PhysicalSize::new(width, height),
        validate,
        TriangleScene {
            triangles: &capture.triangles,
            storage: &capture.storage,
        },
        &capture.instances,
        None,
    )?;
    let [x, y, z] = capture.sun;
    let mut params = Params {
        camera: capture.camera,
        sun: [x, y, z, 0.],
        view: [0; 4],
    };
    fs::create_dir_all(output)?;
    println!(
        "{} region instances, {} triangles",
        capture.instances.len(),
        capture.triangles.len()
    );
    let (w, h) = dispatch.extent();
    for (mode, name) in [
        "first-hit",
        "instance",
        "material",
        "uv",
        "normal",
        "shadow",
        "hit",
    ]
    .into_iter()
    .enumerate()
    {
        params.view[0] = mode as u32;
        dispatch.submit(bytemuck::bytes_of(&params))?;
        let bytes = dispatch.read_hdr()?;
        let pixels = bytes
            .chunks_exact(16)
            .map(bytemuck::pod_read_unaligned::<[f32; 4]>);
        if name == "hit" {
            let mut material_ids = BTreeSet::new();
            let mut hits = 0;
            for [instance, material, primitive, distance] in pixels {
                if distance > 0. {
                    let region = capture
                        .instances
                        .get(instance as usize)
                        .ok_or("invalid hit instance")?;
                    if primitive as usize >= region.triangles.len() {
                        return Err("invalid hit primitive".into());
                    }
                    hits += 1;
                    material_ids.insert(material as u32);
                }
            }
            println!(
                "{hits}/{} pixels hit, {} visible materials",
                w * h,
                material_ids.len()
            );
            fs::write(output.join("hit.rgba32fle"), bytes)?;
        } else {
            let rgba: Vec<_> = pixels
                .flat_map(|p| p.map(|v| (v.clamp(0., 1.) * 255.).round() as u8))
                .collect();
            laser_engine::capture::write_png(&output.join(format!("{name}.png")), w, h, &rgba)?;
        }
    }
    drop(dispatch);
    if laser_engine::vulkan::VALIDATION_ERRORS.load(Ordering::Relaxed) != 0 {
        return Err("Vulkan validation errors".into());
    }
    Ok(())
}
