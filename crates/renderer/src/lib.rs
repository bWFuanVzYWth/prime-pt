//! 组装 Minecraft 光追管线与回放输出。
pub use voxel_material::skin_alias;
use voxel_surface::geometry;
mod history;
pub use history::{FrameHistory, GlobalReset};
#[cfg(feature = "offscreen")]
mod offscreen;
#[cfg(all(test, windows, feature = "offscreen"))]
mod projection_tests;
use laser_engine::streamline::Application;
// 从工作区外调用 Cargo 时可能漏读 .cargo/config.toml，禁止静默使用引擎默认材质。
const _: &str = env!(
    "LASER_VOXEL_MATERIAL_DIR",
    "build from the Prime PT workspace or set LASER_VOXEL_MATERIAL_DIR to crates/mers/shaders"
);
const APPLICATION: Application<'static> = Application {
    engine_version: c"prime_pt",
    project_id: c"29d665c9-1f37-4e82-bd7b-5a17aac30bcd",
};
#[cfg(feature = "offscreen")]
mod replay;
pub use geometry::{
    FrameMaterials, PreparedSection, SectionMaterials, quad_lights, static_decode_keys,
};
pub use laser_engine::vulkan::{
    BorrowedDevice, Error as VulkanError, FrameStatus, RayFeatures, RayGeometry,
};
use laser_engine::vulkan::{RayDispatch, TriangleScene};
#[cfg(feature = "vcm")]
mod photon;
#[cfg(feature = "offscreen")]
pub use offscreen::{OffscreenPt, SequenceOptions};
#[cfg(feature = "vcm")]
pub use photon::{VcmDiagnostics, VcmTerm};
#[cfg(feature = "offscreen")]
pub use replay::{
    RenderStats, ReplayRegion, ReplayScene, render_accumulated, replay, replay_with_presets,
};
use voxel_pt::FrameMode;
pub use voxel_pt::SamplingStrategies;
pub use voxel_surface::DecodeKey;
use winit::dpi::PhysicalSize;
pub type Result<T> = laser_engine::capture::Result<T>;

/// 宿主选定的渲染器。场景与管线须使用同一套几何布局。
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Renderer {
    #[default]
    RealtimePt,
    VanillaRt,
}

impl Renderer {
    fn hit_constants(self, keys: &[DecodeKey]) -> Vec<[u32; 4]> {
        match self {
            Self::RealtimePt => voxel_pt::Stages::hit_constants(keys),
            Self::VanillaRt => keys.iter().copied().map(DecodeKey::constants).collect(),
        }
    }

    /// 为地形、实例和动态模板选择与当前着色器匹配的属性布局。
    pub fn layout(self) -> geometry::Layout {
        match self {
            Self::RealtimePt => geometry::Layout::PathTraced,
            Self::VanillaRt => geometry::Layout::Layered,
        }
    }
    fn output(self, rr: bool) -> laser_engine::vulkan::RayOutput<'static> {
        use laser_engine::{drt::DisplayTransform, vulkan::RayOutput};
        match self {
            Self::RealtimePt if rr => RayOutput::Reconstruction(DisplayTransform::PrimeDrt),
            Self::RealtimePt => RayOutput::AutoExposure(DisplayTransform::PrimeDrt),
            Self::VanillaRt => RayOutput::Rgba8,
        }
    }

    fn stages<'a>(
        self,
        features: RayFeatures,
        frame_mode: FrameMode,
        rr: bool,
        fog: bool,
    ) -> voxel_pt::Stages<'a> {
        let RayFeatures {
            opacity_micromap: omm,
            shader_reorder: ser,
        } = features;
        match self {
            Self::RealtimePt => voxel_pt::Stages::path_trace(features, frame_mode, rr, fog),
            Self::VanillaRt => voxel_pt::Stages {
                program: vanilla_rt::program(omm, ser),
                any_hit: if omm {
                    vanilla_rt::ANY_HIT_OMM
                } else {
                    vanilla_rt::ANY_HIT
                },
                following: &[],
                guides: None,
                fog: None,
            },
        }
    }
    fn uniforms(
        self,
        camera: voxel_surface::Camera,
        light: [f32; 6],
        sun: [f32; 3],
        frame: u32,
    ) -> Uniforms {
        match self {
            Self::RealtimePt => Uniforms::Path(voxel_pt::Params::new(
                camera,
                glam::Vec3::from_array(sun).normalize_or_zero().to_array(),
                frame,
            )),
            Self::VanillaRt => Uniforms::Lit(vanilla_rt::Params::new(camera, light)),
        }
    }
    fn uniform_bytes(self) -> usize {
        match self {
            Self::RealtimePt => size_of::<voxel_pt::Params>(),
            Self::VanillaRt => size_of::<vanilla_rt::Params>(),
        }
    }
}

