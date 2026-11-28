//! 组装首命中管线、实时显示后处理与回放输出。
mod replay;
pub use laser_engine::vulkan::{BorrowedDevice, FrameStatus, TriangleInstance};
use laser_engine::vulkan::{DisplayProgram, RayDispatch, TriangleScene};
pub use replay::{ReplayScene, replay};
use winit::dpi::PhysicalSize;
pub type Result<T> = laser_engine::capture::Result<T>;

fn create_dispatch(
    size: PhysicalSize<u32>,
    validate: bool,
    scene: TriangleScene<'_>,
    instances: &[TriangleInstance],
    display: Option<DisplayProgram<'_>>,
) -> Result<RayDispatch> {
    Ok(RayDispatch::new_instanced(
        None,
        size,
        validate,
        scene,
        instances,
        pre_trace::program(),
        Some(pre_trace::ANY_HIT),
        size_of::<pre_trace::Params>(),
        display,
    )?)
}

/// Minecraft 转发的世界坐标和列主序矩阵，对应 Java 相机快照。
#[repr(C)]
pub struct CameraSnapshot {
    position: [f64; 3],
    rotation: [f32; 16],
    projection: [f32; 16],
}

impl CameraSnapshot {
    fn params(&self, origin: [i32; 3]) -> Option<pre_trace::Params> {
        let position = glam::DVec3::from_array(self.position)
            - glam::DVec3::from_array(origin.map(|s| f64::from(s) * 16.0));
        let basis = glam::Mat4::from_cols_array(&self.rotation).inverse();
        let right = self.projection[0].abs().recip();
        let up = self.projection[5].abs().recip();
        if !basis.is_finite() || !right.is_finite() || !up.is_finite() {
            return None;
        }
        Some(pre_trace::Params {
            camera: [
                position.as_vec3().extend(0.).to_array(),
                (-basis.z_axis).to_array(),
                (right * basis.x_axis).to_array(),
                (up * basis.y_axis).to_array(),
            ],
            sun: [0.; 4],
            view: [7, 0, 0, 0],
        })
    }
}

/// 用于实时显示的首命中管线，首次发布几何时创建设备。
#[derive(Default)]
pub struct LiveRenderer {
    dispatch: Option<RayDispatch>,
    host: Option<BorrowedDevice>,
}

impl LiveRenderer {
    /// 绑定宿主设备；其队列和设备须在会话销毁前保持有效。
    /// # Safety
    /// 调用方保证宿主满足 RayDispatch::new_borrowed 的所有设备与队列约束。
    pub unsafe fn bind_host(&mut self, host: BorrowedDevice) {
        self.dispatch = None;
        self.host = Some(host);
    }
    /// 发布局部坐标中的三角形与着色数据。
    pub fn upload(&mut self, vertices: &[[[f32; 4]; 3]], storage: &[u8]) -> Result<()> {
        let count = u32::try_from(vertices.len())?;
        let scene = TriangleScene {
            triangles: vertices,
            storage,
        };
        let instance = TriangleInstance {
            triangles: 0..count,
            transform: [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.],
        };
        let instances = if vertices.is_empty() {
            &[]
        } else {
            std::slice::from_ref(&instance)
        };
        if let Some(dispatch) = &mut self.dispatch {
            dispatch.replace_scene(scene, instances)?;
        } else {
            self.dispatch = Some(unsafe {
                RayDispatch::new_borrowed(
                    self.host.ok_or("missing host device")?,
                    PhysicalSize::new(1, 1),
                    scene,
                    instances,
                    pre_trace::host_program(),
                    Some(pre_trace::HOST_ANY_HIT),
                    size_of::<pre_trace::Params>(),
                    DisplayProgram {
                        spirv: include_bytes!(concat!(env!("OUT_DIR"), "/display.spv")),
                        entry: c"display_main",
                        workgroup: [8.try_into()?; 2],
                        debug_info: cfg!(shader_debug_info),
                    },
                )?
            });
        }
        Ok(())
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
        atlas: u64,
        width: u32,
        height: u32,
    ) -> Result<FrameStatus> {
        let Some(params) = camera.params(origin) else {
            return Ok(FrameStatus::Skipped);
        };
        let dispatch = self.dispatch.as_mut().ok_or("missing scene")?;
        if dispatch.extent() != (width as usize, height as usize) {
            dispatch.resize(PhysicalSize::new(width, height))?;
        }
        Ok(unsafe {
            dispatch.submit_to_image_with_depth(
                bytemuck::bytes_of(&params),
                target,
                atlas,
                Some((depth, 1.0)),
            )?
        })
    }
}
