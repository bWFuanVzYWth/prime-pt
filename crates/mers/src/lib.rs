//! 宿主捕获包及预设注册表适配。引擎只接收已解析的矩形、介质和记录偏移。
use voxel_material::{Atlas, Medium, Sheet, Sprite};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
static INDEX: &[(&str, u32)] = include!("../assets/vanilla_pbr/index.in");
static PLANES: &[u8] = include_bytes!("../assets/vanilla_pbr/planes.bin");

fn medium(name: &str) -> Option<Medium> {
    let block = name
        .trim_end_matches("#optical")
        .strip_prefix("minecraft:block/")?;
    if matches!(block, "water_still" | "water_flow" | "water_overlay") {
        Some(Medium::Water)
    } else if block.ends_with("_stained_glass") || block.ends_with("_stained_glass_pane_top") {
        Some(Medium::StainedGlass)
    } else if block.ends_with("glass") || block.ends_with("glass_pane_top") {
        Some(Medium::Glass)
    } else {
        None
    }
}

fn word(input: &mut &[u8]) -> Result<u32> {
    Ok(u32::from_le_bytes(
        input
            .split_off(..4)
            .ok_or("truncated atlas packet")?
            .try_into()?,
    ))
}

fn sheet(input: &mut &[u8], blocks: bool) -> Result<Sheet> {
    let size = [word(input)?, word(input)?];
    let count = word(input)? as usize;
    if count > 1_000_000 || count > input.len() / 20 {
        return Err("invalid sprite count".into());
    }
    let mut sprites = Vec::with_capacity(count);
    let mut glass = Vec::new();
    for _ in 0..count {
        let rect = [word(input)?, word(input)?, word(input)?, word(input)?];
        let n = word(input)? as usize;
        let name = std::str::from_utf8(input.split_off(..n).ok_or("truncated sprite name")?)?;
        let medium = if blocks { medium(name) } else { None };
        if matches!(medium, Some(Medium::Glass | Medium::StainedGlass)) {
            glass.push((name.trim_end_matches("#optical"), sprites.len()));
        }
        sprites.push(Sprite {
            rect,
            medium,
            preset: INDEX
                .binary_search_by_key(&name, |v| v.0)
                .ok()
                .map(|i| INDEX[i].1),
        });
    }
    // 玻璃板的窄边有独立精灵。图集顺序和资源包覆盖情况均不影响配对。
    for &(name, i) in &glass {
        let Some(face) = name.strip_suffix("_pane_top") else {
            continue;
        };
        if let Some(&(_, j)) = glass.iter().find(|&&(id, _)| id == face) {
            let [x, y, w, h] = sprites[j].rect;
            sprites[i].medium = Some(Medium::GlassEdge {
                face_center: [
                    x.checked_add(w / 2).ok_or("invalid glass x")?,
                    y.checked_add(h / 2).ok_or("invalid glass y")?,
                ],
                stained: sprites[j].medium == Some(Medium::StainedGlass),
            });
        }
    }
    Ok(Sheet { size, sprites })
}