enum Uniforms {
    Path(voxel_pt::Params),
    Lit(vanilla_rt::Params),
}
impl Uniforms {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Path(camera) => bytemuck::bytes_of(camera),
            Self::Lit(params) => bytemuck::bytes_of(params),
        }
    }
}

fn empty_scene() -> TriangleScene<'static> {
    TriangleScene {
        triangles: &[],
        storage: &[0; 16],
    }
}

/// Minecraft 转发的世界坐标和列主序矩阵，对应 Java 相机快照。
#[repr(C)]
#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Default))]
pub struct CameraSnapshot {
    position: [f64; 3],
    rotation: [f32; 16],
    projection: [f32; 16],
    face_light: [f32; 6],
    sun: [f32; 3],
    underwater: u32,
    dlss_mode: u32,
    hue_recovery: f32,
    saturation_adjustment: f32,
    circular_bloom: u32,
    solar_hour_angle: f32,
    solar_latitude: i32,
    solar_longitude: u32,
    view_fog: u32,
    snapshot: u32,
    exposure_ev: f32,
    realtime_bounces: u32,
    offline_bounces: u32,
    seamless_glass: u32,
    // 0 选择 PT，非零为游戏允许的 VCM 每轮光路数上限。
    vcm_path_limit: u32,
}

// 与 Java LiveNative 的原生相机缓冲区一致。
const _: () = {
    assert!(size_of::<CameraSnapshot>() == 248);
    assert!(std::mem::offset_of!(CameraSnapshot, dlss_mode) == 192);
    assert!(std::mem::offset_of!(CameraSnapshot, hue_recovery) == 196);
    assert!(std::mem::offset_of!(CameraSnapshot, saturation_adjustment) == 200);
    assert!(std::mem::offset_of!(CameraSnapshot, circular_bloom) == 204);
    assert!(std::mem::offset_of!(CameraSnapshot, solar_hour_angle) == 208);
    assert!(std::mem::offset_of!(CameraSnapshot, solar_latitude) == 212);
    assert!(std::mem::offset_of!(CameraSnapshot, solar_longitude) == 216);
    assert!(std::mem::offset_of!(CameraSnapshot, view_fog) == 220);
    assert!(std::mem::offset_of!(CameraSnapshot, snapshot) == 224);
    assert!(std::mem::offset_of!(CameraSnapshot, exposure_ev) == 228);
    assert!(std::mem::offset_of!(CameraSnapshot, realtime_bounces) == 232);
    assert!(std::mem::offset_of!(CameraSnapshot, offline_bounces) == 236);
    assert!(std::mem::offset_of!(CameraSnapshot, seamless_glass) == 240);
    assert!(std::mem::offset_of!(CameraSnapshot, vcm_path_limit) == 244);
};

impl CameraSnapshot {
    /// 宿主是否请求在当前场景上累积离线快照。
    pub fn snapshot_requested(&self) -> bool {
        self.snapshot != 0
    }

    /// 场景尚未就绪时允许宿主先显示实时帧。
    pub fn with_snapshot(mut self, enabled: bool) -> Self {
        self.snapshot = u32::from(enabled);
        self
    }

    /// 光照、相机与视距雾随捕获帧固定。显示调节沿用累积，改变积分器、离线上限或玻璃取色时重启累积。
    pub fn update_snapshot_settings(&mut self, live: &Self) {
        self.vcm_path_limit = live.vcm_path_limit;
        self.offline_bounces = live.offline_bounces;
        self.seamless_glass = live.seamless_glass;
        self.exposure_ev = live.exposure_ev;
        self.hue_recovery = live.hue_recovery;
        self.saturation_adjustment = live.saturation_adjustment;
        self.circular_bloom = live.circular_bloom;
    }

