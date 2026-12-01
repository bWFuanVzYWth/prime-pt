/// 平坦法线、零分布宽度、IOR 1.5 的缺省辅助纹素。
pub const DEFAULT_AUX: [u8; 4] = [128, 128, 0, 85];

/// 一个 mip 的整张帧表，行优先 RGBA8。
pub struct Level {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}
/// 各 mip 使用相同的帧编号；完全重复的动画只保存一帧。
pub struct Plane {
    images: Vec<Level>,
    columns: u32,
    frames: u32,
}
/// 解码好的材质。MERS 依次为金属、发光、粗糙和薄层散射；辅助图为法线 XY、分布宽度与 IOR。
pub struct Material {
    pub mers: Option<Plane>,
    pub auxiliary: Option<Plane>,
    pub color: Option<Plane>,
    pub emission_maximum: Option<f32>,
    pub subsurface: bool,
    pub has_normal: bool,
    pub constant_ior: Option<u8>,
}
impl Plane {
    /// 帧网格与每个 mip 的尺寸必须整除，RGBA8 存储覆盖所有帧。
    pub fn new(images: Vec<Level>, columns: u32, frames: u32) -> Result<Self, &'static str> {
        if columns == 0 || frames == 0 || columns > frames || images.is_empty() {
            return Err("invalid material frame grid");
        }
        let rows = frames.div_ceil(columns);
        if images.iter().any(|l| {
            l.width == 0
                || l.height == 0
                || !l.width.is_multiple_of(columns)
                || !l.height.is_multiple_of(rows)
                || (l.width as usize)
                    .checked_mul(l.height as usize)
                    .and_then(|n| n.checked_mul(4))
                    != Some(l.pixels.len())
        }) {
            return Err("invalid material plane");
        }
        Ok(Self {
            images,
            columns,
            frames,
        })
    }

    /// 各 mip 的紧密 RGBA8 帧表，从 mip 0 开始。
    pub fn levels(&self) -> &[Level] {
        &self.images
    }
    /// 返回帧表列数与有效帧数。
    pub fn layout(&self) -> [u32; 2] {
        [self.columns, self.frames]
    }

    /// 获取指定 mip 的单个纹素。静态平面与较短的材质动画复用最后一帧。
    pub fn texel(&self, mip: usize, frame: u32, x: u32, y: u32) -> Option<[u8; 4]> {
        let l = self.images.get(mip)?;
        let w = l.width / self.columns;
        let h = l.height / self.frames.div_ceil(self.columns);
        if x >= w || y >= h {
            return None;
        }
        let f = frame.min(self.frames - 1);
        let row = (f / self.columns * h + y) as usize;
        let col = (f % self.columns * w + x) as usize;
        let i = (row * l.width as usize + col) * 4;
        Some(l.pixels[i..i + 4].try_into().unwrap())
    }
}
/// 按宿主千分位动画进度插值已经解码的连续 MERS 通道。
pub fn blend_mers(a: [u8; 4], b: [u8; 4], progress: u16) -> [u8; 4] {
    let t = u32::from(progress.min(1000));
    std::array::from_fn(|i| {
        ((u32::from(a[i]) * (1000 - t) + u32::from(b[i]) * t + 500) / 1000) as u8
    })
}
