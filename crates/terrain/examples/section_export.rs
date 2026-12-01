//! 从离线 Minecraft 客户端的标准输入接收模型目录与逐批捕获。
use std::{
    fs,
    io::{self, Read, Write},
    path::PathBuf,
};
use terrain::{ExportResources, SectionExporter, Terrain, VirtualSection};
fn word(input: &mut impl Read) -> io::Result<i32> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    Ok(i32::from_be_bytes(bytes))
}
fn packet(input: &mut impl Read) -> io::Result<Vec<u8>> {
    let len = usize::try_from(word(input)?).map_err(io::Error::other)?;
    if len > 512 << 20 {
        return Err(io::Error::other("oversized capture"));
    }
    let mut bytes = vec![0; len];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}
fn main() -> io::Result<()> {
    let root = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or(io::Error::other("missing output directory"))?,
    );
    fs::create_dir_all(&root)?;
    let mut input = io::stdin().lock();
    let catalog = packet(&mut input)?;
    let exporter = SectionExporter::new(root.clone(), &catalog, true);
    let mut terrain = Terrain::default();
    terrain.enable_pbr();
    terrain
        .apply(&catalog, &mut VirtualSection::default(), 0)
        .map_err(io::Error::other)?;
    let mut resource_file = tempfile::NamedTempFile::new_in(&root)?;
    resource_file.write_all(&catalog)?;
    let mut resources = ExportResources {
        catalog_hash: *blake3::hash(&catalog).as_bytes(),
        rgba: packet(&mut input)?,
        presets: packet(&mut input)?,
        sections: Vec::new(),
    };
    drop(catalog);
    while word(&mut input)? != 0 {
        let coord = [word(&mut input)?, word(&mut input)?, word(&mut input)?];
        let mut mask = [0; 8];
        input.read_exact(&mut mask)?;
        let key = exporter.export(
            &mut terrain,
            coord,
            &packet(&mut input)?,
            u64::from_be_bytes(mask),
        )?;
        resources.sections.push((coord, key));
    }
    resource_file.persist(root.join("catalog.bin"))?;
    resources.save(&root)?;
    Ok(())
}
