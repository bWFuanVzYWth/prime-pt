//! 逐帧独立采样的OpenPBR 路径追踪管线。
mod air;
mod sensor;
mod spectral_sampling;
pub use air::Air;
mc_rt_surface::ray_programs!();

/// 首次提交前安装sRGB8、OpenPBR能量、RGB光谱系数与CIE/D65表，由dispatch独占至会话结束。
/// 材质目录换代不需要重传；裸用 program() 的调用方也必须先调用此函数。
pub fn initialize_tables(dispatch: &mut laser_vulkan::RayDispatch) -> laser_vulkan::Result<()> {
    dispatch.set_shader_tables(
        &laser_engine::color::srgb8::decode_table(),
        laser_engine::openpbr::ENERGY_EXTENT,
        laser_engine::openpbr::energy_bytes(),
    )?;
    let texels = color::rgb_spectrum::texture_texels();
    let mut observer = sensor::observer_table();
    let lookup = spectral_sampling::Tables::new(&observer);
    observer.extend(lookup.basis_xyz);
    dispatch.set_spectrum_tables(
        bytemuck::cast_slice(&observer),
        color::rgb_spectrum::TEXTURE_EXTENT,
        bytemuck::cast_slice(&texels),
        (
            [
                spectral_sampling::WIDTH as u32,
                spectral_sampling::HEIGHT as u32,
            ],
            bytemuck::cast_slice(&lookup.texels),
        ),
    )
}

/// 对应 path_trace.slang 的绑定 5。太阳向量由着色点指向太阳，零向量关闭太阳。
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
pub struct Params {
    pub camera: mc_rt_surface::Camera,
    pub sun: [f32; 3],
    pub frame: u32,
    pub materials: u64,
    /// 保持随后 camera / Air 的 std140 对齐；能量表改用绑定 19。
    pub material_padding: [u32; 2],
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
    pub alias_offset: u32,
    pub padding: [u32; 2],
    pub air: Air,
    pub rr_jitter: [f32; 2],
}

/// 离屏累积 raygen 支持重投影与可配置的采样序列，须配套使用累积 closest-hit。
pub fn accumulated_raygen(omm: bool, ser: bool) -> &'static [u8] {
    match (omm, ser) {
        (false, false) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_hdr.spv")),
        (false, true) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_ser_hdr.spv")),
        (true, false) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_hdr.spv")),
        (true, true) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_ser_hdr.spv")),
    }
}

/// 写入 RR 的左上原点 RGBA16F 输入，离屏变体使用可配置的采样序列。
pub fn rr_raygen(omm: bool, ser: bool, offline: bool) -> &'static [u8] {
    match (omm, ser, offline) {
        (false, false, false) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_rr.spv")),
        (false, false, true) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_hdr_rr.spv")),
        (false, true, false) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_ser_rr.spv")),
        (false, true, true) => {
            include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_ser_hdr_rr.spv"))
        }
        (true, false, false) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_rr.spv")),
        (true, false, true) => {
            include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_hdr_rr.spv"))
        }
        (true, true, false) => {
            include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_ser_rr.spv"))
        }
        (true, true, true) => {
            include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_ser_hdr_rr.spv"))
        }
    }
}

/// 与累积 raygen 使用相同的种子、采样组和重投影载荷。
pub const ACCUMULATED_HIT: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/closest_hit_main_hdr.spv"));

// std140 嵌套结构体必须从 16 B 边界开始。
const _: () = assert!(std::mem::offset_of!(Params, air) == 224);

/// 独立 RR 导引程序，与照明管线共享相同的材质记录及覆盖率规则。
pub fn optical_guides(omm: bool) -> [&'static [u8]; 3] {
    let raygen: &[u8] = if omm {
        include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_guides.spv"))
    } else {
        include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_guides.spv"))
    };
    [
        raygen,
        include_bytes!(concat!(env!("OUT_DIR"), "/miss_main_guides.spv")),
        include_bytes!(concat!(env!("OUT_DIR"), "/closest_hit_main_guides.spv")),
    ]
}
