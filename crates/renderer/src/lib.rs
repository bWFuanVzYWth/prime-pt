//! 组装 Minecraft 光追管线与回放输出。
pub use mers::skin_alias;
mod geometry;
mod history;
pub use history::{FrameHistory, GlobalReset};
mod offscreen;
#[cfg(all(test, windows))]
mod projection_tests;
mod reconstruction;
mod replay;
pub use geometry::{
    FrameMaterials, PreparedSection, SectionMaterials, build_static_quads, quad_lights,
    static_decode_keys,
};
pub use laser_engine::vulkan::{
    BorrowedDevice, CallableShader, FrameStatus, RayFeatures, RayGeometry,
};
use laser_engine::vulkan::{RayDispatch, TriangleScene};
pub use mc_rt_surface::DecodeKey;
#[cfg(feature = "vcm")]
pub use offscreen::VcmDiagnostics;
pub use offscreen::{OffscreenPt, SequenceOptions};
pub use realtime_pt::SamplingStrategies;
pub use replay::{
    RenderStats, ReplayRegion, ReplayScene, render_accumulated, replay, replay_with_presets,
};
use winit::dpi::PhysicalSize;
pub type Result<T> = laser_engine::capture::Result<T>;

/// 会话建立时固定管线，直至该代场景释放。
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Renderer {
    #[default]
    RealtimePt,
    VanillaRt,
}

// 与 emitter.slang 对齐，每面四个 xyz 顶点和一个线性发光强度。
const PT_ATTRIBUTE_WORDS: usize = 13;

fn append_pt_attributes(words: &mut Vec<u32>, points: &[[[f32; 3]; 4]], emission: &[f32]) {
    for (i, point) in points.iter().enumerate() {
        words.extend_from_slice(bytemuck::cast_slice(point));
        words.push(emission.get(i).copied().unwrap_or(0.).to_bits());
    }
}

impl Renderer {
    fn output(self, rr: bool) -> laser_engine::vulkan::RayOutput<'static> {
        use laser_engine::{drt::DisplayTransform, vulkan::RayOutput};
        match self {
            Self::RealtimePt if rr => RayOutput::Reconstruction(DisplayTransform::PrimeDrt),
            Self::RealtimePt => RayOutput::AutoExposure(DisplayTransform::PrimeDrt),
            Self::VanillaRt => RayOutput::Rgba8,
        }
    }

    /// PT 在 UV 列后为每个 quad 写入四个原始顶点和线性发光强度。空发光列表示全暗。
    pub fn quad_attributes(
        self,
        points: &[[[f32; 3]; 4]],
        words: Vec<u32>,
        emission: &[f32],
    ) -> Result<Vec<u32>> {
        self.quad_attributes_prefixed(points, words, emission, 0)
    }

    // 单段静态 BLAS 直接在最终属性缓冲中预留段头。
    fn quad_attributes_prefixed(
        self,
        points: &[[[f32; 3]; 4]],
        words: Vec<u32>,
        emission: &[f32],
        prefix_words: usize,
    ) -> Result<Vec<u32>> {
        if self == Self::RealtimePt {
            let n = points.len();
            let end = 1 + 9 * n;
            if words.first() != Some(&u32::try_from(n)?)
                || end > words.len()
                || !emission.is_empty() && emission.len() != n
            {
                return Err("invalid quad attributes".into());
            }
            let mut packed =
                Vec::with_capacity(prefix_words + words.len() + PT_ATTRIBUTE_WORDS * n);
            packed.resize(prefix_words, 0);
            packed.extend_from_slice(&words[..end]);
            append_pt_attributes(&mut packed, points, emission);
            packed.extend_from_slice(&words[end..]);
            return Ok(packed);
        }
        if prefix_words == 0 {
            return Ok(words);
        }
        let mut packed = Vec::with_capacity(prefix_words + words.len());
        packed.resize(prefix_words, 0);
        packed.extend(words);
        Ok(packed)
    }

    fn program(
        self,
        features: RayFeatures,
    ) -> (laser_engine::vulkan::RayProgram<'static>, &'static [u8]) {
        let RayFeatures {
            opacity_micromap: omm,
            shader_reorder: ser,
        } = features;
        match self {
            Self::RealtimePt => (
                realtime_pt::program(omm, ser),
                if omm {
                    realtime_pt::ANY_HIT_OMM
                } else {
                    realtime_pt::ANY_HIT
                },
            ),
            Self::VanillaRt => (
                vanilla_rt::program(omm, ser),
                if omm {
                    vanilla_rt::ANY_HIT_OMM
                } else {
                    vanilla_rt::ANY_HIT
                },
            ),
        }
    }
    fn uniforms(
        self,
        camera: mc_rt_surface::Camera,
        light: [f32; 6],
        sun: [f32; 3],
        frame: u32,
    ) -> Uniforms {
        match self {
            Self::RealtimePt => Uniforms::Path(realtime_pt::Params {
                camera,
                sun: glam::Vec3::from_array(sun).normalize_or_zero().to_array(),
                frame,
                materials: 0,
                material_padding: [0; 2],
                atlas_ticks: [0; 2],
                has_materials: 0,
                roulette_start: SequenceOptions::default().roulette_start,
                seed: 0,
                sample_group: SequenceOptions::default().sample_group,
                history_read: 0,
                previous_camera: camera,
                history_write: 0,
                use_history: 0,
                same_camera: 0,
                history_frames: 0,
                alias_offset: 0,
                view_fog_enabled: 0,
                padding: 0,
                air: Default::default(),
                rr_jitter: [0.; 2],
                view_fog: 0,
            }),
            Self::VanillaRt => Uniforms::Lit(vanilla_rt::Params::new(camera, light)),
        }
    }
    fn uniform_bytes(self) -> usize {
        match self {
            Self::RealtimePt => size_of::<realtime_pt::Params>(),
            Self::VanillaRt => size_of::<vanilla_rt::Params>(),
        }
    }
}

