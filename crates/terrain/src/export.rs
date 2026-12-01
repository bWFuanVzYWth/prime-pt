//! 离屏场景引用一次已完成导出的模型目录、区块版本和同一布局的静态颜色图集。
use bincode::Options;
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};
const VERSION: &[u8; 8] = b"PTSCENE1";
const LIMIT: u64 = 1 << 30;

/// 索引发布后只读。每个坐标的指纹对应本次导出的网格，实时覆盖旧文件后需重新导出。
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ExportResources {
    pub catalog_hash: [u8; 32],
    pub rgba: Vec<u8>,
    pub presets: Vec<u8>,
    pub sections: Vec<([i32; 3], [u8; 32])>,
}

impl ExportResources {
    /// 在全部区块与模型目录写入完成后发布索引。
    pub fn save(&self, root: &Path) -> io::Result<()> {
        let bytes = bincode::options()
            .with_limit(LIMIT)
            .serialize(self)
            .map_err(io::Error::other)?;
        let compressed = zstd::bulk::compress(&bytes, 1)?;
        let mut file = tempfile::NamedTempFile::new_in(root)?;
        file.write_all(VERSION)?;
        file.write_all(blake3::hash(&compressed).as_bytes())?;
        file.write_all(&compressed)?;
        file.persist(root.join("scene.bin"))?;
        Ok(())
    }

    /// 校验版本与内容摘要，并与调用者已读取的模型目录匹配。
    pub fn load(root: &Path, catalog: &[u8]) -> io::Result<Self> {
        let mut file = fs::File::open(root.join("scene.bin")).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("cannot open scene.bin; rerun the world export: {e}"),
            )
        })?;
        let mut header = [0; 40];
        file.read_exact(&mut header)?;
        if &header[..8] != VERSION || file.metadata()?.len() > LIMIT {
            return Err(io::Error::other("incompatible scene export"));
        }
        let mut compressed = Vec::new();
        file.read_to_end(&mut compressed)?;
        if blake3::hash(&compressed).as_bytes() != &header[8..] {
            return Err(io::Error::other("damaged scene export"));
        }
        let reader = zstd::stream::read::Decoder::new(&compressed[..])?;
        let scene: Self = bincode::options()
            .with_limit(LIMIT)
            .deserialize_from(reader)
            .map_err(io::Error::other)?;
        if &scene.catalog_hash != blake3::hash(catalog).as_bytes() {
            return Err(io::Error::other("export catalog mismatch"));
        }
        Ok(scene)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_requires_the_matching_catalog_and_intact_resources() {
        let root = tempfile::tempdir().unwrap();
        let catalog = b"catalog";
        let original = ExportResources {
            catalog_hash: *blake3::hash(catalog).as_bytes(),
            rgba: vec![1, 2, 3, 255],
            presets: vec![9],
            sections: vec![([-3, 0, 9], [7; 32])],
        };
        original.save(root.path()).unwrap();
        let loaded = ExportResources::load(root.path(), catalog).unwrap();
        assert_eq!(loaded.rgba, original.rgba);
        assert_eq!(loaded.sections, original.sections);
        assert_eq!(loaded.presets, original.presets);
        assert!(ExportResources::load(root.path(), b"other").is_err());
        let path = root.path().join("scene.bin");
        let mut damaged = fs::read(&path).unwrap();
        *damaged.last_mut().unwrap() ^= 1;
        fs::write(path, damaged).unwrap();
        assert!(ExportResources::load(root.path(), catalog).is_err());
    }
}
