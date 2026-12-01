//! 逐帧独立采样的OpenPBR 路径追踪管线。
mc_rt_surface::ray_programs!();

/// 对应 path_trace.slang 的绑定 5。太阳向量由着色点指向太阳，零向量关闭太阳。
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
pub struct Params {
    pub camera: mc_rt_surface::Camera,
    pub sun: [f32; 3],
    pub frame: u32,
    pub materials: u64,
    pub energy_lut: u64,
    pub atlas_ticks: [u32; 2],
    pub has_materials: u32,
    pub padding: u32,
}
