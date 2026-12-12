//! 逐帧独立采样的OpenPBR 路径追踪管线。
mod air;
mod sensor;
mod spectral_sampling;
pub use air::Air;
// 阶段函数全部内联进 raygen，生产管线不安装 callable SBT。
mc_rt_surface::ray_programs!();

/// PT 管线的采样策略。位掩码只在会话创建时跨 FFM 传入。
#[derive(Clone, Copy, Default)]
pub struct SamplingStrategies(u32);

impl SamplingStrategies {
    /// 低三位选择平衡 MIS、线性轮盘赌和线性菲涅尔提案，第四位启用实时首面双 pass，
    /// 第五位启用太阳镜面链，离线和实时共享。
    pub fn from_bits(bits: u32) -> Option<Self> {
        (bits & !31 == 0).then_some(Self(bits))
    }

    /// 启用太阳镜面链，其余策略保持不变。
    pub fn with_specular_chain(self) -> Self {
        Self(self.0 | 16)
    }

    /// raygen 的 SpecId 0..=3。miss 只使用同一个 MIS 值（SpecId 0）。
    pub fn constants(self) -> [u32; 4] {
        [
            self.0 & 1,
            (self.0 >> 1) & 1,
            (self.0 >> 2) & 1,
            (self.0 >> 4) & 1,
        ]
    }

    /// 仅在宿主选择实时 PT 双样本时为真。
    pub fn primary_split(self) -> bool {
        self.0 & 8 != 0
    }
}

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
    /// 与跨通道工作地址分开判断，避免 shader 为指针判空引入 Int64 能力。
    pub view_fog_enabled: u32,
    pub padding: u32,
    pub air: Air,
    pub rr_jitter: [f32; 2],
    /// 每个输入像素 VIEW_FOG_BYTES_PER_PIXEL 字节的波长投影；零地址跳过视距雾。
    pub view_fog: u64,
}

/// 离屏 VCM 的发射、相机、透明测试与独立相机探测程序。
#[cfg(feature = "vcm")]
pub fn vcm_program() -> (
    laser_vulkan::RayProgram<'static>,
    [&'static [u8]; 1],
    &'static [u8],
    &'static [u8],
) {
    macro_rules! stage {
        ($name:literal) => {{
            let bytes: &'static [u8] =
                include_bytes!(concat!(env!("OUT_DIR"), "/vcm_", $name, ".spv"));
            bytes
        }};
    }
    (
        laser_vulkan::RayProgram {
            callables: &[],
            raygen: stage!("emit"),
            miss: stage!("miss"),
            closest_hit: stage!("hit"),
            specialization: &[],
            debug_info: cfg!(shader_debug_info),
        },
        [stage!("gather")],
        stage!("any_hit"),
        stage!("probe"),
    )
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

/// 首面分离的两个实时 raygen。先写绑定 10 的 FP32 辐射，第二条路径完成后发布均值。
pub fn primary_raygens(omm: bool, ser: bool, rr: bool) -> [&'static [u8]; 2] {
    macro_rules! pair {
        ($features:literal, $output:literal) => {
            [
                include_bytes!(concat!(
                    env!("OUT_DIR"),
                    "/raygen_main",
                    $features,
                    "_primary0_",
                    $output,
                    ".spv"
                )),
                include_bytes!(concat!(
                    env!("OUT_DIR"),
                    "/raygen_main",
                    $features,
                    "_primary1_",
                    $output,
                    ".spv"
                )),
            ]
        };
    }
    match (omm, ser, rr) {
        (false, false, false) => pair!("", "hdr"),
        (false, false, true) => pair!("", "rr"),
        (false, true, false) => pair!("_ser", "hdr"),
        (false, true, true) => pair!("_ser", "rr"),
        (true, false, false) => pair!("_omm", "hdr"),
        (true, false, true) => pair!("_omm", "rr"),
        (true, true, false) => pair!("_omm_ser", "hdr"),
        (true, true, true) => pair!("_omm_ser", "rr"),
    }
}

/// 与累积 raygen 使用相同的种子、采样组和重投影载荷。
pub const ACCUMULATED_HIT: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/closest_hit_main_hdr.spv"));

// std140 嵌套结构体必须从 16 B 边界开始。
const _: () = assert!(std::mem::offset_of!(Params, air) == 224);
const _: () = assert!(std::mem::offset_of!(Params, view_fog) == 296);

/// Guide 后、PT 前的独立视距雾程序；覆盖率和主 PT 共享，廉价命中只返回几何距离。
pub fn view_fog(omm: bool, offline: bool, rr: bool) -> [&'static [u8]; 3] {
    let raygen: &[u8] = match (omm, offline, rr) {
        (false, false, false) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_fog.spv")),
        (false, true, false) => {
            include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_fog_hdr.spv"))
        }
        (false, false, true) => include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_fog_rr.spv")),
        (false, true, true) => {
            include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_fog_hdr_rr.spv"))
        }
        (true, false, false) => {
            include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_fog.spv"))
        }
        (true, true, false) => {
            include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_fog_hdr.spv"))
        }
        (true, false, true) => {
            include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_fog_rr.spv"))
        }
        (true, true, true) => {
            include_bytes!(concat!(env!("OUT_DIR"), "/raygen_main_omm_fog_hdr_rr.spv"))
        }
    };
    [
        raygen,
        include_bytes!(concat!(env!("OUT_DIR"), "/miss_main_fog.spv")),
        include_bytes!(concat!(env!("OUT_DIR"), "/closest_hit_main_fog.spv")),
    ]
}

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

#[cfg(test)]
mod tests {
    use super::SamplingStrategies;

    #[test]
    fn specular_chain_is_independent_of_primary_split() {
        for bits in 0..32 {
            let sampling = SamplingStrategies::from_bits(bits).unwrap();
            assert_eq!(sampling.primary_split(), bits & 8 != 0);
            assert_eq!(
                sampling.constants(),
                [0, 1, 2, 4].map(|shift| (bits >> shift) & 1)
            );
            assert_eq!(sampling.with_specular_chain().constants()[3], 1);
        }
        assert!(SamplingStrategies::from_bits(32).is_none());
    }

    /// 引擎设备契约未启用 16/64 位标量算术；跨阶段打包不得暗中增加这些能力。
    #[test]
    fn view_fog_does_not_require_extra_scalar_capabilities() {
        for omm in [false, true] {
            let mut shaders = Vec::new();
            for offline in [false, true] {
                for rr in [false, true] {
                    shaders.extend(super::view_fog(omm, offline, rr));
                }
            }
            shaders.extend(super::optical_guides(omm));
            for code in shaders {
                let words: Vec<u32> = code
                    .chunks_exact(4)
                    .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                    .collect();
                assert_eq!(words[0], 0x07230203);
                let mut cursor = 5;
                while cursor < words.len() {
                    let count = (words[cursor] >> 16) as usize;
                    assert!(count > 0);
                    if words[cursor] & 65535 == 17 {
                        assert!(
                            ![9, 10, 11, 22].contains(&words[cursor + 1]),
                            "unexpected scalar SPIR-V capability {}",
                            words[cursor + 1]
                        );
                    }
                    cursor += count;
                }
            }
        }
    }
}

include!(concat!(env!("OUT_DIR"), "/fog_layout.rs"));
