//! 读取沿用旧 Prime PT `capture_tests.rs` 布局的场景快照。
use crate::Result;
use prime_renderer::{ReplayRegion, ReplayScene};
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
    let flags = materials
        .chunks_exact(112)
        .map(|material| {
            let flags = u32::from_le_bytes(material[72..76].try_into().unwrap());
            let [u0, v0, u1, v1]: [f32; 4] = bytemuck::pod_read_unaligned(&material[80..96]);
            let x0 = ((u0 * width as f32).floor() as u32).min(width - 1);
            let y0 = ((v0 * height as f32).floor() as u32).min(height - 1);
            let x1 = ((u1 * width as f32).ceil() as u32).clamp(x0 + 1, width);
            let y1 = ((v1 * height as f32).ceil() as u32).clamp(y0 + 1, height);
            let cutout = flags & 8 != 0;
            let blend = !cutout
                && (y0..y1).any(|y| {
                    let row = y as usize * width as usize;
                    atlas[4 * (row + x0 as usize)..4 * (row + x1 as usize)]
                        .chunks_exact(4)
                        .any(|rgba| rgba[3] < 255)
                });
            (u32::from(cutout) << 24)
                | (u32::from(flags & 32 != 0) << 25)
                | (u32::from(blend) << 28)
        })
        .collect::<Vec<_>>();
    let mut meshes = Vec::new();
    for _ in 0..regions {
        let key = frame.pod::<[i32; 3]>()?;
        frame.take(16)?;
        let count = u32::try_from(frame.pod::<u64>()?)?;
        if count == 0 {
            continue;
        }
        if count as usize > frame.0.len() / 96 {
            return Err("truncated region".into());
        }
        let mut positions = Vec::with_capacity(count as usize);
        // 与 VirtualSection::pack_over 的普通模型面布局一致。
        let mut attributes = vec![0u32; 1 + 9 * count as usize];
        attributes[0] = count;
        for i in 0..count as usize {
            let uv = frame.pod::<[u32; 8]>()?;
            let tint = frame
                .pod::<[f32; 3]>()?
                .map(|v| (v.clamp(0., 1.) * 255.).round() as u32);
            let material = *flags
                .get(frame.pod::<u32>()? as usize)
                .ok_or("invalid material index")?;
            let points = frame.pod::<[[f32; 3]; 4]>()?;
            attributes[1 + i] =
                tint[0] << 16 | tint[1] << 8 | tint[2] | material | face_direction(&points) << 29;
            let offset = 1 + count as usize + 8 * i;
            attributes[offset..offset + 8].copy_from_slice(&uv);
            positions.push(points);
        }
        let offset = std::array::from_fn(|i| (f64::from(key[i]) * 64. - anchor[i]) as f32);
        meshes.push(ReplayRegion {
            positions,
            attributes,
            offset,
        });
    }
    if !frame.0.is_empty() {
        return Err("unexpected frame trailer".into());
    }
    Ok(ReplayScene {
        sun,
        camera,
        extent,
        atlas_size: [width, height],
        atlas: atlas.to_vec(),
        regions: meshes,
    })
}

// 旧捕获只有顶点绕序；转换为游戏模型使用的 Direction.ordinal() + 1。
fn face_direction(points: &[[f32; 3]; 4]) -> u32 {
    let [a, b, c, _] = *points;
    let edge = |p: [f32; 3]| [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
    let [x, y, z] = edge(b);
    let [u, v, w] = edge(c);
    let [nx, ny, nz] = [y * w - z * v, z * u - x * w, x * v - y * u];
    if ny.abs() >= nx.abs().max(nz.abs()) {
        1 + u32::from(ny >= 0.)
    } else if nz.abs() >= nx.abs() {
        3 + u32::from(nz >= 0.)
    } else {
        5 + u32::from(nx >= 0.)
    }
}
