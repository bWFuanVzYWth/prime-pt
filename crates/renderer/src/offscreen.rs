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
    /// 缺省时静态累积逐像素渐进，RR 使用组长一。显式 0 与 1 都表示逐帧扰乱。
    pub sample_group: Option<u32>,
    pub seed: u32,
    /// PT 每条主路径的射线数上限（含相机）。缺省时离线累积用 64，RR 使用实时默认值。
    pub max_path_rays: Option<u32>,
    pub roulette_start: u32,
    pub strafe_blocks: f32,
    pub yaw_degrees: f32,
}

impl Default for SequenceOptions {
    fn default() -> Self {
        Self {
            sample_group: None,
            seed: 0,
            max_path_rays: None,
            roulette_start: 2,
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
    temporal: FrameHistory,
    rr: bool,
    #[cfg(feature = "vcm")]
    vcm: Option<VcmParams>,
    #[cfg(feature = "vcm")]
    profile: bool,
}

#[cfg(feature = "vcm")]
use super::photon::{Budget, VcmDiagnostics, VcmParams};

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
        Self::create(capture, atlas, validate, false, None)
    }

    /// 使用与游戏相同的采样特化和环境 miss。离屏单路径管线不接受首表面路径分裂。
    pub fn with_sampling(
        capture: ReplayScene,
        atlas: &voxel_material::Atlas,
        validate: bool,
        sampling: super::SamplingStrategies,
    ) -> Result<Self> {
        if sampling.primary_split() {
            return Err("primary_split requires the real-time two-pass pipeline".into());
        }
        Self::create(
            capture,
            atlas,
            validate,
            false,
            Some(replay::ReplayShaders::Sampling(&sampling)),
        )
    }

    /// 与游戏离线快照相同的四波长前缀和独立色散后缀。
    pub fn dispersive(
        capture: ReplayScene,
        atlas: &voxel_material::Atlas,
        validate: bool,
        sampling: super::SamplingStrategies,
    ) -> Result<Self> {
        if sampling.primary_split() {
            return Err("primary_split requires the real-time two-pass pipeline".into());
        }
        Self::create(
            capture,
            atlas,
            validate,
            false,
            Some(replay::ReplayShaders::Dispersion(&sampling)),
        )
    }

    /// 创建静态 VCM 实验会话。缺省光路数按设备上限分配。
    /// 波长数和诊断输出在此处确定相机程序，变更它们须新建会话。
    /// 此模式只计算表面传输和环境光。
    #[cfg(feature = "vcm")]
    pub fn new_vcm(
        capture: ReplayScene,
        atlas: &voxel_material::Atlas,
        validate: bool,
        paths: impl Into<Option<u32>>,
        diagnostics: VcmDiagnostics,
    ) -> Result<Self> {
        let budget = Budget {
            paths: paths.into(),
        };
        let mut params = None;
        let mut session = Self::create(
            capture,
            atlas,
            validate,
            false,
            Some(replay::ReplayShaders::Vcm(budget, diagnostics, &mut params)),
        )?;
        session.vcm = params;
        Ok(session)
    }

    /// 离屏对照可关闭 VCM 的 Cauchy 色散。PT 始终使用固定折射率。
    #[cfg(feature = "vcm")]
    pub fn set_vcm_dispersion(&mut self, enabled: bool) {
        if let Some(p) = &mut self.vcm {
            p.set_dispersion(enabled);
        }
    }

    /// 创建使用 DLSS RR 性能档的离屏 PT 会话。
    /// # Safety
    /// 调用方独占进程的 Streamline 生命周期，直到此会话关闭。
    pub unsafe fn new_rr(
        capture: ReplayScene,
        atlas: &voxel_material::Atlas,
        validate: bool,
    ) -> Result<Self> {
        Self::create(capture, atlas, validate, true, None)
    }

