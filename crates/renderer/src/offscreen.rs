use crate::{
    FrameHistory, FrameStatus, GlobalReset, RenderStats, Renderer, ReplayScene, Result, Uniforms,
    replay,
};
use glam::{Quat, Vec3, Vec4};
use laser_engine::vulkan::{RayDispatch, RayFeatures};
use std::{
    num::NonZeroU32,
    path::Path,
    time::{Duration, Instant},
};

/// 每次 render 从空历史开始。轨迹起点相对终点沿相机右侧平移，并绕世界 Y 轴偏航。
#[derive(Clone, Copy)]
pub struct SequenceOptions {
    pub sample_group: u32,
    pub seed: u32,
    pub roulette_start: u32,
    pub reproject: bool,
    pub strafe_blocks: f32,
    pub yaw_degrees: f32,
}

impl Default for SequenceOptions {
    fn default() -> Self {
        Self {
            sample_group: 256,
            seed: 0,
            roulette_start: 2,
            reproject: false,
            strafe_blocks: 0.,
            yaw_degrees: 0.,
        }
    }
}

impl SequenceOptions {
    fn camera(self, mut end: voxel_surface::Camera, phase: f32) -> voxel_surface::Camera {
        if phase >= 1. {
            return end;
        }
        let remaining = 1. - phase;
        let right = Vec4::from_array(end[2]).truncate().normalize();
        let offset = right * (self.strafe_blocks * remaining);
        end[0] = (Vec4::from_array(end[0]) + offset.extend(0.)).to_array();
        let rotation = Quat::from_axis_angle(Vec3::Y, self.yaw_degrees.to_radians() * remaining);
        for axis in &mut end[1..] {
            *axis = (rotation * Vec4::from_array(*axis).truncate())
                .extend(0.)
                .to_array();
        }
        end
    }
}

/// 一代固定场景和分辨率的离屏会话。几何与图集只上传一次，跨序列复用分配。
pub struct OffscreenPt {
    // 回放构建的 GPU 会话在堆上持有，避免多层返回值占满 Windows 主线程栈。
    dispatch: Box<RayDispatch>,
    base: voxel_pt::Params,
    size: [u32; 2],
    history: [u64; 2],
    temporal: FrameHistory,
    rr: bool,
    #[cfg(feature = "vcm")]
    vcm: Option<VcmParams>,
}

/// 不影响缓存和抽样的离屏输出筛选。两个标志可以组合。
#[cfg(feature = "vcm")]
#[derive(Clone, Copy, Default)]
pub struct VcmDiagnostics {
    /// RGB 分别输出太阳、局部灯合并次数和路径命中率。
    pub counts: bool,
    /// 只输出光侧经至少一次纯离散散射后直接合并的贡献，排除连接与相机直达光。
    pub caustics: bool,
}

#[cfg(feature = "vcm")]
pub(super) struct VcmSetup {
    pub cache: vcm::Cache,
    pub params: VcmParams,
    pub bytes: u64,
}

/// 与 materials.slang 的 OFFLINE_PHOTONS 布局一致。
#[cfg(feature = "vcm")]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(super) struct VcmParams {
    iteration: vcm::Iteration,
    center: [f32; 3],
    pub probe_count: u32,
    extent: [f32; 3],
    diagnostics: u32,
    scene: voxel_pt::Params,
}

#[derive(Clone, Copy)]
enum Length {
    Time(Duration),
    Frames(NonZeroU32),
}

impl Length {
    fn step(self, frame: u32, elapsed: Duration, estimate: Duration) -> (f32, bool) {
        match self {
            Self::Frames(n) if frame == n.get() - 1 => (1., true),
            Self::Frames(n) => (frame as f32 / (n.get() - 1) as f32, false),
            Self::Time(budget) if budget.saturating_sub(elapsed) <= estimate.saturating_mul(2) => {
                (1., true)
            }
            Self::Time(budget) => (elapsed.as_secs_f32() / budget.as_secs_f32(), false),
        }
    }
}

impl OffscreenPt {
    /// 创建生产 Realtime PT 的 HDR 输出和静态场景。
    pub fn new(
        capture: ReplayScene,
        atlas: &voxel_material::Atlas,
        validate: bool,
    ) -> Result<Self> {
        Self::create(capture, atlas, validate, false, None, None)
    }