    fn display_settings(&self) -> Result<laser_engine::drt::PrimeDrtSettings> {
        use laser_engine::drt::PrimeDrtSettings;
        let [exposure, _, _, compression] = PrimeDrtSettings::DEFAULT.to_array();
        Ok(PrimeDrtSettings::new(
            exposure * self.exposure_ev.exp2(),
            self.hue_recovery,
            self.saturation_adjustment,
            compression,
        )?)
    }

    fn basis(&self, origin: [i32; 3]) -> Option<voxel_surface::Camera> {
        let position = glam::DVec3::from_array(self.position)
            - glam::DVec3::from_array(origin.map(|s| f64::from(s) * 16.0));
        let basis = glam::Mat4::from_cols_array(&self.rotation).inverse();
        let right = self.projection[0].abs().recip();
        let up = self.projection[5].abs().recip();
        if !basis.is_finite() || !right.is_finite() || !up.is_finite() || right <= 0. || up <= 0. {
            return None;
        }
        Some([
            position.as_vec3().extend(self.underwater as f32).to_array(),
            (-basis.z_axis).to_array(),
            (right * basis.x_axis).to_array(),
            (up * basis.y_axis).to_array(),
        ])
    }
}

/// 在资源换代时上传共享 OMM 模板，索引顺序与 CPU 目录一致。
pub fn upload_opacity(dispatch: &mut RayDispatch, maps: &[mc_opacity::Map]) -> Result<()> {
    let descriptors: Vec<_> = maps
        .iter()
        .map(|m| laser_engine::vulkan::OpacityMap {
            level: m.level,
            four_state: m.four_state,
            data: &m.data,
        })
        .collect();
    dispatch.set_opacity_maps(&descriptors)?;
    let binary = maps.iter().filter(|m| !m.four_state).count();
    eprintln!(
        "Opacity micromap templates: {binary} two-state, {} four-state",
        maps.len() - binary
    );
    Ok(())
}

/// 实时渲染会话独占宿主借用和本代材质键对应的管线。
#[derive(Default)]
pub struct LiveRenderer {
    /// 基准帧的目标准备、大气、RR 准备和提交墙钟时间。
    #[cfg(feature = "upload-bench")]
    pub draw_times: [u64; 4],
    mode: Renderer,
    sampling: SamplingStrategies,
    rr: bool,
    snapshot: bool,
    #[cfg(feature = "vcm")]
    // 记录请求档位，实际容量受设备限制。预算变化不应在累积中途自动重配。
    vcm: Option<(u32, photon::VcmParams)>,
    #[cfg(feature = "vcm")]
    terrain_bounds: [[f32; 3]; 2],
    max_path_rays: u32,
    seamless_glass: u32,
    native_installed: bool,
    dlss_mode: laser_engine::streamline::Quality,
    previous_view: Option<(voxel_surface::Camera, [i32; 3])>,
    frame: u32,
    history: FrameHistory,
    host: Option<BorrowedDevice>,
    dispatch: Option<RayDispatch>,
    hit_keys: Vec<DecodeKey>,
    materials: u64,
    alias_offset: u32,
    presets: Option<voxel_material::Atlas>,
    solar_orbit: Option<((i32, u32), atmosphere::SolarOrbit)>,
}

impl LiveRenderer {
    /// 借用宿主设备，首次收到材质目录时创建管线。
    /// # Safety
    /// 宿主必须满足 RayDispatch::new_borrowed 的设备与队列约束，且在会话销毁前保持有效。
    pub unsafe fn new(host: BorrowedDevice, mode: Renderer, sampling: SamplingStrategies) -> Self {
        Self {
            mode,
            sampling,
            host: Some(host),
            ..Default::default()
        }
    }
    /// 由宿主在启用了 Streamline 必需设备特性时选用。
    /// # Safety
    /// 此会话独占进程的 SDK，且宿主提供图形计算队列 0。
    pub unsafe fn enable_rr(&mut self) {
        self.rr = true;
    }

