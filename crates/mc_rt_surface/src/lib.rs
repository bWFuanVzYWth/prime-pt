//! Minecraft RT 共用的相机基向量、表面采样与着色器构建入口。
mod material_key;
pub use material_key::{DecodeKey, UvRule};
/// 顺序为原点、前、右、上；后两项包含投影缩放。原点 w 为初始介质标志（0 空气，1 水）。
pub type Camera = [[f32; 4]; 4];

/// 导出调用方 crate 已编译的 SPIR-V 描述，由回放与实时管线共用。
#[macro_export]
macro_rules! ray_programs {
    () => {
        $crate::ray_programs!(&[]);
    };
    ($callables:expr) => {
        /// 创建光追管线的 raygen、miss 和 closest-hit 程序描述。
        pub fn program(omm: bool, ser: bool) -> laser_engine::vulkan::RayProgram<'static> {
            laser_engine::vulkan::RayProgram {
                callables: $callables,
                raygen: match (omm, ser) {
                    (false, false) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main.spv")),
                    (false, true) => {
                        include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_ser.spv"))
                    }
                    (true, false) => {
                        include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm.spv"))
                    }
                    (true, true) => {
                        include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_ser.spv"))
                    }
                },
                miss: include_bytes!(concat!(env!("OUT_DIR"), "/miss_main.spv")),
                closest_hit: include_bytes!(concat!(env!("OUT_DIR"), "/closest_hit_main.spv")),
                specialization: &[],
                debug_info: cfg!(shader_debug_info),
            }
        }

        /// 裁切材质的 any-hit 程序。
        pub const ANY_HIT_OMM: &[u8] =
            include_bytes!(concat!(env!("OUT_DIR"), "/any_hit_main_omm.spv"));
        /// 普通管线的裁切程序。
        pub const ANY_HIT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/any_hit_main.spv"));
    };
}

#[cfg(feature = "build")]
mod compiler;
#[cfg(feature = "build")]
pub use compiler::{SHADER_DIR, compile, compile_program, compile_ray_programs};
