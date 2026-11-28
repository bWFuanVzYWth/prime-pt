//! 首命中光追程序与 CPU/GPU 共用的参数布局。
use laser_engine::vulkan::RayProgram;

/// 相机基向量、太阳方向与诊断视图选择，对应 first_hit.slang 的常量缓冲。
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct Params {
    pub camera: [[f32; 4]; 4],
    pub sun: [f32; 4],
    pub view: [u32; 4],
}

/// 创建首命中管线的 raygen、miss 和 closest-hit 程序描述。
pub fn program() -> RayProgram<'static> {
    RayProgram {
        raygen: include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main.spv")),
        miss: include_bytes!(concat!(env!("OUT_DIR"), "/miss_main.spv")),
        closest_hit: include_bytes!(concat!(env!("OUT_DIR"), "/closest_hit_main.spv")),
        specialization: &[],
        debug_info: cfg!(shader_debug_info),
    }
}

/// 裁切材质的 any-hit 程序。
pub const ANY_HIT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/any_hit_main.spv"));

/// 创建读取宿主图集的首命中管线的 raygen、miss 和 closest-hit 程序描述。
pub fn host_program() -> RayProgram<'static> {
    RayProgram {
        raygen: include_bytes!(concat!(env!("OUT_DIR"), "/host_raygen_main.spv")),
        miss: include_bytes!(concat!(env!("OUT_DIR"), "/host_miss_main.spv")),
        closest_hit: include_bytes!(concat!(env!("OUT_DIR"), "/host_closest_hit_main.spv")),
        specialization: &[],
        debug_info: cfg!(shader_debug_info),
    }
}

/// 裁切材质的 any-hit 程序。
pub const HOST_ANY_HIT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/host_any_hit_main.spv"));