    /// 全部时序消费者的唯一失效入口。普通相机运动与局部几何更新保留历史。
    pub fn invalidate_history(&mut self, reason: GlobalReset) {
        self.history.invalidate(reason);
    }
    /// 当前帧录制前可供时间消费者读取的状态。
    pub fn frame_history(&self) -> &FrameHistory {
        &self.history
    }

    fn frame_mode(&self) -> FrameMode {
        if self.mode == Renderer::RealtimePt && self.sampling.primary_split() {
            FrameMode::PrimarySplit
        } else {
            FrameMode::Single
        }
    }

    /// 当前会话选用的着色管线。
    pub fn mode(&self) -> Renderer {
        self.mode
    }

    // 离线按全分辨率累积，共用实时场景的材质键。第一次切换时才创建色散管线。
    fn select_snapshot(&mut self, snapshot: bool) -> Result<()> {
        if snapshot == self.snapshot {
            return Ok(());
        }
        if !self.native_installed {
            let host = self.host.ok_or("missing host device")?;
            let features = RayFeatures {
                opacity_micromap: host.opacity_micromap,
                shader_reorder: host.shader_reorder,
            };
            let constants = self.mode.hit_constants(&self.hit_keys);
            let sampling = self.sampling.constants();
            let (program, any_hit) =
                voxel_pt::Stages::offline(features, &sampling, &constants, true);
            self.dispatch()?.install_native_pipeline(
                program,
                any_hit,
                laser_engine::drt::DisplayTransform::PrimeDrt,
            )?;
            self.native_installed = true;
        }
        self.dispatch()?.set_native_pipeline(snapshot)?;
        self.snapshot = snapshot;
        self.invalidate_history(GlobalReset::RenderDomainChanged);
        Ok(())
    }

    // 离线冷启动等待首批几何时仍在画实时帧。按实际提交模式选择，忽略另一档的调节。
    fn select_path_settings(&mut self, camera: &CameraSnapshot) {
        let limit = if self.snapshot {
            camera.offline_bounces
        } else {
            camera.realtime_bounces
        };
        if self.max_path_rays != limit || self.seamless_glass != camera.seamless_glass {
            self.max_path_rays = limit;
            self.seamless_glass = camera.seamless_glass;
            self.invalidate_history(GlobalReset::RenderDomainChanged);
        }
    }

    /// 在旧地形撤下后安装本代材质键。相同的键表复用现有管线和 SBT。
    pub fn prepare_materials(&mut self, mut keys: Vec<DecodeKey>) -> Result<()> {
        keys.extend([
            DecodeKey::BLOCK,
            DecodeKey::PARTICLE,
            DecodeKey::BONE,
            DecodeKey::ITEM,
        ]);
        keys.sort_unstable();
        keys.dedup();
        if keys == self.hit_keys {
            return Ok(());
        }
        let host = self.host.ok_or("missing host device")?;
        let start = std::time::Instant::now();
        let constants = self.mode.hit_constants(&keys);
        let features = RayFeatures {
            opacity_micromap: host.opacity_micromap,
            shader_reorder: host.shader_reorder,
        };
        let sampling = self.sampling.constants();
        let mut stages = self.mode.stages(features, self.frame_mode(), self.rr, true);
        if self.mode == Renderer::RealtimePt {
            stages.program.specialization = &sampling;
        }
        let (variants, any_hit) = stages.specialize(&constants);
        let mut dispatch = unsafe {
            RayDispatch::new_borrowed(
                host,
                PhysicalSize::new(1, 1),
                empty_scene(),
                &[],
                variants,
                any_hit,
                self.mode.uniform_bytes(),
                self.mode.output(self.rr),
            )?
        };
        dispatch.prepare_instance_pipeline()?;
        self.frame_mode().prepare_extent(&mut dispatch)?;
        if self.mode == Renderer::RealtimePt {
            voxel_pt::initialize_tables(&mut dispatch)?;
            dispatch.initialize_atmosphere()?;
        }
        self.materials = 0;
        self.alias_offset = 0;
        self.presets = None;
        self.dispatch = Some(dispatch);
        #[cfg(feature = "vcm")]
        {
            self.vcm = None;
        }
        self.snapshot = false;
        self.native_installed = false;
        self.invalidate_history(GlobalReset::SceneDomainReplaced);
        eprintln!(
            "Prepared {} SBT records, {} closest-hit variants in {:.1} ms",
            keys.len(),
            constants
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            start.elapsed().as_secs_f64() * 1000.0
        );
        self.hit_keys = keys;
        Ok(())
    }
    /// 地形撤下后安装生成本代 SBT 键的图集，上传成功才允许几何使用特化记录。
    /// 无预设的资源代清空旧地址，即使两个资源代恰好共用同一批解码键。
    pub fn install_material_atlas(&mut self, presets: Option<voxel_material::Atlas>) -> Result<()> {
        let Some(presets) = presets else {
            self.materials = 0;
            self.alias_offset = 0;
            self.presets = None;
            return Ok(());
        };
        if self.mode == Renderer::RealtimePt {
            (self.materials, self.alias_offset) = voxel_pt::upload_materials(
                self.dispatch()?,
                Some(&presets),
                presets.emitter_tables(),
            )?;
        }
        let [blocks, items] = presets.matched();
        eprintln!("Installed vanilla PBR for {blocks} block-atlas and {items} item-atlas sprites");
        self.presets = Some(presets);
        Ok(())
    }
    /// 返回本代材质键的 SBT 记录编号，供动态模板在资源安装时绑定。
    pub fn hit_record(&self, key: DecodeKey) -> Result<u32> {
        Ok(self
            .hit_keys
            .binary_search(&key)
            .map_err(|_| "unknown surface key")?
            .try_into()?)
    }