    fn create(
        capture: ReplayScene,
        atlas: &voxel_material::Atlas,
        validate: bool,
        rr: bool,
        shaders: Option<replay::ReplayShaders<'_>>,
    ) -> Result<Self> {
        let size = capture.extent;
        if size.contains(&0) {
            return Err("empty render extent".into());
        }
        let (dispatch, Uniforms::Path(base)) = replay::prepare(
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
            rr,
            shaders,
        )?
        else {
            unreachable!()
        };
        Ok(Self {
            dispatch,
            base,
            size,
            temporal: FrameHistory::default(),
            rr,
            #[cfg(feature = "vcm")]
            vcm: None,
            #[cfg(feature = "vcm")]
            profile: false,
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
            params.sample(*p);
            return self.submit_sample(bytemuck::bytes_of(&params));
        }
        p.prepare_fog(&mut self.dispatch)?;
        self.submit_sample(bytemuck::bytes_of(p))
    }

    /// 采集每帧的发射、建索引和相机阶段 GPU 时间，预热帧不计入。
    #[cfg(feature = "vcm")]
    pub fn set_vcm_profile(&mut self, enabled: bool) -> Result<()> {
        if enabled && self.vcm.is_none() {
            return Err("profiling requires VCM".into());
        }
        self.dispatch.set_stage_timing(enabled)?;
        self.profile = enabled;
        Ok(())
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
        #[cfg(feature = "vcm")]
        let options = if self.vcm.is_some() && options.max_path_rays.is_none() {
            SequenceOptions {
                max_path_rays: Some(vcm::MAX_BOUNCES),
                ..options
            }
        } else {
            options
        };
        let limit =
            options
                .max_path_rays
                .unwrap_or(if self.rr { self.base.max_path_rays } else { 64 });
        if !(1..=256).contains(&limit)
            || !(1..=256).contains(&options.roulette_start)
            || options
                .sample_group
                .is_some_and(|n| n != 0 && !n.is_power_of_two())
            || !options.strafe_blocks.is_finite()
            || !options.yaw_degrees.is_finite()
        {
            return Err("invalid render budget, sampling options or camera motion".into());
        }
        if !self.rr && (options.strafe_blocks != 0. || options.yaw_degrees != 0.) {
            return Err("moving camera requires DLSS RR".into());
        }
        let mut p = self.base;
        p.sample_group = options
            .sample_group
            .map_or(u32::from(self.rr), |n| n.max(1));
        p.seed = options.seed;
        p.max_path_rays = limit;
        p.roulette_start = options.roulette_start;
        p.camera = options.camera(self.base.camera, 0.);
        p.previous_camera = p.camera;
        self.invalidate_history(GlobalReset::ExplicitRequested);
        let mut estimate = Duration::ZERO;
        for warm_frame in 0..3 {
            p.frame = warm_frame;
            let warm = Instant::now();
            self.sample(&mut p)?;
            estimate = warm.elapsed();
        }
        self.invalidate_history(GlobalReset::ExplicitRequested);
        let start = Instant::now();
        for frame in 0u32.. {
            let (phase, last) = length.step(frame, start.elapsed(), estimate);
            p.previous_camera = p.camera;
            p.camera = options.camera(self.base.camera, phase);
            p.frame = frame;
            let step = Instant::now();
            self.sample(&mut p)?;
            #[cfg(feature = "vcm")]
            if self.profile {
                let t = self.dispatch.read_stage_timing()?;
                println!(
                    "vcm_gpu_ms {:.6} {:.6} {:.6}",
                    t.first_ray_pass.as_secs_f64() * 1000.,
                    t.ray_index_build.as_secs_f64() * 1000.,
                    t.following_ray_passes.as_secs_f64() * 1000.
                );
            }
            let samples = frame.checked_add(1).ok_or("sample count exhausted")?;
            let elapsed = start.elapsed();
            if last {
                return Ok(RenderStats { samples, elapsed });
            }
            estimate = (step.elapsed() + elapsed / samples) / 2;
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

    /// 启用玻璃正面中心取色。默认开启，下一次离屏序列从空历史开始。
    pub fn set_seamless_glass(&mut self, enabled: bool) {
        self.base.seamless_glass = u32::from(enabled);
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
            return super::save_exr(&mut self.dispatch, path);
        }
        replay::save_display(&self.dispatch.read_display()?, self.size, path)
    }

    /// 释放会话并检查 Vulkan 验证结果。
    pub fn close(self) -> Result<()> {
        Ok(self.dispatch.close()?)
    }
}
