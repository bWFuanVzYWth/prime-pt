//! 读取沿用旧 Prime PT `capture_tests.rs` 布局的场景快照。
use crate::Result;
use prime_renderer::{ReplayScene, TriangleInstance};
use std::{fs, path::Path};

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(len).ok_or("truncated capture")?;
        self.0 = tail;
        Ok(head)
    }
    fn pod<T: bytemuck::Pod>(&mut self) -> Result<T> {
        Ok(bytemuck::pod_read_unaligned(self.take(size_of::<T>())?))
    }
    fn blob(&mut self) -> Result<&'a [u8]> {
        let len = self.pod::<u64>()?.try_into()?;
        self.take(len)
    }
}

/// 解码旧版小端快照，保留 region 局部坐标与实例变换。
pub(crate) fn read(dir: &Path) -> Result<ReplayScene> {
    if fs::read(dir.join("complete"))? != b"PRSCENE1\n" {
        return Err("incomplete capture".into());
    }
    let bytes = fs::read(dir.join("frame.bin"))?;
    let mut frame = Reader(&bytes);
    if frame.take(8)? != b"PRSCENE1" {
        return Err("invalid frame magic".into());
    }
    let generation = frame.pod::<u64>()?;
    let anchor: [f64; 3] = frame.pod()?;
    let camera = frame.pod()?;
    let sun = frame.pod()?;
    frame.take(8 + 16 + 8)?; // exposure、海平面、介质与光照增益
    let extent: [u32; 2] = frame.pod()?;
    if extent.contains(&0) {
        return Err("empty camera extent".into());
    }
    frame.take(28)?;
    let regions = frame.pod::<u64>()?;
    let bytes = fs::read(dir.join(format!("resources-{generation}.bin")))?;
    let mut assets = Reader(&bytes);
    if !matches!(assets.take(8)?, b"PRASSET1" | b"PRASSET2") || assets.pod::<u64>()? != generation {
        return Err("invalid asset generation or format".into());
    }
    let [width, height] = assets.pod::<[u32; 2]>()?;
    let materials = assets.blob()?;
    assets.blob()?; // 发光 alias
    assets.blob()?; // 灯面
    let atlas = assets.blob()?;
    if width == 0
        || height == 0
        || u64::from(width) * u64::from(height) != (atlas.len() / 4) as u64
        || !atlas.len().is_multiple_of(4)
        || !materials.len().is_multiple_of(112)
    {
        return Err("invalid atlas or material table".into());
    }
    let mut quads = Vec::new();
    let mut triangles = Vec::new();
    let mut instances = Vec::new();
    let mut bases = Vec::new();
    for _ in 0..regions {
        let key = frame.pod::<[i32; 3]>()?;
        frame.take(16)?;
        let count = frame.pod::<u64>()?;
        if count == 0 {
            continue;
        }
        bases.push(u32::try_from(quads.len() / 48)?);
        let first = u32::try_from(triangles.len())?;
        for _ in 0..count {
            let attributes = frame.take(48)?;
            let material = u32::from_le_bytes(attributes[44..48].try_into()?);
            if material as usize >= materials.len() / 112 {
                return Err("invalid material index".into());
            }
            quads.extend_from_slice(attributes);
            let corners = frame.pod::<[[f32; 3]; 4]>()?.map(|[x, y, z]| [x, y, z, 0.]);
            let [a, b, c, d] = corners;
            triangles.extend([[a, b, c], [a, c, d]]);
        }
        let [x, y, z] = std::array::from_fn(|i| (f64::from(key[i]) * 64.0 - anchor[i]) as f32);
        instances.push(TriangleInstance {
            triangles: first..u32::try_from(triangles.len())?,
            transform: [1., 0., 0., x, 0., 1., 0., y, 0., 0., 1., z],
        });
    }
    if !frame.0.is_empty() {
        return Err("unexpected frame trailer".into());
    }
    // 表头后依次为实例的 quad 起点、quad 属性、材质与 RGBA8 图集。
    let quad = (5 + bases.len()) * 4;
    let material = quad + quads.len();
    let texels = material + materials.len();
    u32::try_from(texels + atlas.len())?;
    let mut storage =
        bytemuck::cast_slice(&[quad as u32, material as u32, texels as u32, width, height])
            .to_vec();
    storage.extend_from_slice(bytemuck::cast_slice(&bases));
    storage.extend(quads);
    storage.extend(materials);
    storage.extend(atlas);
    Ok(ReplayScene {
        camera,
        sun,
        extent,
        triangles,
        instances,
        storage,
    })
}
