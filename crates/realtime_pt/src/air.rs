use atmosphere::Parameters;
use bytemuck::{Pod, Zeroable};

/// 设备持有两组原生float4 SkyView与八波段太阳谱；disk是1−cos(角半径)。
#[repr(C)]
#[derive(Clone, Copy, Default, Zeroable, Pod)]
pub struct Air {
    sky_low: u64,
    sky_high: u64,
    parameters: u64,
    mapping: u64,
    sky_scale: f32,
    horizon: f32,
    spectral_padding: [u32; 2],
    solar_spectrum: [[f32; 4]; 2],
    disk: f32,
    sun_enabled: f32,
    simple_sun: f32,
    reserved: f32,
}

impl Air {
    /// 缺少海拔的旧回放沿用均匀天空和法向辐照度 π，圆盘角半径与 Earth 一致。
    pub fn simple(sun: [f32; 3]) -> Self {
        let angle = Parameters::earth().sun_angular_radius();
        let radiance = if sun != [0.; 3] && sun[1] > -angle.sin() {
            1. / angle.sin().powi(2)
        } else {
            0.
        };
        Self {
            disk: 2. * (0.5 * angle).sin().powi(2),
            sun_enabled: f32::from(radiance > 0.),
            simple_sun: radiance,
            ..Self::default()
        }
    }

    /// 根据绝对海拔与太阳高度建立当前帧的查表坐标、太阳圆盘辐亮度。
    /// world_y 是方块坐标，海平面 63 格对应旧版的 0.5 km。零太阳关闭天光。
    pub fn earth(
        dispatch: &mut laser_vulkan::RayDispatch,
        world_y: f32,
        sun: [f32; 3],
    ) -> laser_vulkan::Result<Self> {
        let p = Parameters::earth();
        let words = p.words();
        let h = (0.5 + (world_y - 63.) * 0.001).clamp(0., 36000.);
        let radius = f32::from_bits(words[11]);
        let horizon = -(h * (2. * radius + h)).sqrt() / (radius + h);
        let mu = sun[1].clamp(-1., 1.);
        let (parameters, mapping, sky) = if sun == [0.; 3] {
            (0, 0, [0; 2])
        } else {
            dispatch.sky_view_spectrum(h, mu.asin())?
        };
        let mut result = Self {
            sky_low: sky[0],
            sky_high: sky[1],
            parameters,
            mapping,
            horizon,
            ..Self::default()
        };
        // 只沿用旧场景的曝光标定标量；下方太阳与天空谱不由此RGB重建。
        let rgb = p.solar_irradiance_rgb();
        let scale = 8. / (0.2627002 * rgb[0] + 0.67799807 * rgb[1] + 0.059301715 * rgb[2]);
        result.sky_scale = if sky == [0; 2] { 0. } else { scale };
        let angle = p.sun_angular_radius();
        result.disk = 2. * (0.5 * angle).sin().powi(2);
        if sky != [0; 2] && mu.asin() + angle > horizon.asin() {
            result.solar_spectrum = dispatch.sky_sun_spectrum(h, mu, scale)?;
            result.sun_enabled = f32::from(result.solar_spectrum.iter().flatten().any(|&x| x > 0.));
        }
        Ok(result)
    }
}

// 与Slang的std140嵌套Air一致：四个地址32B，标量/显式padding16B，八波段32B，末尾标量16B。
const _: () = assert!(std::mem::size_of::<Air>() == 96);
const _: () = assert!(std::mem::offset_of!(Air, solar_spectrum) == 48);
