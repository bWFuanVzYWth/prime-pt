//! 光子工作区与统一参数。静态回放和游戏快照共用同一套阶段及地址布局。
use super::Result;
use glam::{Vec3, Vec4};
use laser_engine::vulkan::{self, Error, QueryLimits, RayProgramVariants};

#[derive(Default, Clone, Copy)]
pub(super) struct Budget {
    pub paths: Option<u32>,
    pub probes: Option<u32>,
}

// 每 32 条光路一条探测路径，探测数组向上补齐到完整的 16 点组。
impl Budget {
    fn plan(
        self,
        storage: u64,
        invocations: u32,
        fits: impl Fn(u32, u64) -> bool,
    ) -> vulkan::Result<(u32, u32)> {
        let stride = (vcm::Cache::SLOT_BYTES + 32) * u64::from(vcm::DEFAULT_PATH_VERTICES);
        let probes = |paths: u32| self.probes.unwrap_or_else(|| paths.div_ceil(512) * 16);
        // 两个入口按每行至多 1024 个线程派发。
        let dispatch_limit = if invocations < 1024 {
            invocations
        } else {
            invocations / 1024 * 1024
        };
        let max = (storage.min(u64::from(u32::MAX)) / stride) as u32;
        let max = max.min(dispatch_limit);
        let valid = |n: u32| {
            n <= max
                && fits(
                    n * vcm::DEFAULT_PATH_VERTICES,
                    stride * u64::from(n) + 16 * u64::from(probes(n)),
                )
        };
        let paths = if let Some(n) = self.paths {
            if n < 256 || !valid(n) {
                return Err(Error::InvalidInput(
                    "VCM light paths exceed device budget or below 256",
                ));
            }
            n
        } else if valid(max) {
            max
        } else {
            let mut lo = 0;
            let mut hi = max;
            while hi - lo > 1 {
                let mid = lo + (hi - lo) / 2;
                if valid(mid) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            lo
        };
        if paths < 256 {
            return Err(Error::InvalidInput("insufficient VCM workspace"));
        }
        let probes = probes(paths);
        if probes > paths || !probes.is_multiple_of(16) {
            return Err(Error::InvalidInput(
                "VCM probes must be a multiple of 16 and at most the light path count",
            ));
        }
        Ok((paths, probes))
    }
}

/// 不影响缓存和抽样的离屏输出筛选。两个标志可以组合。
#[derive(Clone, Copy, Default)]
pub struct VcmDiagnostics {
    /// RGB 分别输出太阳、局部灯合并次数和路径命中率。
    pub counts: bool,
    /// 只输出光侧经至少一次纯离散散射后直接合并的贡献，排除连接与相机直达光。
    pub caustics: bool,
}

pub(super) struct VcmSetup {
    cache: vcm::Cache,
    pub params: VcmParams,
    pub bytes: u64,
}

/// 与 materials.slang 的 OFFLINE_PHOTONS 布局一致。
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(super) struct VcmParams {
    iteration: vcm::Iteration,
    center: [f32; 3],
    probe_count: u32,
    extent: [f32; 3],
    diagnostics: u32,
    scene: voxel_pt::Params,
}

impl VcmSetup {
    pub(super) fn new(
        limits: QueryLimits<'_>,
        budget: Budget,
        diagnostics: VcmDiagnostics,
        vertices: impl IntoIterator<Item = [f32; 3]>,
    ) -> vulkan::Result<Self> {
        let (paths, probes) =
            budget.plan(limits.storage_bytes, limits.invocations, |count, bytes| {
                limits.fits(count, bytes)
            })?;
        let cache = vcm::Cache::new(paths, vcm::DEFAULT_PATH_VERTICES, vertices)?;
        // 连接区存法线与 IOR，另给每槽留两个 float4 的材质，每条探测路径一个 float4。
        let bytes = cache.workspace_bytes()
            + 32 * u64::from(paths) * u64::from(vcm::DEFAULT_PATH_VERTICES)
            + 16 * u64::from(probes);
        eprintln!("VCM: {paths} light paths, {probes} camera probes, {bytes} workspace bytes");
        let [lo, hi] = cache.bounds().map(Vec3::from_array);
        let params = VcmParams {
            iteration: cache.iteration(),
            center: ((hi + lo) * 0.5).to_array(),
            probe_count: probes,
            extent: ((hi - lo) * 0.5).to_array(),
            diagnostics: u32::from(diagnostics.counts) | (u32::from(diagnostics.caustics) << 1),
            scene: bytemuck::Zeroable::zeroed(),
        };
        Ok(Self {
            cache,
            params,
            bytes,
        })
    }

