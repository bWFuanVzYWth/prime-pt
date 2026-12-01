//! 缓存只加速从捕获输入到 CPU 网格的转换。格式、建网语义或状态对协议改变时递增版本。
use super::{Terrain, VirtualSection};
use bincode::Options;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
const FORMAT: &[u8; 8] = b"PTVS\x01\0\0\0";
const MAX_BYTES: usize = 512 << 20;

/// 一次模型目录安装期间的缓存。路径仅定位候选项，命中须同时验证资源、坐标与完整捕获。
pub struct SectionCache {
    root: PathBuf,
    catalog: blake3::Hasher,
}

impl SectionCache {
    /// 绑定当前资源目录以及影响建网的渲染模式。目录内容在首次写入时创建。
    pub fn new(root: PathBuf, catalog: &[u8], physical: bool) -> Self {
        let mut hash = blake3::Hasher::new();
        hash.update(FORMAT)
            .update(&[physical as u8])
            .update(catalog);
        Self {
            root,
            catalog: hash,
        }
    }

    /// 混入 OMM 输入与设备细分上限，防止复用不同硬件映射表的索引。
    pub fn opacity(&mut self, digest: [u8; 32], limits: [u32; 2]) {
        self.catalog
            .update(b"OMM")
            .update(&digest)
            .update(bytemuck::bytes_of(&limits));
    }

    /// 对资源代附属数据取摘要，避免一直持有原始透明度图集。
    pub fn digest(bytes: &[u8]) -> [u8; 32] {
        *blake3::hash(bytes).as_bytes()
    }

    /// 一个坐标只保留最近的完整版本。先安装捕获时新发现的遮挡关系，再尝试复用网格。
    /// 实时调用忽略磁盘写入失败；离线导出要求落盘并逐槽与内存网格比对。
    fn resolve(
        &self,
        terrain: &mut Terrain,
        coord: [i32; 3],
        packet: &[u8],
        mask: u64,
        verify: bool,
    ) -> io::Result<(VirtualSection, [u8; 32])> {
        let mut input = super::Reader(packet);
        if input.word().map_err(io::Error::other)? != 0 {
            return Err(io::Error::other("unexpected atlas"));
        }
        for _ in 0..2 {
            if !input.sub().map_err(io::Error::other)?.0.is_empty() {
                return Err(io::Error::other("unexpected catalog increment"));
            }
        }
        let mut pairs = input.sub().map_err(io::Error::other)?;
        terrain.read_faces(&mut pairs).map_err(io::Error::other)?;
        let mut hash = self.catalog.clone();
        hash.update(bytemuck::bytes_of(&coord))
            .update(&mask.to_le_bytes())
            .update(input.0);
        let key = hash.finalize();
        // 空包只有槽号和类型，直接建立空槽比打开磁盘文件更便宜。
        if !verify && input.0.len() == mask.count_ones() as usize * 8 {
            let mut batch = VirtualSection::default();
            terrain
                .build_sections(input, &mut batch, mask)
                .map_err(io::Error::other)?;
            return Ok((batch, *key.as_bytes()));
        }
        let path = section_path(&self.root, coord);
        if let Ok(batch) = VirtualSection::load(&path, key.as_bytes()) {
            return Ok((batch, *key.as_bytes()));
        }
        let mut batch = VirtualSection::default();
        terrain
            .build_sections(input, &mut batch, mask)
            .map_err(io::Error::other)?;
        let stored = batch.save(&path, key.as_bytes());
        if verify {
            stored?;
            if batch != VirtualSection::load(&path, key.as_bytes())? {
                return Err(io::Error::other("virtual section readback mismatch"));
            }
        }
        Ok((batch, *key.as_bytes()))
    }
    /// 从当前世界捕获更新实时网格，磁盘不可用时直接使用新网格。
    pub fn capture(
        &self,
        terrain: &mut Terrain,
        coord: [i32; 3],
        packet: &[u8],
        mask: u64,
        verify: bool,
    ) -> io::Result<VirtualSection> {
        self.resolve(terrain, coord, packet, mask, verify)
            .map(|(batch, _)| batch)
    }
    /// 同步验证落盘的批次，返回离线索引应持有的源指纹。
    pub fn export(
        &self,
        terrain: &mut Terrain,
        coord: [i32; 3],
        packet: &[u8],
        mask: u64,
    ) -> io::Result<[u8; 32]> {
        self.resolve(terrain, coord, packet, mask, true)
            .map(|(_, key)| key)
    }
}

/// 按 virtual section 世界坐标定位磁盘文件，负坐标向下对齐。
pub fn section_path(root: &Path, [x, y, z]: [i32; 3]) -> PathBuf {
    root.join(format!("r.{}.{}", x.div_euclid(8), z.div_euclid(8)))
        .join(format!("{x}.{y}.{z}.pvs"))
}

