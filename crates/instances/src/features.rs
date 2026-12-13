//! 解析原版动态网格与同一帧的纹理快照。
use super::*;
use prime_renderer::{DecodeKey, RayGeometry, Renderer};

// 与 surface.slang 的 feature 面协议一致。
const FEATURE_HEADER: u32 = 1 << 30;
const EMISSIVE: u32 = 4;
const NO_SHADOW: u32 = 8;
const BEAM: u32 = 16;
const REPEAT: u32 = 32;
const FEATURE_FLAGS: u32 = 3 | EMISSIVE | NO_SHADOW | BEAM | REPEAT;

#[derive(Clone, Copy)]
struct Vertex {
    position: [f32; 3],
    uv: [u32; 2],
    argb: u32,
}

fn word(bytes: &mut &[u8]) -> Result<u32> {
    Ok(u32::from_le_bytes(take(bytes)?))
}

fn column(vertex: &[u8], offset: u32, length: usize) -> Result<&[u8]> {
    let offset = offset as usize;
    let end = offset
        .checked_add(length)
        .ok_or("feature vertex column overflow")?;
    vertex
        .get(offset..end)
        .ok_or_else(|| "invalid feature vertex column".into())
}

fn vertex(row: &[u8], position: u32, color: u32, uv: u32) -> Result<Vertex> {
    let mut coord = column(row, position, 12)?;
    let position = [word(&mut coord)?, word(&mut coord)?, word(&mut coord)?].map(f32::from_bits);
    let argb = if color == u32::MAX {
        u32::MAX
    } else {
        let [r, g, b, a] = column(row, color, 4)?.try_into()?;
        u32::from_be_bytes([a, r, g, b])
    };
    let uv = if uv == u32::MAX {
        [0; 2]
    } else {
        let mut uv = column(row, uv, 8)?;
        [word(&mut uv)?, word(&mut uv)?]
    };
    if !position.iter().all(|v| v.is_finite())
        || !uv.map(f32::from_bits).iter().all(|v| v.is_finite())
    {
        return Err("nonfinite feature vertex".into());
    }
    Ok(Vertex { position, uv, argb })
}

struct Mesh {
    corners: [Vertex; 4],
    flags: u32,
    texture: u32,
}

fn append(
    meshes: &mut Vec<Mesh>,
    vertices: &[Vertex],
    topology: u32,
    texture: u32,
    flags: u32,
) -> Result<()> {
    let mut quad = |indices: [usize; 4]| {
        let corners = indices.map(|i| vertices[i]);
        // 模型渲染器有时提交零面积装饰面。Vulkan 和光源树只需要有面积的面。
        if corners[0].position != corners[1].position && corners[1].position != corners[2].position
        {
            meshes.push(Mesh {
                corners,
                flags,
                texture,
            });
        }
    };
    match topology {
        4 if vertices.len().is_multiple_of(4) => {
            for first in (0..vertices.len()).step_by(4) {
                quad([first, first + 1, first + 2, first + 3]);
            }
        }
        3 if vertices.len().is_multiple_of(3) => {
            for first in (0..vertices.len()).step_by(3) {
                quad([first, first + 1, first + 2, first + 2]);
            }
        }
        5 => {
            for i in 2..vertices.len() {
                let a = i - 2 + (i & 1);
                let b = i - 1 - (i & 1);
                quad([a, b, i, i]);
            }
        }
        6 => {
            for i in 2..vertices.len() {
                quad([0, i - 1, i, i]);
            }
        }
        _ => return Err("invalid feature topology".into()),
    }
    Ok(())
}

