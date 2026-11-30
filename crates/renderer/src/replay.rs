use super::{
    Renderer, Result, empty_scene,
    geometry::{OVERLAY, TILED, TRANSLUCENT},
};
use laser_engine::vulkan::{RayDispatch, RayFeatures, Translation};
use std::{collections::BTreeMap, fs, path::Path};
use winit::dpi::PhysicalSize;

/// 一个捕获 region 的局部 quad 和与游戏相同的按列打包的命中属性。
pub struct ReplayRegion {
    pub positions: Vec<[[f32; 3]; 4]>,
    pub attributes: Vec<u32>,
    /// 每个 quad 的线性发光强度，空列表示整区块不发光。
    pub emission: Vec<f32>,
    pub offset: [f32; 3],
}

/// 捕获文件解码后的静态场景。图集像素按 RGBA8 紧密排列。
pub struct ReplayScene {
    pub sun: [f32; 3],
    pub camera: [[f32; 4]; 4],
    pub extent: [u32; 2],
    pub atlas_size: [u32; 2],
    pub atlas: Vec<u8>,
    pub regions: Vec<ReplayRegion>,
}

// 回放可替换图集。只对带包络的固定矩形按快照像素重建上下界，每种纹素矩形仅扫描一次。
fn refresh_alpha_bounds(
    region: &mut ReplayRegion,
    extent: [u32; 2],
    rgba: &[u8],
    cache: &mut BTreeMap<[u32; 4], u32>,
) {
    let n = region.positions.len();
    let (flags, rest) = region.attributes[1..].split_at_mut(n);
    let (uv, rules) = rest.split_at_mut(8 * n);
    for (&flags, record) in flags.iter().zip(uv.chunks_exact(8)) {
        if flags & (TILED | OVERLAY | TRANSLUCENT) != TILED | TRANSLUCENT {
            continue;
        }
        // static_decode_keys 已验证所有被引用规则的长度和形状。
        let rule = &mut rules[record[0] as usize..];
        if rule[0] != 0 || rule[1] & 2 == 0 || rule[1] >> 8 == 0 {
            continue;
        }
        let [a, b] = [rule[2], rule[3]];
        let (x, u) = (a & 65535, b & 65535);
        let (y, v) = (a >> 16, b >> 16);
        let rect = [x.min(u), y.min(v), x.max(u), y.max(v)];
        let bounds = cache.entry(rect).or_insert_with(|| {
            let [left, top, right, bottom] = rect;
            if right > extent[0] || bottom > extent[1] || left == right || top == bottom {
                return 0;
            }
            let mut min = 255u8;
            let mut max = 0u8;
            for row in top..bottom {
                let base = row as usize * extent[0] as usize;
                for p in
                    rgba[(base + left as usize) * 4..(base + right as usize) * 4].chunks_exact(4)
                {
                    min = min.min(p[3]);
                    max = max.max(p[3]);
                }
            }
            u32::from(min) << 8 | u32::from(255 - max) << 16
        });
        rule[1] = (rule[1] & 7) | *bounds;
    }
}

/// 使用游戏管线渲染一帧，将最终颜色按 PNG 行序读回。
pub fn replay(
    mode: Renderer,
    capture: ReplayScene,
    width: u32,
    validate: bool,
    output: &Path,
    requested: RayFeatures,
) -> Result<()> {
    if width == 0 || capture.extent.contains(&0) {
        return Err("empty replay extent".into());
    }
    let height = u32::try_from(
        u64::from(width) * u64::from(capture.extent[1]) / u64::from(capture.extent[0]),
    )?;
    let mut keys = Vec::new();
    for region in &capture.regions {
        keys.extend(super::static_decode_keys(
            region.positions.len(),
            &region.attributes,
        )?);
    }
    if keys.is_empty() {
        keys.push(super::DecodeKey::BLOCK);
    }
    keys.sort_unstable();
    keys.dedup();
    let constants: Vec<_> = keys
        .iter()
        .copied()
        .map(super::DecodeKey::constants)
        .collect();
    let mut dispatch = RayDispatch::new_instanced_with_features(
        None,
        PhysicalSize::new(width, height),
        validate,
        empty_scene(),
        &[],
        mode.uniform_bytes(),
        laser_engine::vulkan::RayOutput::Rgba8,
        requested,
        mode.program(RayFeatures::default()).0.debug_info,
        |enabled| {
            eprintln!(
                "Ray tracing features: OMM={}, SER={}",
                enabled.opacity_micromap, enabled.shader_reorder
            );
            let (program, any_hit) = mode.program(enabled);
            (
                program.with_hit_constants(&constants).specialize_any_hit(),
                Some(any_hit),
            )
        },
    )?;
    let [w, h] = capture.atlas_size;
    dispatch.set_shared_atlas(w, h, &capture.atlas)?;
    let mut geometries = Vec::with_capacity(capture.regions.len());
    let mut placements = Vec::with_capacity(capture.regions.len());
    let mut regions = capture.regions;
    let mut bounds = BTreeMap::new();
    for region in &mut regions {
        refresh_alpha_bounds(region, [w, h], &capture.atlas, &mut bounds);
    }
    let mut region_indices = vec![Vec::new(); regions.len()];
    if let Some(limits) = dispatch.micromap_limits() {
        let mut catalog = mc_opacity::Catalog::from_rgba([w, h], &capture.atlas)?;
        for (region, indices) in regions.iter_mut().zip(&mut region_indices) {
            let n = region.positions.len();
            let (flags, uvs) = region.attributes[1..1 + 9 * n].split_at_mut(n);
            if !flags.iter().any(|&flags| flags & (1 << 24) != 0) {
                continue;
            }
            for (flags, words) in flags.iter_mut().zip(uvs.chunks_exact(8)) {
                let cutout = *flags & (1 << 24) != 0;
                let sided = *flags & (1 << 25) != 0;
                let translucent = *flags & (1 << 28) != 0;
                let tiled = *flags & (1 << 26) != 0;
                if cutout && !translucent && !tiled {
                    let uv = std::array::from_fn(|i| {
                        [
                            f32::from_bits(words[2 * i]),
                            f32::from_bits(words[2 * i + 1]),
                        ]
                    });
                    let coverage = catalog.prepare(uv, 1, false, limits);
                    if coverage.exact {
                        *flags &= !(1 << 24);
                    }
                    indices.extend(coverage.indices);
                } else {
                    indices.extend(
                        [if cutout || sided || translucent {
                            mc_opacity::UNKNOWN
                        } else {
                            mc_opacity::OPAQUE
                        }; 2],
                    );
                }
            }
        }
        super::upload_opacity(&mut dispatch, catalog.maps())?;
    }
    for (region, indices) in regions.into_iter().zip(region_indices) {
        let groups = super::build_static_quads(
            mode,
            &mut dispatch,
            &keys,
            region.positions,
            region.attributes,
            indices,
            region.emission,
        )?;
        for geometry in groups {
            placements.push(Translation {
                template: geometries.len().try_into()?,
                offset: region.offset,
            });
            geometries.push(geometry);
        }
    }
    dispatch.replace_translations(&geometries.iter().collect::<Vec<_>>(), &placements)?;
    let uniforms = mode.uniforms(
        capture.camera,
        [0.5, 1., 0.8, 0.8, 0.6, 0.6],
        capture.sun,
        0,
    );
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
        &output.join(match mode {
            Renderer::RealtimePt => "path-trace.png",
            Renderer::VanillaRt => "first-hit.png",
        }),
        width as usize,
        height as usize,
        &png,
    )?;
    Ok(())
}