    /// 世界或配置重置时撤下旧覆盖。首次接收资源目录前没有 GPU 几何。
    pub fn clear_geometry(&mut self, reason: GlobalReset) -> Result<()> {
        if let Some(gpu) = &mut self.dispatch {
            gpu.clear_geometry()?;
        }
        self.invalidate_history(reason);
        Ok(())
    }

    /// 每个非空虚拟 section 返回唯一的 BLAS。空 section 不占用 TLAS 槽位。
    pub fn build_static_section(
        &mut self,
        positions: Vec<[[f32; 3]; 4]>,
        attributes: Vec<u32>,
        indices: Vec<u32>,
        emission: Vec<f32>,
    ) -> Result<Option<RayGeometry>> {
        geometry::build_static_section(
            self.mode.layout(),
            self.dispatch.as_mut().ok_or("missing material catalog")?,
            &self.hit_keys,
            self.presets.as_ref(),
            positions,
            attributes,
            indices,
            emission,
            None,
        )
    }

    /// 将 CPU 材质所有权交给构建批次。归还前只能使用已经上传的 GPU 资源绘制。
    pub fn take_frame_materials(&mut self) -> FrameMaterials {
        FrameMaterials {
            mode: self.mode.layout(),
            keys: std::mem::take(&mut self.hit_keys),
            atlas: self.presets.take(),
            mapped: self
                .dispatch
                .as_ref()
                .is_some_and(|d| d.micromap_limits().is_some()),
        }
    }
    /// 在下一帧发布、模板访问或目录更新前归还同代 CPU 材质。
    pub fn restore_frame_materials(&mut self, materials: FrameMaterials) {
        self.hit_keys = materials.keys;
        self.presets = materials.atlas;
    }
    /// 同时借用动态模板构建器与同代方块光学目录，二者在安装模板前保持有效。
    pub fn begin_templates(
        &mut self,
    ) -> Result<(
        laser_engine::vulkan::TemplateBuilder<'_>,
        Option<&voxel_material::Atlas>,
    )> {
        let dispatch = self.dispatch.as_mut().ok_or("missing material catalog")?;
        Ok((dispatch.begin_templates(), self.presets.as_ref()))
    }

    /// 借用本会话初始化时选中的光追管线。
    pub fn dispatch(&mut self) -> Result<&mut RayDispatch> {
        self.dispatch
            .as_mut()
            .ok_or_else(|| "missing material catalog".into())
    }

    /// 保存最近成功提交的线性 PT 图像，不包含泛光、显示变换和宿主 UI。
    pub fn save_exr(&mut self, path: &std::path::Path) -> Result<()> {
        if self.mode != Renderer::RealtimePt || self.history.accepted_frames() == 0 {
            return Err("no submitted path-traced image".into());
        }
        save_exr(self.dispatch()?, path)
    }

