use super::{
    Renderer, Result, empty_scene,
    geometry::{CUTOUT, OVERLAY, TILED, TRANSLUCENT},
};
use laser_engine::vulkan::{RayDispatch, RayFeatures, Translation};
use std::time::Duration;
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
    /// Earth 使用绝对相机 Y。None 为光学测试使用的固定半球光源。
    pub world_y: Option<f32>,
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
        if flags & (TILED | OVERLAY) != TILED || flags & (CUTOUT | TRANSLUCENT) == 0 {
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
    replay_with_presets(
        mode, capture, width, validate, output, requested, None, [0; 2],
    )
}

/// 使用同代图集目录和两个动画时钟回放带 MERS 的场景。
pub fn replay_with_presets(
    mode: Renderer,
    capture: ReplayScene,
    width: u32,
    validate: bool,
    output: &Path,
    requested: RayFeatures,
    atlas: Option<&mers::Atlas>,
    ticks: [u32; 2],
) -> Result<()> {
    if width == 0 || capture.extent.contains(&0) {
        return Err("empty replay extent".into());
    }
    let height = u32::try_from(
        u64::from(width) * u64::from(capture.extent[1]) / u64::from(capture.extent[0]),
    )?;
    let (mut dispatch, uniforms) = prepare(
        mode,
        capture,
        [width, height],
        validate,
        requested,
        atlas,
        ticks,
        false,
        false,
        None,
    )?;
    dispatch.submit(uniforms.bytes())?;
    let path = output.join(match mode {
        Renderer::RealtimePt => "path-trace.png",
        Renderer::VanillaRt => "first-hit.png",
    });
    write_image(dispatch, [width, height], &path)
}

/// 固定视角的完整采样数与围栏确认的累积耗时。建场、预热、读回和编码单独进行。
pub struct RenderStats {
    pub samples: u32,
    pub elapsed: Duration,
}

/// 以完整的每像素样本推进生产 Realtime PT，在 GPU 线性浮点图像上累积。
/// 根据已完成的样本耗时决定是否还能提交下一样本，至少渲染一遍。
pub fn render_accumulated(
    capture: ReplayScene,
    atlas: &mers::Atlas,
    budget: Duration,
    validate: bool,
    output: &Path,
) -> Result<RenderStats> {
    let mut session = super::OffscreenPt::new(capture, atlas, validate)?;
    let stats = session.render(Default::default(), budget)?;
    session.save(output)?;
    session.close()?;
    Ok(stats)
}

pub(super) fn prepare(
    mode: Renderer,
    capture: ReplayScene,
    [width, height]: [u32; 2],
    validate: bool,
    requested: RayFeatures,
    atlas: Option<&mers::Atlas>,
    ticks: [u32; 2],
    accumulate: bool,
    rr: bool,
    custom_raygen: Option<&[u8]>,
) -> Result<(Box<RayDispatch>, super::Uniforms)> {
    prepare_with_programs(
        mode,
        capture,
        [width, height],
        validate,
        requested,
        atlas,
        ticks,
        accumulate,
        rr,
        custom_raygen.map(|raygen| ReplayShaders::Pt { raygen, miss: None }),
        None,
        None,
    )
}

/// 离屏变体仅借用至管线创建结束；环境 miss 必须与 raygen 的波长包配置一致。
#[derive(Clone, Copy)]
pub(super) enum ReplayShaders<'a> {
    Sampling(super::SamplingStrategies),
    Pt {
        raygen: &'a [u8],
        miss: Option<&'a [u8]>,
    },
    #[cfg(feature = "vcm")]
    Vcm(&'a super::offscreen::VcmSetup),
}

