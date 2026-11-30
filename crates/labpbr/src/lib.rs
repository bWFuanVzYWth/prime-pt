//! 将 LabPBR 的法线／镜面纹理编译为 RGBA8 的 MERS 和辅助图。输入为未做 sRGB 变换的原始数据字节。
mod encoding;
pub use encoding::{DEFAULT_AUX, Decoder};
use encoding::{
    encode, encode_ior, lab_f0, lab_ior, lab_ior_byte, lab_mers, srgb_decode, srgb_encode,
    standard_f0, unit,
};

/// 借用单张紧密排列的 RGBA8 源图，行序与 Minecraft 贴图相同。
#[derive(Clone, Copy)]
pub struct Image<'a> {
    width: u32,
    height: u32,
    pixels: &'a [u8],
}
impl<'a> Image<'a> {
    /// 检查非空尺寸和完整的 RGBA8 字节数。
    pub fn new(width: u32, height: u32, pixels: &'a [u8]) -> Result<Self, &'static str> {
        if width == 0
            || height == 0
            || width > 16384
            || height > 16384
            || pixels.len() != width as usize * height as usize * 4
        {
            return Err("invalid RGBA8 image");
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }
}
struct Layout {
    extent: [u32; 2],
    grid: [u32; 2],
    levels: usize,
}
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
struct Source<'a> {
    image: Image<'a>,
    extent: [u32; 2],
    columns: u32,
    frames: u32,
}
impl<'a> Source<'a> {
    fn new(sprite: &Layout, image: Image<'a>) -> Self {
        let [w, h] = sprite.extent;

        let [columns, rows] = sprite.grid;

        let (extent, columns, frames) = if image.width == w && image.height == h {
            ([image.width, image.height], 1, 1)
        } else if image.width.is_multiple_of(columns) && image.height.is_multiple_of(rows) {
            (
                [image.width / columns, image.height / rows],
                columns,
                columns * rows,
            )
        } else {
            ([image.width, image.height], 1, 1)
        };
        // A repeated source sheet is a static material plane, independently of host Color.
        // Exact row comparisons stop at the first difference; no extra image/cache is retained.
        let row_bytes = extent[0] as usize * 4;
        let stride = image.width as usize * 4;
        let repeated = frames > 1
            && (1..frames).all(|frame| {
                (0..extent[1]).all(|y| {
                    let first = y as usize * stride;
                    let at = (frame / columns * extent[1] + y) as usize * stride
                        + (frame % columns) as usize * row_bytes;
                    image.pixels[first..first + row_bytes] == image.pixels[at..at + row_bytes]
                })
            });
        Self {
            image,
            extent,
            columns: if repeated { 1 } else { columns },
            frames: if repeated { 1 } else { frames },
        }
    }
    fn pixel(&self, frame: u32, x: u32, y: u32) -> [u8; 4] {
        let frame = frame.min(self.frames - 1);
        let [w, h] = self.extent;
        let at = ((frame / self.columns * h + y) * self.image.width + frame % self.columns * w + x)
            as usize
            * 4;
        self.image.pixels[at..at + 4].try_into().unwrap()
    }
    fn sample(&self, frame: u32, uv: [f64; 2]) -> [u8; 4] {
        let [w, h] = self.extent;
        self.pixel(
            frame,
            (uv[0] * f64::from(w)).floor().clamp(0., f64::from(w - 1)) as u32,
            (uv[1] * f64::from(h)).floor().clamp(0., f64::from(h - 1)) as u32,
        )
    }
    fn mean(
        &self,
        frame: u32,
        bounds: [f64; 4],
        base: [u32; 2],
        adapt: impl Fn([u8; 4]) -> [f64; 4],
    ) -> [f64; 4] {
        let [w, h] = self.extent;
        let x0 = (bounds[0] * f64::from(w) / f64::from(base[0]))
            .floor()
            .clamp(0., f64::from(w - 1)) as u32;
        let y0 = (bounds[1] * f64::from(h) / f64::from(base[1]))
            .floor()
            .clamp(0., f64::from(h - 1)) as u32;
        let x1 = (bounds[2] * f64::from(w) / f64::from(base[0]))
            .ceil()
            .clamp(f64::from(x0 + 1), f64::from(w)) as u32;
        let y1 = (bounds[3] * f64::from(h) / f64::from(base[1]))
            .ceil()
            .clamp(f64::from(y0 + 1), f64::from(h)) as u32;
        let mut sum = [0.; 4];
        for y in y0..y1 {
            for x in x0..x1 {
                let value = adapt(self.pixel(frame, x, y));
                for i in 0..4 {
                    sum[i] += value[i];
                }
            }
        }
        let count = f64::from((x1 - x0) * (y1 - y0));
        sum.map(|v| v / count)
    }
}
impl Decoder {
    /// 以宿主各级颜色帧表定义布局，分别识别静态、重复和独立分辨率的 _n／_s 源图。
    /// 只有标准金属需要生成颜色覆盖；缺失输入保留宿主默认值。所有校验先于结果发布。
    pub fn decode(
        &self,
        extent: [u32; 2],
        colors: &[Image<'_>],
        normal: Option<Image<'_>>,
        specular: Option<Image<'_>>,
    ) -> Result<Material, &'static str> {
        let base = colors.first().ok_or("missing base color")?;
        let [w, h] = extent;
        if w == 0
            || h == 0
            || !base.width.is_multiple_of(w)
            || !base.height.is_multiple_of(h)
            || colors.len() > w.max(h).ilog2() as usize + 1
        {
            return Err("invalid sprite dimensions or mip count");
        }
        let grid = [base.width / w, base.height / h];
        for (m, c) in colors.iter().enumerate() {
            if c.width != (w >> m).max(1) * grid[0] || c.height != (h >> m).max(1) * grid[1] {
                return Err("invalid color mip layout");
            }
        }
        let sprite = Layout {
            extent,
            grid,
            levels: colors.len(),
        };
        let normal = normal.map(|s| Source::new(&sprite, s));
        let specular = specular.map(|s| Source::new(&sprite, s));
        let mut subsurface = false;
        let mut standard_metal = false;
        let mut ior = None;
        let emission = specular.as_ref().and_then(|s| {
            let first = s.image.pixels[1];
            let mut ior_identity = Some((lab_f0(first) as f32).to_bits());
            let mut maximum = None::<u8>;
            for p in s.image.pixels.as_chunks::<4>().0 {
                subsurface |= p[2] > 65;
                standard_metal |= (230..=237).contains(&p[1]);
                ior_identity = ior_identity.filter(|v| *v == (lab_f0(p[1]) as f32).to_bits());
                if p[3] != 255 {
                    maximum = Some(maximum.map_or(p[3], |v| v.max(p[3])));
                }
            }
            ior = ior_identity.map(|_| lab_ior_byte(first));
            maximum.map(|v| f32::from(encode(f64::from(v) / 254.)) / 255.)
        });
        let mers = specular.as_ref().map(|s| {
            compile(&sprite, s.columns, s.frames, |frame, bounds| {
                s.mean(frame, bounds, sprite.extent, lab_mers).map(encode)
            })
        });
        let has_normal = normal.is_some();
        let auxiliary = normal
            .as_ref()
            .or(specular.as_ref())
            .filter(|_| has_normal || ior != Some(DEFAULT_AUX[3]))
            .map(|layout| {
                let frames = normal
                    .as_ref()
                    .map_or(1, |s| s.frames)
                    .max(specular.as_ref().map_or(1, |s| s.frames));
                let columns = normal
                    .as_ref()
                    .filter(|s| s.frames > 1)
                    .or(specular.as_ref().filter(|s| s.frames > 1))
                    .unwrap_or(layout)
                    .columns;
                compile(&sprite, columns, frames, |frame, bounds| {
                    let direction = normal.as_ref().map_or([0., 0., 1., 0.], |s| {
                        s.mean(frame, bounds, sprite.extent, |p| {
                            let x = f64::from(p[0]) * (2. / 255.) - 1.;
                            let y = f64::from(p[1]) * (2. / 255.) - 1.;
                            let n = unit([x, y, (1. - x * x - y * y).max(0.).sqrt()]);
                            [n[0], n[1], n[2], 0.]
                        })
                    });
                    let ior_byte = ior.unwrap_or_else(|| {
                        encode_ior(specular.as_ref().map_or(1.5, |s| {
                            s.mean(frame, bounds, sprite.extent, |p| {
                                [lab_ior(p[1]), 0., 0., 0.]
                            })[0]
                        }))
                    });
                    self.normal_pixel([direction[0], direction[1], direction[2]], ior_byte)
                })
            });

        let color = specular.as_ref().filter(|_| standard_metal).map(|s| {
            let images = colors
                .iter()
                .enumerate()
                .map(|(m, image)| {
                    let [w, h] = extent.map(|n| (n >> m).max(1));
                    let mut pixels = image.pixels.to_vec();
                    for (i, pixel) in pixels.chunks_exact_mut(4).enumerate() {
                        let x = i as u32 % image.width;
                        let y = i as u32 / image.width;
                        let frame = (y / h) * grid[0] + x / w;
                        let green = s.sample(
                            frame,
                            [
                                (f64::from(x % w) + 0.5) / f64::from(w),
                                (f64::from(y % h) + 0.5) / f64::from(h),
                            ],
                        )[1];
                        if let Some(f0) = standard_f0(green) {
                            for (c, k) in pixel[..3].iter_mut().zip(f0) {
                                *c = encode(srgb_encode(srgb_decode(f64::from(*c) / 255.) * k));
                            }
                        }
                    }
                    Level {
                        width: image.width,
                        height: image.height,
                        pixels,
                    }
                })
                .collect();
            Plane {
                images,
                columns: grid[0],
                frames: grid[0] * grid[1],
            }
        });
        Ok(Material {
            mers,
            auxiliary,
            color,
            emission_maximum: emission.filter(|&v| v > 0.),
            subsurface,
            has_normal,
            constant_ior: ior,
        })
    }
}
fn compile(
    sprite: &Layout,
    columns: u32,
    frames: u32,
    filtered: impl Fn(u32, [f64; 4]) -> [u8; 4],
) -> Plane {
    let mut images = Vec::with_capacity(sprite.levels);
    for mip in 0..sprite.levels {
        let [w, h] = sprite.extent.map(|v| (v >> mip).max(1));
        let width = w * columns;
        let height = h * frames.div_ceil(columns);
        let scale = f64::from(1u32 << mip);
        let mut pixels = vec![0; width as usize * height as usize * 4];
        for frame in 0..frames {
            for y in 0..h {
                for x in 0..w {
                    let pixel = filtered(
                        frame,
                        [
                            f64::from(x) * scale,
                            f64::from(y) * scale,
                            f64::from(x + 1) * scale,
                            f64::from(y + 1) * scale,
                        ],
                    );
                    let at =
                        ((frame / columns * h + y) * width + frame % columns * w + x) as usize * 4;
                    pixels[at..at + 4].copy_from_slice(&pixel);
                }
            }
        }
        images.push(Level {
            width,
            height,
            pixels,
        });
    }
    Plane {
        images,
        columns,
        frames,
    }
}

impl Plane {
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
        let i = ((f / self.columns * h + y) * l.width + f % self.columns * w + x) as usize * 4;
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

#[cfg(test)]
mod tests;
