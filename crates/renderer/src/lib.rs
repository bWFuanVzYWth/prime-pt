//! 组装首命中管线、实时显示后处理与回放输出。
mod replay;
pub use laser_engine::vulkan::{BorrowedDevice, FrameStatus, RayGeometry};
use laser_engine::vulkan::{DisplayProgram, RayDispatch, TriangleScene};
pub use replay::{ReplayRegion, ReplayScene, replay};
use winit::dpi::PhysicalSize;
pub type Result<T> = laser_engine::capture::Result<T>;

/// 会话建立时固定管线，直至该代场景释放。
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Renderer {
    #[default]
    RealtimePt,
    VanillaRt,
}

impl Renderer {
    /// 输入每个 quad 的 RGB8 与标志字。全部无需裁切、裁背和透明覆盖判定时可标记 BLAS 为 opaque。
    pub fn opaque_quads(self, colors: &[u32]) -> bool {
        let mask = match self {
            Self::RealtimePt => 3 << 24,
            Self::VanillaRt => (3 << 24) | (1 << 28),
        };
        colors.iter().all(|word| word & mask == 0)
    }
    fn program(self) -> (laser_engine::vulkan::RayProgram<'static>, &'static [u8]) {
        match self {
            Self::RealtimePt => (realtime_pt::program(), realtime_pt::ANY_HIT),
            Self::VanillaRt => (vanilla_rt::program(), vanilla_rt::ANY_HIT),
        }
    }
    fn output(self) -> laser_engine::vulkan::RayOutput<'static> {
        match self {
            Self::VanillaRt => laser_engine::vulkan::RayOutput::Rgba8,
            Self::RealtimePt => DisplayProgram {
                spirv: include_bytes!(concat!(env!("OUT_DIR"), "/display.spv")),
                entry: c"display_main",
                workgroup: [8.try_into().unwrap(); 2],
                debug_info: cfg!(shader_debug_info),
            }
            .into(),
        }
    }
    fn uniforms(self, camera: mc_rt_surface::Camera, light: [f32; 6]) -> Uniforms {
        match self {
            Self::RealtimePt => Uniforms::Camera(camera),
            Self::VanillaRt => Uniforms::Lit(vanilla_rt::Params::new(camera, light)),
        }
    }
    fn uniform_bytes(self) -> usize {
        match self {
            Self::RealtimePt => size_of::<mc_rt_surface::Camera>(),
            Self::VanillaRt => size_of::<vanilla_rt::Params>(),
        }
    }
}

enum Uniforms {
    Camera(mc_rt_surface::Camera),
    Lit(vanilla_rt::Params),
}
impl Uniforms {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Camera(camera) => bytemuck::bytes_of(camera),
            Self::Lit(params) => bytemuck::bytes_of(params),
        }
    }
}

fn empty_scene() -> TriangleScene<'static> {
    TriangleScene {
        triangles: &[],
        storage: &[0; 8],
    }
}

/// Minecraft 转发的世界坐标和列主序矩阵，对应 Java 相机快照。
#[repr(C)]
pub struct CameraSnapshot {
    position: [f64; 3],
    rotation: [f32; 16],
    projection: [f32; 16],
    face_light: [f32; 6],
}

impl CameraSnapshot {
    fn basis(&self, origin: [i32; 3]) -> Option<mc_rt_surface::Camera> {
        let position = glam::DVec3::from_array(self.position)
            - glam::DVec3::from_array(origin.map(|s| f64::from(s) * 16.0));
        let basis = glam::Mat4::from_cols_array(&self.rotation).inverse();
        let right = self.projection[0].abs().recip();
        let up = self.projection[5].abs().recip();
        if !basis.is_finite() || !right.is_finite() || !up.is_finite() {
            return None;
        }
        Some([
            position.as_vec3().extend(0.).to_array(),
            (-basis.z_axis).to_array(),
            (right * basis.x_axis).to_array(),
            (up * basis.y_axis).to_array(),
        ])
    }
}

/// 用于实时显示的首命中管线，首次发布几何时创建设备。
#[derive(Default)]
pub struct LiveRenderer {
    mode: Renderer,
    dispatch: Option<RayDispatch>,
    host: Option<BorrowedDevice>,
}

impl LiveRenderer {
    /// 创建指定模式的实时会话，管线在首次提交时初始化。
    pub fn new(mode: Renderer) -> Self {
        Self {
            mode,
            ..Default::default()
        }
    }
    /// 当前会话选用的着色管线。
    pub fn mode(&self) -> Renderer {
        self.mode
    }

    /// 绑定宿主设备；其队列和设备须在会话销毁前保持有效。
    /// # Safety
    /// 调用方保证宿主满足 RayDispatch::new_borrowed 的所有设备与队列约束。
    pub unsafe fn bind_host(&mut self, host: BorrowedDevice) {
        self.dispatch = None;
        self.host = Some(host);
    }
    /// 首次使用时创建空场景；随后复用同一条宿主渲染管线。
    pub fn dispatch(&mut self) -> Result<&mut RayDispatch> {
        if self.dispatch.is_none() {
            let (program, any_hit) = self.mode.program();
            self.dispatch = Some(unsafe {
                RayDispatch::new_borrowed(
                    self.host.ok_or("missing host device")?,
                    PhysicalSize::new(1, 1),
                    empty_scene(),
                    &[],
                    program,
                    Some(any_hit),
                    self.mode.uniform_bytes(),
                    self.mode.output(),
                )?
            });
        }
        Ok(self.dispatch.as_mut().unwrap())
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
        width: u32,
        height: u32,
    ) -> Result<FrameStatus> {
        let Some(basis) = camera.basis(origin) else {
            return Ok(FrameStatus::Skipped);
        };
        let uniforms = self.mode.uniforms(basis, camera.face_light);
        let dispatch = self.dispatch()?;
        if dispatch.extent() != (width as usize, height as usize) {
            dispatch.resize(PhysicalSize::new(width, height))?;
        }
        Ok(unsafe {
            dispatch.submit_to_atlases(uniforms.bytes(), target, atlas, Some((depth, 1.0)))?
        })
    }
}
