//! Minecraft 风格的透明合成与方块朝向着色渲染器。
mc_rt_surface::ray_programs!();

/// 当前维度的方块六向亮度随相机一起提交到绑定 5。
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct Params {
    camera: mc_rt_surface::Camera,
    face_light: [[f32; 4]; 2],
}
impl Params {
    /// 六向系数依次为下、上、北、南、西、东，方向索引 0 表示全亮。
    pub fn new(
        camera: mc_rt_surface::Camera,
        [down, up, north, south, west, east]: [f32; 6],
    ) -> Self {
        Self {
            camera,
            face_light: [[1., down, up, north], [south, west, east, 1.]],
        }
    }
}
