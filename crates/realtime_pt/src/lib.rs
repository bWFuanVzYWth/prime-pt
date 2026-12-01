//! 逐帧独立采样的OpenPBR 路径追踪管线。
mod air;
pub use air::{Air, sky_resources};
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
    pub roulette_start: u32,
    pub seed: u32,
    pub sample_group: u32,
    pub history_read: u64,
    pub previous_camera: mc_rt_surface::Camera,
    pub history_write: u64,
    pub use_history: u32,
    pub same_camera: u32,
    pub history_frames: u32,
    pub padding: [u32; 3],
    pub air: Air,
    pub rr_planes: u64,
    pub rr_enabled: u32,
    pub rr_pad: u32,
    pub rr_jitter: [f32; 2],
}

/// 离屏线性累积使用同一条追踪路径及命中程序，仅替换 raygen 的输出格式。
pub fn accumulated_raygen(omm: bool, ser: bool) -> &'static [u8] {
    match (omm, ser) {
        (false, false) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_hdr.spv")),
        (false, true) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_ser_hdr.spv")),
        (true, false) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_hdr.spv")),
        (true, true) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_ser_hdr.spv")),
    }
}

// std140 嵌套结构体必须从 16 B 边界开始。
const _: () = assert!(std::mem::offset_of!(Params, air) == 224);

/// 独立 RR 导引程序，与照明管线共享相同的材质记录及覆盖率规则。
pub fn optical_guides(omm: bool) -> (&'static [u8], &'static [u8]) {
    let raygen: &[u8] = if omm {
        include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_guides.spv"))
    } else {
        include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_guides.spv"))
    };
    (
        raygen,
        include_bytes!(concat!(env!("OUT_DIR"), "/closest_hit_main_guides.spv")),
    )
}