    /// 使用与游戏相同的采样特化和环境 miss。离屏单路径管线不接受首面双 pass。
    pub fn with_sampling(
        capture: ReplayScene,
        atlas: &voxel_material::Atlas,
        validate: bool,
        sampling: super::SamplingStrategies,
    ) -> Result<Self> {
        if sampling.primary_split() {
            return Err("primary split requires the realtime two-pass pipeline".into());
        }
        Self::create(
            capture,
            atlas,
            validate,
            false,
            Some(replay::ReplayShaders::Sampling(sampling)),
            None,
        )
    }

    /// 创建静态 VCM 实验会话。探测条数设为零时使用原始相机中心提议。
    /// 探测与视距雾共用前置 pass，此模式只计算表面传输和环境光。
    #[cfg(feature = "vcm")]
    pub fn new_vcm(
        capture: ReplayScene,
        atlas: &voxel_material::Atlas,
        validate: bool,
        paths: u32,
        probes: u32,
        diagnostics: VcmDiagnostics,
    ) -> Result<Self> {
        if probes > paths || probes % 16 != 0 {
            return Err(
                "VCM probes must be a multiple of 16 and at most the light path count".into(),
            );
        }
        let vertices = capture.regions.iter().flat_map(|region| {
            region
                .positions
                .iter()
                .flatten()
                .map(move |point| std::array::from_fn(|i| point[i] + region.offset[i]))
        });
        let cache = vcm::Cache::new(paths, vcm::DEFAULT_PATH_VERTICES, vertices)?;
        // 连接区存法线与 IOR，另给每槽留两个 float4 的材质，每条探测路径一个 float4。
        let bytes = cache.workspace_bytes()
            + 32 * u64::from(paths) * u64::from(vcm::DEFAULT_PATH_VERTICES)
            + 16 * u64::from(probes);
        if bytes > u64::from(u32::MAX) {
            return Err("VCM material and probe storage exceeds shader address range".into());
        }
        let [lo, hi] = cache.bounds().map(Vec3::from_array);
        let mut iteration = cache.iteration();
        let [eye, forward, _, up] = capture.camera.map(|x| Vec4::from_array(x).truncate());
        iteration.set_pixel_radius(
            eye.to_array(),
            forward.to_array(),
            2. * up.length() / capture.extent[1] as f32,
        )?;
        let params = VcmParams {
            iteration,
            center: ((hi + lo) * 0.5).to_array(),
            probe_count: probes,
            extent: ((hi - lo) * 0.5).to_array(),
            diagnostics: u32::from(diagnostics.counts) | (u32::from(diagnostics.caustics) << 1),
            scene: bytemuck::Zeroable::zeroed(),
        };
        let setup = VcmSetup {
            cache,
            params,
            bytes,
        };
        Self::create(
            capture,
            atlas,
            validate,
            false,
            Some(replay::ReplayShaders::Vcm(&setup)),
            None,
        )
    }

    /// 创建使用 DLSS RR 性能档的离屏 PT 会话。
    /// # Safety
    /// 调用方独占进程的 Streamline 生命周期，直到此会话关闭。
    pub unsafe fn new_rr(
        capture: ReplayScene,
        atlas: &voxel_material::Atlas,
        validate: bool,
    ) -> Result<Self> {
        Self::create(capture, atlas, validate, true, None, None)
    }

    /// 离屏比较使用调用方独占的 raygen 字节码；只借用至管线创建结束，不改变材质 payload。
    /// 保留默认 miss；改变波长包配置时须用 `with_spectral_program` 同时替换环境阶段。
    pub fn with_raygen(
        capture: ReplayScene,
        atlas: &voxel_material::Atlas,
        validate: bool,
        raygen: &[u8],
    ) -> Result<Self> {
        Self::create(
            capture,
            atlas,
            validate,
            false,
            Some(replay::ReplayShaders::Pt { raygen, miss: None }),
            None,
        )
    }

    /// 比较内联光谱变体时同时替换环境 miss；两阶段须使用相同通道数与采样策略。
    /// 字节码仅借用至管线创建结束，不启用 Guide 或视距雾，不改变命中载荷 ABI。
    pub fn with_spectral_program(
        capture: ReplayScene,
        atlas: &voxel_material::Atlas,
        validate: bool,
        raygen: &[u8],
        miss: &[u8],
    ) -> Result<Self> {
        Self::create(
            capture,
            atlas,
            validate,
            false,
            Some(replay::ReplayShaders::Pt {
                raygen,
                miss: Some(miss),
            }),
            None,
        )
    }