    /// 捕获时传入场景原点相对坐标中的可见地形范围。每个区域边长 64 格。
    pub fn snapshot_terrain(&mut self, offsets: impl Iterator<Item = [f32; 3]>) {
        #[cfg(feature = "vcm")]
        {
            let mut bounds = [[0.0f32; 3]; 2];
            for offset in offsets {
                for i in 0..3 {
                    bounds[0][i] = bounds[0][i].min(offset[i]);
                    bounds[1][i] = bounds[1][i].max(offset[i] + 64.);
                }
            }
            self.terrain_bounds = bounds;
        }
        #[cfg(not(feature = "vcm"))]
        let _ = offsets;
    }

    /// 通过 GPU 复制将显示结果写入宿主颜色附件。
    /// # Safety
    /// 颜色、深度和图集须满足 RayDispatch::submit_to_image_with_depth 的宿主图像契约。
    pub unsafe fn draw(
        &mut self,
        camera: &CameraSnapshot,
        origin: [i32; 3],
        target: u64,
        depth: u64,
        atlas: [u64; 3],
        atlas_ticks: [u32; 2],
        width: u32,
        height: u32,
    ) -> Result<FrameStatus> {
        #[cfg(feature = "upload-bench")]
        let start = std::time::Instant::now();
        #[cfg(feature = "upload-bench")]
        {
            self.draw_times = [0; 4];
        }
        let Some(basis) = camera.basis(origin) else {
            return match &mut self.dispatch {
                Some(dispatch) => Ok(dispatch.skip_frame()?),
                None => Ok(FrameStatus::Skipped),
            };
        };
        let snapshot = camera.snapshot_requested() && self.mode == Renderer::RealtimePt;
        let resume_realtime = self.snapshot && !snapshot;
        #[cfg(feature = "vcm")]
        let query = snapshot && camera.vcm_path_limit != 0;
        #[cfg(feature = "vcm")]
        if self.vcm.is_some() && !query {
            self.dispatch()?.end_query_pipeline()?;
            self.vcm = None;
            self.invalidate_history(GlobalReset::RenderDomainChanged);
        }
        self.select_snapshot(snapshot)?;
        #[cfg(feature = "vcm")]
        if query
            && self
                .vcm
                .as_ref()
                .is_none_or(|(limit, _)| *limit != camera.vcm_path_limit)
        {
            self.configure_vcm(basis[0], camera.vcm_path_limit)?;
            self.invalidate_history(GlobalReset::RenderDomainChanged);
        }
        let resized = self.dispatch()?.extent() != (width as usize, height as usize);
        if resized {
            self.dispatch()?.resize(PhysicalSize::new(width, height))?;
            self.invalidate_history(GlobalReset::RenderDomainChanged);
        }
        // 查询管线独占绑定 10。离线切回实时后按当前尺寸恢复双路径工作区。
        if (resized || resume_realtime) && !snapshot && width != 0 && height != 0 {
            self.frame_mode().prepare_extent(self.dispatch()?)?;
        }
        if self.rr && !snapshot {
            let dlss_mode = laser_engine::streamline::Quality::try_from(camera.dlss_mode)?;
            if self.dlss_mode != dlss_mode {
                self.invalidate_history(GlobalReset::RenderDomainChanged);
                self.dlss_mode = dlss_mode;
            }
        }
        let sun = if self.mode == Renderer::RealtimePt && camera.sun != [0.; 3] {
            let observer = (camera.solar_latitude, camera.solar_longitude);
            if self
                .solar_orbit
                .as_ref()
                .is_none_or(|(key, _)| *key != observer)
            {
                let orbit = atmosphere::SolarOrbit::from_degrees(observer.0, observer.1)?;
                self.solar_orbit = Some((observer, orbit));
            }
            self.solar_orbit
                .as_ref()
                .expect("prepared solar orbit")
                .1
                .direction(camera.solar_hour_angle)?
        } else {
            camera.sun
        };
        let mut uniforms = self
            .mode
            .uniforms(basis, camera.face_light, sun, self.frame);
        #[cfg(feature = "upload-bench")]
        {
            self.draw_times[0] = start.elapsed().as_nanos() as u64;
        }
        if let Uniforms::Path(p) = &mut uniforms {
            self.dispatch()?
                .set_display_settings(camera.display_settings()?)?;
            self.dispatch()?
                .set_circular_bloom(camera.circular_bloom != 0)?;
            #[cfg(feature = "upload-bench")]
            let air = std::time::Instant::now();
            p.air = voxel_pt::Air::earth(self.dispatch()?, camera.position[1] as f32, p.sun)?;
            p.has_materials = u32::from(self.materials != 0);
            p.materials = self.materials;
            p.alias_offset = self.alias_offset;
            p.atlas_ticks = atlas_ticks;
            self.select_path_settings(camera);
            p.max_path_rays = self.max_path_rays;
            p.seamless_glass = self.seamless_glass;
            p.history_frames = if self.rr || snapshot {
                self.history.accepted_frames()
            } else {
                0
            };
            if snapshot {
                p.sample_group = 0;
                p.frame = p.history_frames;
            }
            self.dispatch()?.freeze_exposure(snapshot);
            #[cfg(feature = "upload-bench")]
            {
                self.draw_times[1] = air.elapsed().as_nanos() as u64;
            }
            if self.rr && !snapshot {
                #[cfg(feature = "upload-bench")]
                let rr = std::time::Instant::now();
                if let Some((mut previous, anchor)) =
                    self.previous_view.filter(|_| p.history_frames != 0)
                {
                    for axis in 0..3 {
                        previous[0][axis] +=
                            (16. * (f64::from(anchor[axis]) - f64::from(origin[axis]))) as f32;
                    }
                    p.previous_camera = previous;
                }
                unsafe {
                    let dlss_mode = self.dlss_mode;
                    p.prepare_rr(self.dispatch()?, APPLICATION, dlss_mode, p.frame, None)?;
                }
                #[cfg(feature = "upload-bench")]
                {
                    self.draw_times[2] = rr.elapsed().as_nanos() as u64;
                }
            }
            #[cfg(feature = "vcm")]
            let use_fog_pass = self.vcm.is_none();
            #[cfg(not(feature = "vcm"))]
            let use_fog_pass = true;
            if use_fog_pass {
                self.dispatch()?.set_pre_trace_enabled(camera.view_fog != 0);
                p.prepare_fog(self.dispatch()?)?;
            }
        }
        #[cfg(feature = "upload-bench")]
        let submit = std::time::Instant::now();
        let bytes = uniforms.bytes();
        #[cfg(feature = "vcm")]
        let bytes = if let (Some((_, params)), Uniforms::Path(scene)) = (&mut self.vcm, &uniforms) {
            params.project(basis, height.max(1))?;
            params.set_chain(self.sampling.constants()[0] != 0);
            params.sample(*scene);
            bytemuck::bytes_of(params)
        } else {
            bytes
        };
        let status = unsafe {
            self.dispatch
                .as_mut()
                .expect("prepared dispatch")
                .submit_to_atlases(bytes, target, atlas, Some((depth, 1.0)))?
        };
        #[cfg(feature = "upload-bench")]
        {
            self.draw_times[3] = submit.elapsed().as_nanos() as u64;
        }
        match status {
            FrameStatus::Submitted => {
                self.previous_view = Some((basis, origin));
                self.history.accept();
                self.frame = self.frame.wrapping_add(1);
            }
            FrameStatus::TargetsRecreated => {
                self.invalidate_history(GlobalReset::RenderDomainChanged)
            }
            FrameStatus::Skipped => {}
        }
        Ok(status)
    }
}