pub(super) fn prepare_with_programs(
    mode: Renderer,
    capture: ReplayScene,
    [width, height]: [u32; 2],
    validate: bool,
    requested: RayFeatures,
    atlas: Option<&mers::Atlas>,
    ticks: [u32; 2],
    accumulate: bool,
    rr: bool,
    custom: Option<ReplayShaders<'_>>,
    overrides: Option<(&[u8], [&[u8]; 3])>,
    callables: Option<&[laser_engine::vulkan::CallableShader<'_>]>,
) -> Result<(Box<RayDispatch>, super::Uniforms)> {
    let (custom_raygen, custom_miss) = match custom {
        Some(ReplayShaders::Pt { raygen, miss }) => (Some(raygen), miss),
        _ => (None, None),
    };
    let key_atlas = atlas.filter(|_| mode == Renderer::RealtimePt);
    let mut keys = Vec::new();
    for region in &capture.regions {
        keys.extend(super::geometry::material_keys(
            region.positions.len(),
            &region.attributes,
            key_atlas,
            &region.emission,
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
    let sampling = match custom {
        Some(ReplayShaders::Sampling(strategy)) => Some(strategy.constants()),
        _ => None,
    };
    let view_fog = mode == Renderer::RealtimePt
        && (custom.is_none() || sampling.is_some())
        && capture.world_y.is_some();
    let mut dispatch = match custom {
        #[cfg(feature = "vcm")]
        Some(ReplayShaders::Vcm(setup)) => {
            let (program, camera, any_hit, probe) = realtime_pt::vcm_program();
            let probe_stages = [probe, program.miss, program.closest_hit];
            let variants = program
                .with_hit_constants(&constants)
                .specialize_any_hit_prefix(super::DecodeKey::UV_CONSTANTS);
            let mut variants = setup.cache.configure(variants, &camera);
            let probes = setup.params.probe_count;
            if probes > 0 {
                let width = probes.min(1024);
                variants = variants
                    .with_pre_trace_pass(Some(probe_stages))
                    .with_pre_trace_extent(width, probes.div_ceil(width));
            }
            let mut gpu = Box::new(RayDispatch::new_instanced(
                None,
                PhysicalSize::new(width, height),
                validate,
                empty_scene(),
                &[],
                variants,
                Some(any_hit),
                size_of_val(&setup.params),
                mode.output(false),
            )?);
            gpu.allocate_shader_history(setup.bytes)?;
            gpu
        }
        _ => Box::new(RayDispatch::new_instanced_with_features(
            None,
            PhysicalSize::new(width, height),
            validate,
            empty_scene(),
            &[],
            mode.uniform_bytes(),
            mode.output(rr),
            requested,
            custom_raygen.is_none() && mode.program(RayFeatures::default()).0.debug_info,
            |enabled| {
                eprintln!(
                    "Ray tracing features: OMM={}, SER={}",
                    enabled.opacity_micromap, enabled.shader_reorder
                );
                let (mut program, any_hit) = mode.program(enabled);
                if let Some(values) = &sampling {
                    program.specialization = values;
                }
                if accumulate {
                    program.closest_hit = realtime_pt::ACCUMULATED_HIT;
                    program.raygen = realtime_pt::accumulated_raygen(
                        enabled.opacity_micromap,
                        enabled.shader_reorder,
                    );
                }
                if rr {
                    program.raygen = realtime_pt::rr_raygen(
                        enabled.opacity_micromap,
                        enabled.shader_reorder,
                        accumulate,
                    );
                }
                if let Some((raygen, _)) = overrides {
                    program.raygen = raygen;
                }
                let program = laser_engine::vulkan::RayProgram {
                    callables: callables.unwrap_or(program.callables),
                    raygen: custom_raygen.unwrap_or(program.raygen),
                    miss: custom_miss.unwrap_or(program.miss),
                    debug_info: custom_raygen.is_none() && program.debug_info,
                    ..program
                };
                (
                    program
                        .with_hit_constants(&constants)
                        .with_miss_constants(sampling.as_ref().map_or(&[], |values| &values[..1]))
                        .with_guide_stages(rr.then(|| {
                            overrides.map_or_else(
                                || realtime_pt::optical_guides(enabled.opacity_micromap),
                                |(_, guides)| guides,
                            )
                        }))
                        .with_pre_trace_pass(view_fog.then(|| {
                            realtime_pt::view_fog(enabled.opacity_micromap, accumulate, rr)
                        }))
                        .specialize_any_hit_prefix(super::DecodeKey::UV_CONSTANTS),
                    Some(any_hit),
                )
            },
        )?),
    };
    let [w, h] = capture.atlas_size;
    if mode == super::Renderer::RealtimePt {
        realtime_pt::initialize_tables(&mut dispatch)?;
        if view_fog {
            dispatch.initialize_atmosphere()?;
        }
        dispatch.set_circular_bloom(true)?;
    }
    if atlas.is_some_and(|a| a.block_size() != [w, h]) {
        return Err("preset and color atlas sizes differ".into());
    }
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
                    let coverage = catalog.prepare(uv, 1, sided, limits);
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
        let geometry = super::geometry::build_static_quads_with_presets(
            mode,
            &mut dispatch,
            &keys,
            atlas,
            region.positions,
            region.attributes,
            indices,
            region.emission,
            None,
        )?;
        if let Some(geometry) = geometry {
            placements.push(Translation {
                template: geometries.len().try_into()?,
                offset: region.offset,
            });
            geometries.push(geometry);
        }
    }
    dispatch.replace_translations(&geometries.iter().collect::<Vec<_>>(), &placements)?;
    let mut uniforms = mode.uniforms(
        capture.camera,
        [0.5, 1., 0.8, 0.8, 0.6, 0.6],
        capture.sun,
        0,
    );
    if let super::Uniforms::Path(p) = &mut uniforms {
        let snapshot;
        let aliases = match atlas.map(mers::Atlas::emitter_tables) {
            Some(data) if !data.is_empty() => data,
            _ => {
                snapshot = mers::snapshot_alias([w, h], &capture.atlas, atlas)?;
                &snapshot
            }
        };
        (p.materials, p.alias_offset) = super::upload_resources(&mut dispatch, atlas, aliases)?;
        p.air = match capture.world_y {
            Some(y) => realtime_pt::Air::earth(&mut dispatch, y, p.sun)?,
            None => realtime_pt::Air::simple(p.sun),
        };
        p.has_materials = u32::from(atlas.is_some());
        p.atlas_ticks = ticks;
    }
    Ok((dispatch, uniforms))
}

fn write_image(
    mut dispatch: Box<RayDispatch>,
    [width, height]: [u32; 2],
    path: &Path,
) -> Result<()> {
    let pixels = dispatch.read_display()?;
    dispatch.close()?;
    save_display(&pixels, [width, height], path)
}

pub(super) fn save_display(pixels: &[u8], [width, height]: [u32; 2], path: &Path) -> Result<()> {
    let stride = width as usize * 4;
    let png = pixels
        .rchunks_exact(stride)
        .flatten()
        .copied()
        .collect::<Vec<_>>();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    laser_engine::capture::write_png(path, width as usize, height as usize, &png)?;
    Ok(())
}
