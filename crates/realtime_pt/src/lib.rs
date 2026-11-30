//! 逐帧独立采样的漫反射路径追踪管线。
mc_rt_surface::ray_programs!();

/// 对应 path_trace.slang 的绑定 5。太阳向量由着色点指向太阳，零向量关闭太阳。
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
pub struct Params {
    pub camera: mc_rt_surface::Camera,
    pub sun: [f32; 3],
    pub frame: u32,
}