enum Uniforms {
    Path(realtime_pt::Params),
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
pub struct CameraSnapshot {
    position: [f64; 3],
    rotation: [f32; 16],
    projection: [f32; 16],
    face_light: [f32; 6],
    sun: [f32; 3],
    underwater: u32,
    dlss_quality: u32,
    hue_compensation: f32,
    saturation_compensation: f32,
    circular_bloom: u32,
    solar_hour_angle: f32,
    solar_latitude: i32,
    solar_longitude: u32,
    view_fog: u32,
    snapshot: u32,
    reserved: u32,
}

// 与 Java LiveNative 的原生相机缓冲区一致。
const _: () = {
    assert!(size_of::<CameraSnapshot>() == 232);
    assert!(std::mem::offset_of!(CameraSnapshot, hue_compensation) == 196);
    assert!(std::mem::offset_of!(CameraSnapshot, saturation_compensation) == 200);
    assert!(std::mem::offset_of!(CameraSnapshot, circular_bloom) == 204);
    assert!(std::mem::offset_of!(CameraSnapshot, solar_hour_angle) == 208);
    assert!(std::mem::offset_of!(CameraSnapshot, solar_latitude) == 212);
    assert!(std::mem::offset_of!(CameraSnapshot, solar_longitude) == 216);
    assert!(std::mem::offset_of!(CameraSnapshot, view_fog) == 220);
    assert!(std::mem::offset_of!(CameraSnapshot, snapshot) == 224);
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

    /// 快照只接收显示端的调节，光照、相机与视距雾随捕获帧固定。
    pub fn update_snapshot_display(&mut self, live: &Self) {
        self.hue_compensation = live.hue_compensation;
        self.saturation_compensation = live.saturation_compensation;
        self.circular_bloom = live.circular_bloom;
    }

    fn basis(&self, origin: [i32; 3]) -> Option<mc_rt_surface::Camera> {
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
    rr_quality: laser_engine::streamline::Quality,
    previous_view: Option<(mc_rt_surface::Camera, [i32; 3])>,
    frame: u32,
    history: FrameHistory,
    host: Option<BorrowedDevice>,
    dispatch: Option<RayDispatch>,
    hit_keys: Vec<DecodeKey>,
    materials: u64,
    alias_offset: u32,
    presets: Option<mers::Atlas>,
    solar_orbit: Option<((i32, u32), atmosphere::SolarOrbit)>,
}

fn upload_resources(
    dispatch: &mut RayDispatch,
    atlas: Option<&mers::Atlas>,
    aliases: &[u32],
) -> Result<(u64, u32)> {
    // 偏移零是“没有 alias 表”的哨兵；无 MERS 目录时也要保留一个头字。
    let mut words = atlas.map_or_else(|| vec![0], mers::Atlas::gpu_words);
    let alias_offset = if aliases.is_empty() {
        0
    } else {
        u32::try_from(words.len())?
    };
    words.extend_from_slice(aliases);
    let address = dispatch.replace_shader_resources(bytemuck::cast_slice(&words))?;
    Ok((address, alias_offset))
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

    /// 当前会话选用的着色管线。
    pub fn mode(&self) -> Renderer {
        self.mode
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
        let constants: Vec<_> = keys.iter().copied().map(DecodeKey::constants).collect();
        let (mut program, any_hit) = self.mode.program(RayFeatures {
            opacity_micromap: host.opacity_micromap,
            shader_reorder: host.shader_reorder,
        });
        let sampling = self.sampling.constants();
        let miss_constants = if self.mode == Renderer::RealtimePt {
            program.specialization = &sampling;
            &sampling[..1]
        } else {
            &[]
        };
        if self.rr {
            program.raygen =
                realtime_pt::rr_raygen(host.opacity_micromap, host.shader_reorder, false);
        } else if self.mode == Renderer::RealtimePt {
            program.raygen =
                realtime_pt::accumulated_raygen(host.opacity_micromap, host.shader_reorder);
            program.closest_hit = realtime_pt::ACCUMULATED_HIT;
        }
        let following = if self.mode == Renderer::RealtimePt && self.sampling.primary_split() {
            let [first, second] =
                realtime_pt::primary_raygens(host.opacity_micromap, host.shader_reorder, self.rr);
            program.raygen = first;
            Some(second)
        } else {
            None
        };
        let mut dispatch =
            unsafe {
                RayDispatch::new_borrowed(
                    host,
                    PhysicalSize::new(1, 1),
                    empty_scene(),
                    &[],
                    program
                        .with_hit_constants(&constants)
                        .with_ray_passes(following.as_slice())
                        .with_miss_constants(miss_constants)
                        .with_guide_stages(
                            self.rr
                                .then(|| realtime_pt::optical_guides(host.opacity_micromap)),
                        )
                        .with_pre_trace_pass((self.mode == Renderer::RealtimePt).then(|| {
                            realtime_pt::view_fog(host.opacity_micromap, !self.rr, self.rr)
                        }))
                        .specialize_any_hit_prefix(DecodeKey::UV_CONSTANTS),
                    Some(any_hit),
                    self.mode.uniform_bytes(),
                    self.mode.output(self.rr),
                )?
            };
        dispatch.prepare_instance_pipeline()?;
        if following.is_some() {
            dispatch.allocate_shader_history(16)?;
        }
        if self.mode == Renderer::RealtimePt {
            realtime_pt::initialize_tables(&mut dispatch)?;
            dispatch.initialize_atmosphere()?;
        }
        self.materials = 0;
        self.alias_offset = 0;
        self.presets = None;
        self.dispatch = Some(dispatch);
        self.invalidate_history(GlobalReset::SceneDomainReplaced);
        eprintln!(
            "Prepared {} closest-hit variants in {:.1} ms",
            keys.len(),
            start.elapsed().as_secs_f64() * 1000.0
        );
        self.hit_keys = keys;
        Ok(())
    }
    /// 在目录换代时上传与当前宿主纹理同代的材质资源。
    pub fn install_presets(&mut self, packet: &[u8]) -> Result<()> {
        self.install_material_atlas(Some(mers::material_resources(packet)?))
    }
    /// 地形撤下后安装生成本代 SBT 键的图集，上传成功才允许几何使用特化记录。
    /// 无预设的资源代清空旧地址，即使两个资源代恰好共用同一批解码键。
    pub fn install_material_atlas(&mut self, presets: Option<mers::Atlas>) -> Result<()> {
        let Some(presets) = presets else {
            self.materials = 0;
            self.alias_offset = 0;
            self.presets = None;
            return Ok(());
        };
        if self.mode == Renderer::RealtimePt {
            (self.materials, self.alias_offset) =
                upload_resources(self.dispatch()?, Some(&presets), presets.emitter_tables())?;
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

    /// 以本代 SBT 的记录顺序构建一个区块批次的几何。
    pub fn build_static_quads(
        &mut self,
        positions: Vec<[[f32; 3]; 4]>,
        attributes: Vec<u32>,
        indices: Vec<u32>,
        emission: Vec<f32>,
    ) -> Result<Vec<RayGeometry>> {
        self.build_static_section(positions, attributes, indices, emission)
            .map(|geometry| geometry.into_iter().collect())
    }

    /// 每个非空虚拟 section 返回唯一的 BLAS。空 section 不占用 TLAS 槽位。
    pub fn build_static_section(
        &mut self,
        positions: Vec<[[f32; 3]; 4]>,
        attributes: Vec<u32>,
        indices: Vec<u32>,
        emission: Vec<f32>,
    ) -> Result<Option<RayGeometry>> {
        geometry::build_static_quads_with_presets(
            self.mode,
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

    /// 分借同代只读材质和渲染线程独占的上传设备，允许建网与命令录制重叠。
    pub fn section_upload(&mut self) -> (SectionMaterials<'_>, Option<&mut RayDispatch>) {
        let materials = SectionMaterials {
            mode: self.mode,
            keys: &self.hit_keys,
            atlas: self.presets.as_ref(),
            mapped: self
                .dispatch
                .as_ref()
                .is_some_and(|d| d.micromap_limits().is_some()),
        };
        (materials, self.dispatch.as_mut())
    }
    /// 将 CPU 材质所有权交给构建批次。归还前只能使用已经上传的 GPU 资源绘制。
    pub fn take_frame_materials(&mut self) -> FrameMaterials {
        FrameMaterials {
            mode: self.mode,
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
        Option<&mers::Atlas>,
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
        if self.dispatch()?.extent() != (width as usize, height as usize) {
            self.dispatch()?.resize(PhysicalSize::new(width, height))?;
            if self.mode == Renderer::RealtimePt
                && self.sampling.primary_split()
                && width != 0
                && height != 0
            {
                // RR 的输入分辨率不超过输出分辨率，同一中间缓冲可跨质量档复用。
                let bytes = (u64::from(width) * u64::from(height))
                    .checked_mul(16)
                    .ok_or("primary radiance extent overflow")?;
                self.dispatch()?.allocate_shader_history(bytes)?;
            }
            self.invalidate_history(GlobalReset::RenderDomainChanged);
        }
        let snapshot = camera.snapshot_requested() && self.mode == Renderer::RealtimePt && !self.rr;
        if self.snapshot != snapshot {
            self.snapshot = snapshot;
            self.invalidate_history(GlobalReset::RenderDomainChanged);
        }
        if self.rr {
            let quality = laser_engine::streamline::Quality::try_from(camera.dlss_quality)?;
            if self.rr_quality != quality {
                self.invalidate_history(GlobalReset::RenderDomainChanged);
                self.rr_quality = quality;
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
            let [exposure, _, _, compression] =
                laser_engine::drt::PrimeDrtSettings::DEFAULT.to_array();
            let display = laser_engine::drt::PrimeDrtSettings::new(
                exposure,
                camera.hue_compensation,
                camera.saturation_compensation,
                compression,
            )?;
            self.dispatch()?.set_display_settings(display)?;
            self.dispatch()?
                .set_circular_bloom(camera.circular_bloom != 0)?;
            #[cfg(feature = "upload-bench")]
            let air = std::time::Instant::now();
            p.air = realtime_pt::Air::earth(self.dispatch()?, camera.position[1] as f32, p.sun)?;
            p.has_materials = u32::from(self.materials != 0);
            p.materials = self.materials;
            p.alias_offset = self.alias_offset;
            p.atlas_ticks = atlas_ticks;
            p.history_frames = if self.rr || snapshot {
                self.history.accepted_frames()
            } else {
                0
            };
            self.dispatch()?
                .freeze_exposure(snapshot && p.history_frames != 0);
            #[cfg(feature = "upload-bench")]
            {
                self.draw_times[1] = air.elapsed().as_nanos() as u64;
            }
            if self.rr {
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
                    let quality = self.rr_quality;
                    reconstruction::prepare(self.dispatch()?, p, quality)?;
                }
                #[cfg(feature = "upload-bench")]
                {
                    self.draw_times[2] = rr.elapsed().as_nanos() as u64;
                }
            }
            self.dispatch()?.set_pre_trace_enabled(camera.view_fog != 0);
            p.view_fog = self
                .dispatch()?
                .prepare_pre_trace_storage(realtime_pt::VIEW_FOG_BYTES_PER_PIXEL)?;
            p.view_fog_enabled = u32::from(p.view_fog != 0);
        }
        #[cfg(feature = "upload-bench")]
        let submit = std::time::Instant::now();
        let status = unsafe {
            self.dispatch()?.submit_to_atlases(
                uniforms.bytes(),
                target,
                atlas,
                Some((depth, 1.0)),
            )?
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiled_and_plain_quads_share_position_column_before_relative_rules() {
        let points = [[[1.0f32; 3]; 4], [[2.0; 3]; 4]];
        let mut attributes = vec![0; 19];
        attributes[..3].copy_from_slice(&[2, 1 << 26, 0x00ffffff]);
        attributes[3] = 1; // 第一个矩形使用规则表中偏移为 1 的规则。
        attributes.extend([6, 7]);
        let packed = Renderer::RealtimePt
            .quad_attributes(&points, attributes.clone(), &[0., 0.5])
            .unwrap();
        assert_eq!(&packed[..19], &attributes[..19]);
        assert_eq!(&packed[19..31], bytemuck::cast_slice::<_, u32>(&points[0]));
        assert_eq!(&packed[32..44], bytemuck::cast_slice::<_, u32>(&points[1]));
        assert_eq!(&packed[44..], &[0.5f32.to_bits(), 6, 7]);
        assert_eq!(
            Renderer::VanillaRt
                .quad_attributes(&points, attributes.clone(), &[0., 0.5])
                .unwrap(),
            attributes
        );
    }
}