    /// 使用同一波长包/采样策略编译的 raygen 与完整 callable SBT。仅借用至管线创建结束。
    /// 索引与载荷 ABI 由调用方保证；`with_raygen` 默认不安装 callable，须使用内联 raygen。
    pub fn with_shader_stages(
        capture: ReplayScene,
        atlas: &voxel_material::Atlas,
        validate: bool,
        raygen: &[u8],
        callables: &[laser_engine::vulkan::CallableShader<'_>],
    ) -> Result<Self> {
        Self::create(
            capture,
            atlas,
            validate,
            false,
            Some(replay::ReplayShaders::Pt { raygen, miss: None }),
            Some(callables),
        )
    }

    fn create(
        capture: ReplayScene,
        atlas: &voxel_material::Atlas,
        validate: bool,
        rr: bool,
        shaders: Option<replay::ReplayShaders<'_>>,
        callables: Option<&[laser_engine::vulkan::CallableShader<'_>]>,
    ) -> Result<Self> {
        let size = capture.extent;
        if size.contains(&0) {
            return Err("empty render extent".into());
        }
        let (dispatch, Uniforms::Path(base)) = replay::prepare_with_programs(
            Renderer::RealtimePt,
            capture,
            size,
            validate,
            RayFeatures {
                opacity_micromap: false,
                shader_reorder: true,
            },
            Some(atlas),
            [0; 2],
            true,
            rr,
            shaders,
            None,
            callables,
        )?
        else {
            unreachable!()
        };
        Ok(Self {
            dispatch,
            base,
            size,
            history: [0; 2],
            temporal: FrameHistory::default(),
            rr,
            #[cfg(feature = "vcm")]
            vcm: match shaders {
                Some(replay::ReplayShaders::Vcm(setup)) => Some(setup.params),
                _ => None,
            },
        })
    }

    /// 设置两个图集动画时钟，用于下一次离屏序列。
    pub fn set_atlas_ticks(&mut self, ticks: [u32; 2]) {
        self.base.atlas_ticks = ticks;
    }

    /// 全部时序消费者的唯一失效入口。普通相机运动与局部几何更新保留历史。
    pub fn invalidate_history(&mut self, reason: GlobalReset) {
        self.temporal.invalidate(reason);
    }
    /// 当前帧录制前可供时间消费者读取的状态。
    pub fn frame_history(&self) -> &FrameHistory {
        &self.temporal
    }

    fn sample(&mut self, p: &mut voxel_pt::Params) -> Result<()> {
        p.history_frames = self.temporal.accepted_frames();
        if self.rr {
            unsafe {
                p.prepare_rr(
                    &mut self.dispatch,
                    crate::APPLICATION,
                    Default::default(),
                    p.frame,
                    None,
                )?;
            }
        }
        #[cfg(feature = "vcm")]
        if let Some(mut params) = self.vcm {
            params.iteration.frame = [p.frame, vcm::MAX_BOUNCES, 0, p.seed];
            params.scene = *p;
            return self.submit_sample(bytemuck::bytes_of(&params));
        }
        p.prepare_fog(&mut self.dispatch)?;
        self.submit_sample(bytemuck::bytes_of(p))
    }

    fn submit_sample(&mut self, bytes: &[u8]) -> Result<()> {
        if !matches!(self.dispatch.submit(bytes)?, FrameStatus::Submitted) {
            return Err("offscreen sample was not submitted".into());
        }
        self.dispatch.wait_for_frame()?;
        self.temporal.accept();
        Ok(())
    }

    /// 按完整的 1 spp 帧推进，每次从零开始，最后一帧精确使用终点相机。
    /// 预算为墙钟软上限，排除建场、预热和读回。每次至少完成一个样本。
    pub fn render(&mut self, options: SequenceOptions, budget: Duration) -> Result<RenderStats> {
        if budget.is_zero() {
            return Err("empty render budget".into());
        }
        self.sequence(options, Length::Time(budget))
    }

    /// 使用指定数量的 1 spp 帧，轨迹在两个端点间等距推进；单帧只渲染终点。
    pub fn render_frames(
        &mut self,
        options: SequenceOptions,
        frames: NonZeroU32,
    ) -> Result<RenderStats> {
        self.sequence(options, Length::Frames(frames))
    }

    fn sequence(&mut self, options: SequenceOptions, length: Length) -> Result<RenderStats> {
        if !(1..=64).contains(&options.roulette_start)
            || (options.sample_group != 0 && !options.sample_group.is_power_of_two())
            || !options.strafe_blocks.is_finite()
            || !options.yaw_degrees.is_finite()
        {
            return Err("invalid render budget, sampling options or camera motion".into());
        }
        if !self.rr
            && !options.reproject
            && (options.strafe_blocks != 0. || options.yaw_degrees != 0.)
        {
            return Err("moving accumulation requires reprojection".into());
        }
        #[cfg(feature = "vcm")]
        if self.vcm.is_some() && options.reproject {
            return Err("VCM requires a static camera".into());
        }
        if !self.rr && options.reproject && self.history[0] == 0 {
            let n = u64::from(self.size[0]) * u64::from(self.size[1]);
            if n > u64::from(u32::MAX) / 2 {
                return Err("history index exceeds shader range".into());
            }
            let stride = n * 32;
            let addr = self.dispatch.allocate_shader_history(2 * stride)?;
            self.history = [addr, addr + stride];
        }
        if self.rr && options.reproject {
            return Err("RR owns the reconstruction history".into());
        }
        let mut p = self.base;
        // 旧序列用零表示逐帧独立。组长一在每帧更换 Sobol 扰乱种子。
        p.sample_group = options.sample_group.max(1);
        p.seed = options.seed;
        p.use_history = u32::from(options.reproject);
        p.roulette_start = options.roulette_start;
        p.camera = options.camera(self.base.camera, 0.);
        p.previous_camera = p.camera;
        let mut history = if options.reproject {
            self.history
        } else {
            [0; 2]
        };
        self.invalidate_history(GlobalReset::ExplicitRequested);
        let mut estimate = Duration::ZERO;
        for warm_frame in 0..3 {
            p.frame = warm_frame;
            [p.history_write, p.history_read] = history;
            let warm = Instant::now();
            self.sample(&mut p)?;
            estimate = warm.elapsed();
            history.swap(0, 1);
        }
        self.invalidate_history(GlobalReset::ExplicitRequested);
        let start = Instant::now();
        for frame in 0u32.. {
            let (phase, last) = length.step(frame, start.elapsed(), estimate);
            p.previous_camera = p.camera;
            p.camera = options.camera(self.base.camera, phase);
            p.same_camera = u32::from(p.camera == p.previous_camera);
            p.frame = frame;
            p.history_write = history[0];
            p.history_read = history[1];
            let step = Instant::now();
            self.sample(&mut p)?;
            let samples = frame.checked_add(1).ok_or("sample count exhausted")?;
            let elapsed = start.elapsed();
            if last {
                return Ok(RenderStats { samples, elapsed });
            }
            estimate = (step.elapsed() + elapsed / samples) / 2;
            history.swap(0, 1);
        }
        unreachable!()
    }

    /// 启停仅用于测光与显示的快速圆孔泛光；保留线性 HDR、累积历史与曝光适应。
    /// 默认开启。尺寸对应的工作图在下一次渲染时准备，创建失败保留原设置。
    pub fn set_circular_bloom(&mut self, enabled: bool) -> Result<()> {
        Ok(self.dispatch.set_circular_bloom(enabled)?)
    }

    /// 启停独立视距雾通道；默认开启。比较时应在启动下一次独立累积之前修改。
    /// 关闭时既不发射主视线／太阳阴影，也不读取跨通道工作区。
    pub fn set_view_fog(&mut self, enabled: bool) {
        #[cfg(feature = "vcm")]
        if self.vcm.is_some() {
            return;
        }
        self.dispatch.set_pre_trace_enabled(enabled);
    }

    /// 返回底行在前的 RGBA8 显示图像。
    pub fn read_display(&mut self) -> Result<Vec<u8>> {
        Ok(self.dispatch.read_display()?)
    }

    /// 返回底行在前的线性 RGBA32F 字节。重投影时 alpha 是该像素累积的历史权重（含本帧）。
    pub fn read_hdr(&mut self) -> Result<Vec<u8>> {
        Ok(self.dispatch.read_hdr()?)
    }

    /// 按正常行序保存输出；EXR 保留线性 HDR，PNG 使用显示变换。
    pub fn save(&mut self, path: &Path) -> Result<()> {
        if laser_engine::capture::extension_is(path, "exr") {
            let [width, height] = self.size.map(|v| v as usize);
            let mut image = laser_engine::capture::Image::from_rgba32f(
                width,
                height,
                &self.dispatch.read_hdr()?,
            )?;
            for y in 0..height / 2 {
                for x in 0..width {
                    image
                        .pixels
                        .swap(y * width + x, (height - 1 - y) * width + x);
                }
            }
            return image.write(path);
        }
        replay::save_display(&self.dispatch.read_display()?, self.size, path)
    }

    /// 释放会话并检查 Vulkan 验证结果。
    pub fn close(self) -> Result<()> {
        Ok(self.dispatch.close()?)
    }
}