fn save_exr(dispatch: &mut RayDispatch, path: &std::path::Path) -> Result<()> {
    let (width, height) = dispatch.extent();
    let mut image =
        laser_engine::capture::Image::from_rgba32f(width, height, &dispatch.read_hdr()?)?;
    // read_hdr 对 RR 与原生 film 统一返回底行在前的线性数据。
    for y in 0..height / 2 {
        let (top, bottom) = image.pixels.split_at_mut((height - 1 - y) * width);
        top[y * width..][..width].swap_with_slice(&mut bottom[..width]);
    }
    image.write(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_integrators_preserves_the_frozen_camera() {
        let live = CameraSnapshot {
            vcm_path_limit: 1 << 19,
            position: [5.; 3],
            ..Default::default()
        };
        assert_eq!(live.with_snapshot(true).vcm_path_limit, 1 << 19);
        assert!(!live.with_snapshot(false).snapshot_requested());
        let mut frozen = CameraSnapshot {
            snapshot: 1,
            position: [1.; 3],
            ..Default::default()
        };
        frozen.update_snapshot_settings(&live);
        assert!(frozen.snapshot_requested());
        assert_eq!(frozen.vcm_path_limit, 1 << 19);
        assert_eq!(frozen.position, [1.; 3]);
    }

    #[test]
    fn path_limit_tracks_rendered_mode_and_resets_only_affected_history() {
        let mut renderer = LiveRenderer::default();
        let mut live = CameraSnapshot {
            realtime_bounces: 16,
            offline_bounces: 64,
            snapshot: 1,
            ..Default::default()
        };
        renderer.select_path_settings(&live);
        assert_eq!(renderer.max_path_rays, 16);
        renderer.history.accept();
        live.offline_bounces = 256;
        renderer.select_path_settings(&live);
        assert_eq!(renderer.max_path_rays, 16);
        assert_eq!(renderer.history.accepted_frames(), 1);
        renderer.snapshot = true;
        let mut frozen = live;
        renderer.select_path_settings(&frozen);
        assert_eq!(renderer.max_path_rays, 256);
        renderer.history.accept();
        live.realtime_bounces = 8;
        frozen.update_snapshot_settings(&live);
        renderer.select_path_settings(&frozen);
        assert_eq!(renderer.max_path_rays, 256);
        assert_eq!(renderer.history.accepted_frames(), 1);
        live.offline_bounces = 1;
        frozen.update_snapshot_settings(&live);
        renderer.select_path_settings(&frozen);
        assert_eq!(renderer.max_path_rays, 1);
        assert_eq!(renderer.history.accepted_frames(), 0);
    }

    #[test]
    fn glass_changes_reset_both_reconstruction_and_frozen_accumulation() {
        let mut renderer = LiveRenderer::default();
        let mut live = CameraSnapshot {
            realtime_bounces: 16,
            offline_bounces: 64,
            seamless_glass: 1,
            ..Default::default()
        };
        for snapshot in [false, true] {
            renderer.snapshot = snapshot;
            let mut camera = live.with_snapshot(snapshot);
            renderer.select_path_settings(&camera);
            renderer.history.accept();
            renderer.select_path_settings(&camera);
            assert_eq!(renderer.history.accepted_frames(), 1);
            live.seamless_glass ^= 1;
            if snapshot {
                camera.update_snapshot_settings(&live);
            } else {
                camera = live;
            }
            renderer.select_path_settings(&camera);
            assert_eq!(renderer.seamless_glass, live.seamless_glass);
            assert_eq!(renderer.history.accepted_frames(), 0);
        }
    }

    #[test]
    fn display_changes_preserve_frozen_camera_and_accumulation() -> Result<()> {
        let mut renderer = LiveRenderer {
            snapshot: true,
            ..Default::default()
        };
        let mut frozen = CameraSnapshot {
            snapshot: 1,
            position: [1., 2., 3.],
            offline_bounces: 64,
            ..Default::default()
        };
        renderer.select_path_settings(&frozen);
        renderer.history.accept();
        for (ev, expected) in [(0., 1.), (-4., 0.0625), (1., 2.), (4., 16.)] {
            let live = CameraSnapshot {
                offline_bounces: frozen.offline_bounces,
                circular_bloom: frozen.circular_bloom ^ 1,
                exposure_ev: ev,
                hue_recovery: 0.7,
                saturation_adjustment: -0.2,
                ..Default::default()
            };
            frozen.update_snapshot_settings(&live);
            renderer.select_path_settings(&frozen);
            assert_eq!(renderer.history.accepted_frames(), 1);
            assert_eq!(frozen.circular_bloom, live.circular_bloom);
            assert_eq!(
                frozen.display_settings()?.to_array(),
                [expected, 0.7, -0.2, 0.4]
            );
            assert_eq!(frozen.position, [1., 2., 3.]);
            assert!(frozen.snapshot_requested());
        }
        Ok(())
    }
}