/// 上传可见的动态网格。纹理、顶点和属性同属一个 BLAS 的几何所有者。
pub(super) fn build(renderer: &mut LiveRenderer, mut bytes: &[u8]) -> Result<Option<RayGeometry>> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let textures = word(&mut bytes)?;
    let spans = word(&mut bytes)?;
    let mut pixels = Vec::new();
    let mut offsets = Vec::new();
    for _ in 0..textures {
        let width = word(&mut bytes)?;
        let height = word(&mut bytes)?;
        let len = width
            .checked_mul(height)
            .and_then(|n| n.checked_mul(4))
            .filter(|&n| n > 0)
            .ok_or("invalid feature texture dimensions")? as usize;
        let (source, remaining) = bytes
            .split_at_checked(len)
            .ok_or("truncated feature texture")?;
        bytes = remaining;
        offsets.push(u32::try_from(pixels.len())?);
        pixels.extend([width, height]);
        pixels.extend(
            source
                .chunks_exact(4)
                .map(|x| u32::from_le_bytes(x.try_into().unwrap())),
        );
    }
    let mut meshes = Vec::new();
    for _ in 0..spans {
        let texture = word(&mut bytes)?;
        if texture < u32::MAX - 2 && texture >= textures {
            return Err("invalid feature texture slot".into());
        }
        let flags = word(&mut bytes)?;
        let topology = word(&mut bytes)?;
        let count = word(&mut bytes)?;
        let stride = word(&mut bytes)?;
        let position = word(&mut bytes)?;
        let color = word(&mut bytes)?;
        let uv = word(&mut bytes)?;
        let len = count
            .checked_mul(stride)
            .filter(|&n| n > 0)
            .ok_or("invalid feature mesh size")? as usize;
        let (source, remaining) = bytes
            .split_at_checked(len)
            .ok_or("truncated feature mesh")?;
        bytes = remaining;
        let vertices = source
            .chunks_exact(stride as usize)
            .map(|row| vertex(row, position, color, uv))
            .collect::<Result<Vec<_>>>()?;
        append(&mut meshes, &vertices, topology, texture, flags)?;
    }
    if !bytes.is_empty() {
        return Err("trailing feature mesh bytes".into());
    }
    if meshes.is_empty() {
        return Ok(None);
    }
    let mode = renderer.mode();
    let pt = mode == Renderer::RealtimePt;
    let count = u32::try_from(meshes.len())?;
    let positions: Vec<_> = meshes
        .iter()
        .map(|m| m.corners.map(|v| v.position))
        .collect();
    let gains: Vec<_> = meshes
        .iter()
        .map(|m| if m.flags & EMISSIVE != 0 { 1. } else { 0. })
        .collect();
    let mut attributes = vec![count];
    attributes.extend(
        meshes
            .iter()
            .map(|m| ((m.flags & 1) << 24) | ((m.flags & 2) << 27) | (m.flags & FEATURE_FLAGS)),
    );
    for mesh in &meshes {
        attributes.extend(mesh.corners.iter().flat_map(|v| v.uv));
    }
    let mut attributes = mode
        .layout()
        .quad_attributes(&positions, attributes, &gains)?;
    attributes[0] |= FEATURE_HEADER;
    let image_base = u32::try_from(attributes.len() + 5 * meshes.len())?;
    for mesh in &meshes {
        let texture = if mesh.texture < u32::MAX - 2 {
            image_base
                .checked_add(offsets[mesh.texture as usize])
                .ok_or("feature texture address overflow")?
        } else {
            mesh.texture
        };
        attributes.push(texture);
        attributes.extend(mesh.corners.iter().map(|v| v.argb));
    }
    attributes.extend(pixels);
    let record = renderer.hit_record(DecodeKey::ITEM)?;
    let dispatch = renderer.dispatch()?;
    let geometry =
        dispatch.build_quads_with_opacity(&positions, bytemuck::cast_slice(&attributes), false)?;
    let result = (|| -> Result<()> {
        dispatch.set_geometry_hit_record(geometry, record)?;
        if pt {
            let power: Vec<_> = meshes
                .iter()
                .zip(gains)
                .map(|(m, gain)| {
                    if m.flags & (NO_SHADOW | BEAM) != 0 {
                        0.
                    } else {
                        gain
                    }
                })
                .collect();
            dispatch.set_geometry_lights(
                geometry,
                &prime_renderer::quad_lights(&positions, &power, &attributes[1..=count as usize]),
            )?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        dispatch.release_geometry(geometry)?;
        return Err(error);
    }
    Ok(Some(geometry))
}
