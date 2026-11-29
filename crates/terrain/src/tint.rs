//! Minecraft 26.2 BlockColors.createDefault、BlockTintSources 和 ClientLevel.calculateBlockTint。
use super::{Reader, Result};
#[derive(Clone, Copy)]
pub(super) enum Tint {
    Constant(u32),
    Biome { channel: usize, below: bool },
    Flower,
}
impl Tint {
    pub(super) fn for_block(name: &str, upper: bool, power: u32, age: u32) -> Self {
        use Tint::*;
        match name {
            "large_fern" | "tall_grass" => Biome {
                channel: 0,
                below: upper,
            },
            "fern" | "short_grass" | "potted_fern" | "bush" | "grass_block" | "sugar_cane" => {
                Biome {
                    channel: 0,
                    below: false,
                }
            }
            "pink_petals" | "wildflowers" => Flower,
            "spruce_leaves" => Constant(-10380959i32 as u32),
            "birch_leaves" => Constant(-8345771i32 as u32),
            "oak_leaves" | "jungle_leaves" | "acacia_leaves" | "dark_oak_leaves" | "vine"
            | "mangrove_leaves" => Biome {
                channel: 1,
                below: false,
            },
            "leaf_litter" => Biome {
                channel: 2,
                below: false,
            },
            "water_cauldron" => Self::WATER,
            "redstone_wire" => Constant(redstone(power)),
            "attached_melon_stem" | "attached_pumpkin_stem" => Constant(-2046180i32 as u32),
            "melon_stem" | "pumpkin_stem" => {
                Constant((age * 32) << 16 | (255 - age * 8) << 8 | age * 4)
            }
            "lily_pad" => Constant(-14647248i32 as u32),
            _ => Constant(0xffffff),
        }
    }
    pub(super) const WATER: Self = Self::Biome {
        channel: 3,
        below: false,
    };
    pub(super) fn color(self, index: u32, at: [usize; 3], biomes: &BiomeLayers) -> Result<u32> {
        match (self, index) {
            (Self::Constant(color), 0) => Ok(color),
            (Self::Biome { channel, below }, 0) => biomes.average(at, channel, below),
            (Self::Flower, 1) => biomes.average(at, 0, false),
            _ => Ok(0xffffff),
        }
    }
}
fn redstone(power: u32) -> u32 {
    let p = power as f32 / 15.;
    let r = p * 0.6 + if power == 0 { 0.3 } else { 0.4 };
    let g = (p * p * 0.7 - 0.5).max(0.);
    let b = (p * p * 0.6 - 0.7).max(0.);
    ((r * 255.) as u32) << 16 | ((g * 255.) as u32) << 8 | (b * 255.) as u32
}
pub(super) struct BiomeLayers<'a> {
    radius: usize,
    side: usize,
    layers: [Option<&'a [u8]>; 17],
}
impl<'a> BiomeLayers<'a> {
    pub(super) fn read(r: &mut Reader<'a>) -> Result<Self> {
        let radius = r.word()? as usize;
        if radius > 7 {
            return Err("invalid biome blend radius");
        }
        let side = 16 + radius * 2;
        let mask = r.word()?;
        let shared = if mask >> 31 != 0 {
            Some(r.take(side * side * 16)?)
        } else {
            None
        };
        let mut layers = [None; 17];
        for (i, layer) in layers.iter_mut().enumerate() {
            if mask & (1 << i) != 0 {
                *layer = Some(match shared {
                    Some(data) => data,
                    None => r.take(side * side * 16)?,
                });
            }
        }
        Ok(Self {
            radius,
            side,
            layers,
        })
    }
    fn average(&self, [x, y, z]: [usize; 3], channel: usize, below: bool) -> Result<u32> {
        let layer = self.layers[y + 1 - usize::from(below)].ok_or("missing biome layer")?;
        let width = 2 * self.radius + 1;
        let mut sum = [0; 3];
        for row in z..z + width {
            for col in x..x + width {
                let start = (row * self.side + col) * 16 + channel * 4;
                for (i, s) in sum.iter_mut().enumerate() {
                    *s += u32::from(layer[start + i]);
                }
            }
        }
        let [b, g, r] = sum.map(|v| v / (width * width) as u32);
        Ok(r << 16 | g << 8 | b)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_plane_matches_separate_heights_and_consumes_one_plane() {
        let plane: Vec<_> = (0..18 * 18 * 16).map(|i| (i * 7) as u8).collect();
        let mask = 1u32 | 1 << 16;
        let packet = |shared| {
            let mut bytes = 1u32.to_le_bytes().to_vec();
            bytes.extend((if shared { mask | 1 << 31 } else { mask }).to_le_bytes());
            bytes.extend(&plane);
            if !shared {
                bytes.extend(&plane);
            }
            bytes.extend(42u32.to_le_bytes());
            bytes
        };
        let a = packet(true);
        let b = packet(false);
        let (mut a, mut b) = (Reader(&a), Reader(&b));
        let (shared, full) = (
            BiomeLayers::read(&mut a).unwrap(),
            BiomeLayers::read(&mut b).unwrap(),
        );
        for y in [0, 8, 15] {
            for channel in 0..4 {
                for below in [false, true] {
                    let at = [15, y, 8];
                    assert_eq!(
                        shared.average(at, channel, below),
                        full.average(at, channel, below)
                    );
                }
            }
        }
        assert_eq!(a.word(), Ok(42));
        assert_eq!(b.word(), Ok(42));
    }

    #[test]
    fn tall_grass_uses_lower_layer_and_integer_rgb_average() {
        let mut layer = vec![0u8; 18 * 18 * 16];
        layer[0..4].copy_from_slice(&0xff4000u32.to_le_bytes());
        let mut layers = [None; 17];
        layers[0] = Some(layer.as_slice());
        let biomes = BiomeLayers {
            radius: 1,
            side: 18,
            layers,
        };
        let tint = Tint::for_block("tall_grass", true, 0, 0);
        assert_eq!(tint.color(0, [0, 0, 0], &biomes), Ok(0x1c0700));
        assert_eq!(tint.color(u32::MAX, [0, 0, 0], &biomes), Ok(0xffffff));
    }
}