/// 按方块、物品顺序读取精灵及可选的 LIT1 发光记录。结果独占目录，不再借用捕获包。
pub fn material_resources(mut packet: &[u8]) -> Result<Atlas> {
    let atlas = Atlas::new(
        sheet(&mut packet, true)?,
        sheet(&mut packet, false)?,
        PLANES,
    )?;
    if packet.is_empty() {
        return Ok(atlas);
    }
    if word(&mut packet)? != 0x3154494c {
        return Err("invalid emitter atlas tag".into());
    }
    atlas.with_emitter_tables(packet)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_stained_glass_uses_pigment() {
        for name in [
            "red_stained_glass",
            "light_blue_stained_glass_pane_top",
            "white_stained_glass#optical",
            "black_stained_glass_pane_top#optical",
        ] {
            assert_eq!(
                medium(&format!("minecraft:block/{name}")),
                Some(Medium::StainedGlass)
            );
        }
        for name in ["glass", "tinted_glass", "glass_pane_top#optical"] {
            assert_eq!(
                medium(&format!("minecraft:block/{name}")),
                Some(Medium::Glass)
            );
        }
        assert_eq!(medium("minecraft:block/red_terracotta"), None);
    }

    #[test]
    fn item_quad_light_bounds_use_the_item_atlas_and_include_masked_emission() {
        let name = b"minecraft:item/blaze_rod";
        let mut packet = Vec::new();
        for v in [1_u32, 1, 0, 32, 16, 1, 16, 0, 16, 16, name.len() as u32] {
            packet.extend(v.to_le_bytes());
        }
        packet.extend(name);
        let atlas = material_resources(&packet).unwrap();
        let item = [[0.5, 0.], [1., 0.], [1., 1.], [0.5, 1.]];
        assert!(atlas.quad_emission(2, item) > 0.);
        assert_eq!(atlas.quad_emission(0, item), 0.);
        assert_eq!(
            atlas.quad_emission(2, [[0., 0.], [0.49, 0.], [0.49, 1.], [0., 1.]]),
            0.
        );
    }
    #[test]
    fn directory_and_animation_records_stay_in_bounds() {
        assert_eq!(INDEX.len(), 1841);
        assert!(INDEX.windows(2).all(|p| p[0].0 < p[1].0));
        let words: Vec<_> = PLANES
            .chunks_exact(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        for &(id, start) in INDEX {
            let p = &words[start as usize..];
            let area = (p[0] * p[1]) as usize;
            assert!(area > 0 && p[3] <= 255 && p[4] <= 1 && p[5] <= p[4], "{id}");
            let period = p[2] as usize;
            let mut max_frame = 0;
            for tick in p[9..9 + 3 * period].chunks_exact(3) {
                assert!((0.0..1.0).contains(&f32::from_bits(tick[2])), "{id}");
                max_frame = max_frame.max(tick[0]).max(tick[1]);
            }
            assert!(
                9 + 3 * period + (max_frame as usize + 1) * area * (1 + p[4] as usize) <= p.len(),
                "{id}"
            );
        }
    }
    #[test]
    fn direct_plane_uses_the_atlas_origin_and_rejects_mixed_rectangles() {
        let name = b"minecraft:block/blackstone";
        let mut packet = Vec::new();
        for value in [64u32, 32, 3] {
            packet.extend(value.to_le_bytes());
        }
        for (x, w) in [(16u32, 16), (32, 16), (48, 8)] {
            for value in [x, 16, w, 16, name.len() as u32] {
                packet.extend(value.to_le_bytes());
            }
            packet.extend(name);
        }
        for value in [1u32, 1, 0] {
            packet.extend(value.to_le_bytes());
        }
        let atlas = material_resources(&packet).unwrap();
        let preset = INDEX
            .iter()
            .find(|(id, _)| id.as_bytes() == name)
            .unwrap()
            .1;
        let expected = atlas.gpu_words()[0] + preset + 9;
        let pack = |x: u32, y: u32| (y << 16) | x;
        for x in [16, 32] {
            let [base, stride] = atlas.direct_plane(pack(x + 16, 32), pack(x, 16));
            assert_eq!(stride, 16);
            for dy in [0, 15] {
                for dx in [0, 15] {
                    assert_eq!(
                        base.wrapping_add((x + dx) + (16 + dy) * stride),
                        expected + dx + 16 * dy
                    );
                }
            }
        }
        for (a, c) in [
            (pack(15, 16), pack(17, 32)),
            (pack(16, 16), pack(33, 32)),
            (pack(48, 16), pack(56, 32)),
            (0, 0),
            (0, pack(65, 16)),
        ] {
            assert_eq!(atlas.direct_plane(a, c), [0; 2]);
        }
    }
    #[test]
    fn invalid_or_truncated_packets_are_rejected() {
        assert!(material_resources(&[]).is_err());
        assert!(material_resources(&[0; 24]).is_err());
        let mut empty = [1u32, 1, 0, 1, 1, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        assert_eq!(
            material_resources(&empty).unwrap().block_emission([0, 0]),
            0.
        );
        empty.push(0);
        assert!(material_resources(&empty).is_err());
    }
}
