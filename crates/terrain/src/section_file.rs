//! 离线地形导出与校验。格式或建网语义改变时递增版本。
use super::{Terrain, VirtualSection};
use bincode::Options;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
const FORMAT: &[u8; 8] = b"PTVS\x06\0\0\0";
// v5 及以前没有发光面外侧介质，按旧版空气起步。
const V5: &[u8; 8] = b"PTVS\x05\0\0\0";
// v4 未保留相接面的方块身份，不能在回放时区分同种接缝和异种接缝。
const V4: &[u8; 8] = b"PTVS\x04\0\0\0";
// v3 没有同色接缝与局部切分，旧快照只能按原几何回放。
const V3: &[u8; 8] = b"PTVS\x03\0\0\0";
// v2 载荷相同，但旧快照没有玻璃板邻域和水面接缝修正。允许按原指纹回放。
const PREVIOUS: &[u8; 8] = b"PTVS\x02\0\0\0";
const LEGACY: &[u8; 8] = b"PTVS\x01\0\0\0";
const MAX_BYTES: usize = 512 << 20;

/// 离线导出的目标目录和源资源指纹。
pub struct SectionExporter {
    root: PathBuf,
    catalog: blake3::Hasher,
}

impl SectionExporter {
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

    /// 从当前捕获重建一个区块，写入文件并逐槽回读核验，返回索引用的指纹。
    pub fn export(
        &self,
        terrain: &mut Terrain,
        coord: [i32; 3],
        packet: &[u8],
        mask: u64,
    ) -> io::Result<[u8; 32]> {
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
        terrain.prepare_workers().map_err(io::Error::other)?;
        let slots = input.0;
        let mut hash = self.catalog.clone();
        hash.update(bytemuck::bytes_of(&coord))
            .update(&mask.to_le_bytes())
            .update(slots);
        let key = hash.finalize();
        let path = section_path(&self.root, coord);
        let mut batch = VirtualSection::default();
        terrain
            .build_captured(slots, &mut batch, mask)
            .map_err(io::Error::other)?;
        batch.save(&path, key.as_bytes())?;
        if batch != VirtualSection::load(&path, key.as_bytes())? {
            return Err(io::Error::other("virtual section readback mismatch"));
        }
        Ok(*key.as_bytes())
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
        for slot in &self.sections {
            if let super::virtual_section::Section::Geometry(mesh) = slot {
                for cell in &mesh.cells {
                    bincode::options()
                        .serialize_into(&mut raw, &cell.light_medium)
                        .map_err(io::Error::other)?;
                }
            }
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
    /// 校验版本、输入指纹与载荷后恢复全部槽。
    pub fn load(path: &Path, key: &[u8; 32]) -> io::Result<Self> {
        let mut file = fs::File::open(path)?;
        let mut header = [0; 80];
        file.read_exact(&mut header)?;
        let legacy = &header[..8] == LEGACY;
        if ![LEGACY, PREVIOUS, V3, V4, V5, FORMAT]
            .iter()
            .any(|v| &header[..8] == *v)
            || &header[8..40] != key
        {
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
        for slot in &mut batch.sections {
            if let super::virtual_section::Section::Geometry(mesh) = slot {
                if legacy || &header[..8] == PREVIOUS {
                    mesh.restore_cutout();
                }
                if &header[..8] == FORMAT {
                    for cell in &mut mesh.cells {
                        cell.light_medium = bincode::options()
                            .deserialize_from(&mut input)
                            .map_err(io::Error::other)?;
                    }
                }
                mesh.index_cells();
            }
        }
        if !input.is_empty() {
            return Err(io::Error::other("trailing virtual section bytes"));
        }
        if legacy {
            super::rectangle::restore_contacts(&mut batch);
        }
        Ok(batch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mesh;

    #[test]
    fn previous_cutout_never_enters_a_medium() {
        let mut mesh = Mesh::default();
        mesh.colors.extend([0x53ffffff, 0x50ffffff, 0x41ffffff]);
        mesh.restore_cutout();
        assert_eq!(mesh.colors, [0x43ffffff, 0x50ffffff, 0x41ffffff]);
    }

    #[test]
    fn export_preserves_unavailable_empty_and_geometry_bitwise() {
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
        let mut previous = valid.clone();
        previous[..8].copy_from_slice(PREVIOUS);
        fs::write(&path, previous).unwrap();
        assert!(original == VirtualSection::load(&path, &key).unwrap());
        for offset in [0, 5, 79, valid.len() - 1] {
            let mut corrupt = valid.clone();
            corrupt[offset] ^= 1;
            fs::write(&path, corrupt).unwrap();
            assert!(VirtualSection::load(&path, &key).is_err());
            original.save(&path, &key).unwrap();
            assert!(original == VirtualSection::load(&path, &key).unwrap());
        }
    }
}