    pub(super) fn program<'a>(
        &self,
        constants: &'a [[u32; 4]],
    ) -> (RayProgramVariants<'a>, &'static [u8]) {
        let (program, camera, any_hit, probe) = voxel_pt::vcm_program();
        let probe_stages = [probe, program.miss, program.closest_hit];
        let variants = program
            .with_hit_constants(constants)
            .specialize_any_hit_prefix(super::DecodeKey::UV_CONSTANTS);
        let mut variants = self.cache.configure(variants, camera);
        let probes = self.params.probe_count;
        if probes > 0 {
            let width = probes.min(1024);
            variants = variants
                .with_pre_trace_pass(Some(probe_stages))
                .with_pre_trace_extent(width, probes.div_ceil(width));
        }
        (variants, any_hit)
    }
}
impl VcmParams {
    pub(super) fn project(&mut self, camera: voxel_surface::Camera, height: u32) -> Result<()> {
        let [eye, forward, _, up] = camera.map(|x| Vec4::from_array(x).truncate());
        self.iteration.set_pixel_radius(
            eye.to_array(),
            forward.to_array(),
            2. * up.length() / height as f32,
        )?;
        Ok(())
    }

    #[cfg(feature = "offscreen")]
    pub(super) fn set_dispersion(&mut self, enabled: bool) {
        const FIXED_IOR: u32 = 1 << 2;
        self.diagnostics = (self.diagnostics & !FIXED_IOR) | if enabled { 0 } else { FIXED_IOR };
    }

    pub(super) fn sample(&mut self, scene: voxel_pt::Params) {
        self.iteration.frame = [scene.frame, scene.max_path_rays, 0, scene.seed];
        self.scene = scene;
    }
}

impl super::LiveRenderer {
    pub(super) fn begin_vcm(&mut self, eye: [f32; 4]) -> Result<()> {
        // 太阳发射平面覆盖已发布地形，在相机周围给动态模型留出空间。
        let [lo, hi] = self.terrain_bounds;
        let bounds = [
            std::array::from_fn(|i| lo[i].min(eye[i]) - 64.),
            std::array::from_fn(|i| hi[i].max(eye[i]) + 64.),
        ];
        let setup = VcmSetup::new(
            self.dispatch()?.query_limits()?,
            Budget::default(),
            VcmDiagnostics::default(),
            bounds,
        )?;
        let constants: Vec<_> = self
            .hit_keys
            .iter()
            .copied()
            .map(super::DecodeKey::constants)
            .collect();
        let (program, any_hit) = setup.program(&constants);
        let gpu = self.dispatch()?;
        gpu.begin_query_pipeline(
            program,
            Some(any_hit),
            laser_engine::drt::DisplayTransform::PrimeDrt,
            size_of::<VcmParams>(),
            setup.bytes,
        )?;
        eprintln!(
            "VCM snapshot: {} MiB workspace + RTNN",
            (setup.bytes + gpu.aabb_query_bytes()) >> 20
        );
        self.vcm = Some(setup.params);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_budget_includes_materials_and_last_probe_group() {
        let max = u64::from(u32::MAX);
        let fits = |_: u32, bytes: u64| bytes <= max;
        let plan = Budget::default().plan(max, u32::MAX, fits).unwrap();
        assert_eq!(plan, (7_450_073, 232_816));
        assert!(
            Budget {
                paths: Some(plan.0 + 1),
                probes: None
            }
            .plan(max, u32::MAX, fits)
            .is_err()
        );
        assert_eq!(
            Budget {
                paths: None,
                probes: Some(0)
            }
            .plan(max, u32::MAX, fits)
            .unwrap(),
            (7_456_540, 0)
        );
    }

    #[test]
    fn respects_padded_dispatch_and_query_limits_without_truncating_explicit_counts() {
        let limit = |slots: u32, _| slots <= 4 * 1500;
        let plan = |paths, probes, threads| Budget { paths, probes }.plan(1 << 30, threads, limit);
        assert_eq!(plan(None, None, 2047).unwrap(), (1024, 32));
        assert_eq!(plan(None, None, 2048).unwrap(), (1500, 48));
        assert_eq!(plan(Some(513), None, 1024).unwrap(), (513, 32));
        assert!(plan(Some(1501), None, 2048).is_err());
        assert!(plan(None, Some(17), 2048).is_err());
        assert!(plan(Some(256), Some(272), 2048).is_err());
        assert!(plan(None, None, 255).is_err());
    }
}