impl VirtualSection {
    /// 写临时文件后原子替换旧版本。指纹由调用方根据完整输入和资源目录计算。
    pub fn save(&self, path: &Path, key: &[u8; 32]) -> io::Result<()> {
        let mut raw = Vec::new();
        for slot in &self.sections {
            bincode::options()
                .serialize_into(&mut raw, slot)
                .map_err(io::Error::other)?;
        }
        if raw.len() > MAX_BYTES {
            return Err(io::Error::other("virtual section too large"));
        }
        let payload = zstd::bulk::compress(&raw, 1)?;
        let parent = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(FORMAT)?;
        tmp.write_all(key)?;
        tmp.write_all(blake3::hash(&payload).as_bytes())?;
        tmp.write_all(&(raw.len() as u64).to_le_bytes())?;
        tmp.write_all(&payload)?;
        tmp.persist(path)?;
        Ok(())
    }
    /// 校验版本、输入指纹与载荷后恢复全部槽；任一读取错误均可按未命中处理。
    pub fn load(path: &Path, key: &[u8; 32]) -> io::Result<Self> {
        let mut file = fs::File::open(path)?;
        let mut header = [0; 80];
        file.read_exact(&mut header)?;
        if &header[..8] != FORMAT || &header[8..40] != key {
            return Err(io::Error::other("stale virtual section"));
        }
        let size = u64::from_le_bytes(header[72..].try_into().unwrap());
        if size > MAX_BYTES as u64 || file.metadata()?.len() > (MAX_BYTES + (2 << 20)) as u64 {
            return Err(io::Error::other("oversized virtual section"));
        }
        let mut payload = Vec::new();
        file.read_to_end(&mut payload)?;
        if blake3::hash(&payload).as_bytes() != &header[40..72] {
            return Err(io::Error::other("damaged virtual section"));
        }
        let raw = zstd::bulk::decompress(&payload, size as usize)?;
        if raw.len() as u64 != size {
            return Err(io::Error::other("invalid virtual section length"));
        }
        let mut input = &raw[..];
        let mut batch = Self::default();
        for slot in &mut batch.sections {
            *slot = bincode::options()
                .with_limit(size)
                .deserialize_from(&mut input)
                .map_err(io::Error::other)?;
        }
        if !input.is_empty() {
            return Err(io::Error::other("trailing virtual section bytes"));
        }
        Ok(batch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mesh;

    #[test]
    fn cache_preserves_unavailable_empty_and_geometry_bitwise() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("mesh.pvs");
        let mut original = VirtualSection::default();
        let mut mesh = Mesh {
            world: [-64, 0, 128],
            ..Mesh::default()
        };
        mesh.quad(
            &[[0., 1., -0., f32::from_bits(0x7fc01234), -0.]; 4],
            [0.; 3],
            12,
            1,
            15,
        );
        mesh.fluid_uv.push([99; 9]);
        mesh.opacity.push((0, [3, 5]));
        original.replace(4, mesh);
        original.replace(63, Mesh::default());
        let key = [7; 32];
        original.save(&path, &key).unwrap();
        assert!(original == VirtualSection::load(&path, &key).unwrap());
        assert!(VirtualSection::load(&path, &[8; 32]).is_err());
        let valid = fs::read(&path).unwrap();
        for offset in [4, 79, valid.len() - 1] {
            let mut corrupt = valid.clone();
            corrupt[offset] ^= 1;
            fs::write(&path, corrupt).unwrap();
            assert!(VirtualSection::load(&path, &key).is_err());
            original.save(&path, &key).unwrap();
            assert!(original == VirtualSection::load(&path, &key).unwrap());
        }
    }

    #[test]
    fn capture_reuses_current_input_and_replaces_stale_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut terrain = Terrain::default();
        let root = dir.path().to_path_buf();
        let coord = [-1, 0, 0];
        let path = root.join("r.-1.0/-1.0.0.pvs");
        let cache = SectionCache::new(root.clone(), b"resources", true);
        let packet = |slot: u32| [0u32, 0, 0, 0, slot, 0];
        let first = packet(1);
        let a = cache
            .capture(&mut terrain, coord, bytemuck::bytes_of(&first), 2, true)
            .unwrap();
        let initial = fs::read(&path).unwrap();
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(10_000_000);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let b = cache
            .capture(&mut terrain, coord, bytemuck::bytes_of(&first), 2, true)
            .unwrap();
        assert!(a == b);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), old);
        let c = cache
            .capture(&mut terrain, coord, bytemuck::bytes_of(&packet(2)), 4, true)
            .unwrap();
        assert!(a != c);
        assert_ne!(fs::read(&path).unwrap(), initial);
        let cache = SectionCache::new(root, b"new atlas", true);
        cache
            .capture(&mut terrain, coord, bytemuck::bytes_of(&first), 2, true)
            .unwrap();
        let current = fs::read(&path).unwrap();
        assert_ne!(current, initial);
        let mut previous = current.clone();
        previous[4] = 0;
        fs::write(&path, previous).unwrap();
        cache
            .capture(&mut terrain, coord, bytemuck::bytes_of(&first), 2, true)
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), current);
    }
}
