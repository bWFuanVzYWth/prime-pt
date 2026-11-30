//! 组装 Minecraft 光追管线与回放输出。
mod geometry;
mod replay;
pub use geometry::build_static_quads;
pub use laser_engine::vulkan::{BorrowedDevice, FrameStatus, RayGeometry};
use laser_engine::vulkan::{RayDispatch, TriangleScene};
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
        let mask = (3 << 24) | (1 << 28);
        colors.iter().all(|word| word & mask == 0)
    }
    /// PT 在 UV 列后保存求交三角形的原始位置，矩形偏移相对于规则表首。
    pub fn quad_attributes(
        self,
        points: &[[[f32; 3]; 4]],
        mut words: Vec<u32>,
    ) -> Result<Vec<u32>> {
        if self == Self::RealtimePt {
            let n = points.len();
            let vertices: &[u32] = bytemuck::cast_slice(points);
            let end = 1 + 9 * n;
            if words.first() != Some(&u32::try_from(n)?) || end > words.len() {
                return Err("invalid quad attributes".into());
            }
            words.splice(end..end, vertices.iter().copied());
        }
        Ok(words)
    }

    fn program(self, omm: bool) -> (laser_engine::vulkan::RayProgram<'static>, &'static [u8]) {
        match self {
            Self::RealtimePt => (
                realtime_pt::program(omm),
                if omm {
                    realtime_pt::ANY_HIT_OMM
                } else {
                    realtime_pt::ANY_HIT
                },
            ),
            Self::VanillaRt => (
                vanilla_rt::program(omm),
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
    sun: [f32; 3],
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

/// 用于实时显示的光追管线，在会话绑定时创建选中的管线。
#[derive(Default)]
pub struct LiveRenderer {
    mode: Renderer,
    frame: u32,
    dispatch: Option<RayDispatch>,
}

impl LiveRenderer {
    /// 创建指定模式的实时会话，管线随宿主设备一起绑定。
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
    pub unsafe fn bind_host(&mut self, host: BorrowedDevice) -> Result<()> {
        let (program, any_hit) = self.mode.program(host.opacity_micromap);
        let mut dispatch = unsafe {
            RayDispatch::new_borrowed(
                host,
                PhysicalSize::new(1, 1),
                empty_scene(),
                &[],
                program,
                Some(any_hit),
                self.mode.uniform_bytes(),
                laser_engine::vulkan::RayOutput::Rgba8,
            )?
        };
        dispatch.prepare_instance_pipeline()?;
        self.dispatch = Some(dispatch);
        Ok(())
    }
    /// 借用本会话初始化时选中的光追管线。
    pub fn dispatch(&mut self) -> Result<&mut RayDispatch> {
        self.dispatch
            .as_mut()
            .ok_or_else(|| "missing host device".into())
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
        let uniforms = self
            .mode
            .uniforms(basis, camera.face_light, camera.sun, self.frame);
        self.frame = self.frame.wrapping_add(1);
        let dispatch = self.dispatch()?;
        if dispatch.extent() != (width as usize, height as usize) {
            dispatch.resize(PhysicalSize::new(width, height))?;
        }
        Ok(unsafe {
            dispatch.submit_to_atlases(uniforms.bytes(), target, atlas, Some((depth, 1.0)))?
        })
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
            .quad_attributes(&points, attributes.clone())
            .unwrap();
        assert_eq!(&packed[..19], &attributes[..19]);
        assert_eq!(&packed[19..43], bytemuck::cast_slice::<_, u32>(&points));
        assert_eq!(&packed[43..], &[6, 7]);
        assert_eq!(
            Renderer::VanillaRt
                .quad_attributes(&points, attributes.clone())
                .unwrap(),
            attributes
        );
    }
}
