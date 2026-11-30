//! Minecraft 26.2 的 SingleVariant、WeightedVariants、MultiPartModel.collectParts。
use super::{Reader, Result};

pub(super) enum Model {
    Empty,
    Part(u32),
    Weighted {
        total: u32,
        entries: Vec<(u32, Model)>,
    },
    Multipart(Vec<Model>),
}
impl Model {
    pub(super) fn read(r: &mut Reader) -> Result<Self> {
        Ok(match r.word()? {
            0 => Self::Empty,
            1 => Self::Part(r.word()?),
            2 => {
                let mut total = 0u32;
                let mut entries = Vec::new();
                for _ in 0..r.word()? {
                    let weight = r.word()?;
                    total = total.checked_add(weight).ok_or("model weight overflow")?;
                    entries.push((total, Self::read(r)?));
                }
                if total == 0 || total > i32::MAX as u32 {
                    return Err("invalid model weights");
                }
                Self::Weighted { total, entries }
            }
            3 => Self::Multipart(
                (0..r.word()?)
                    .map(|_| Self::read(r))
                    .collect::<Result<_>>()?,
            ),
            _ => return Err("unknown baked model"),
        })
    }
    pub(super) fn all_parts(&self, out: &mut Vec<u32>) {
        match self {
            Self::Empty => (),
            Self::Part(id) => out.push(*id),
            Self::Weighted { entries, .. } => {
                for (_, child) in entries {
                    child.all_parts(out)
                }
            }
            Self::Multipart(children) => {
                for child in children {
                    child.all_parts(out)
                }
            }
        }
    }
    pub(super) fn needs_seed(&self) -> bool {
        match self {
            Self::Empty | Self::Part(_) => false,
            Self::Weighted { .. } => true,
            Self::Multipart(children) => children.iter().any(Self::needs_seed),
        }
    }
    /// 排除只能位于同一次加权选择的互斥分支中的部件。相同编号要求两个出现位置。
    /// multipart 的子树共享随机种子，此处保守保留跨子树的配对。
    pub(super) fn can_select_pair(&self, a: u32, b: u32) -> bool {
        fn visit(node: &Model, a: u32, b: u32) -> (u8, bool) {
            match node {
                Model::Empty => (0, false),
                Model::Part(id) => (u8::from(*id == a) | u8::from(*id == b) << 1, false),
                Model::Weighted { entries, .. } => {
                    let mut present = 0;
                    for (_, child) in entries {
                        let (mask, both) = visit(child, a, b);
                        if both {
                            return (3, true);
                        }
                        present |= mask;
                    }
                    (present, false)
                }
                Model::Multipart(children) => {
                    let mut present = 0;
                    for child in children {
                        let (mask, both) = visit(child, a, b);
                        if both
                            || present & 1 != 0 && mask & 2 != 0
                            || present & 2 != 0 && mask & 1 != 0
                        {
                            return (3, true);
                        }
                        present |= mask;
                    }
                    (present, false)
                }
            }
        }
        visit(self, a, b).1
    }
    pub(super) fn collect(&self, rng: &mut LegacyRandom, parts: &mut Vec<u32>) {
        match self {
            Self::Empty => (),
            Self::Part(id) => parts.push(*id),
            Self::Weighted { total, entries } => {
                let choice = rng.bounded(*total);
                entries[entries.partition_point(|(end, _)| *end <= choice)]
                    .1
                    .collect(rng, parts);
            }
            Self::Multipart(children) => {
                let seed = rng.long();
                for child in children {
                    *rng = LegacyRandom::new(seed);
                    child.collect(rng, parts);
                }
            }
        }
    }
}

// Mth.getSeed 中 x 的乘法先按 Java int 溢出，再符号扩展为 long。
pub(super) fn position_seed([x, y, z]: [i32; 3]) -> i64 {
    let h = i64::from(x.wrapping_mul(3129871)) ^ (i64::from(z) * 116129781) ^ i64::from(y);
    h.wrapping_mul(h)
        .wrapping_mul(42317861)
        .wrapping_add(h.wrapping_mul(11))
        >> 16
}

// LegacyRandomSource.next 与 BitRandomSource.nextInt/nextLong。
pub(super) struct LegacyRandom(u64);
impl LegacyRandom {
    pub(super) fn new(seed: i64) -> Self {
        Self(seed as u64 ^ 0x5deece66d)
    }
    fn bits(&mut self, n: u32) -> u32 {
        self.0 = self.0.wrapping_mul(0x5deece66d).wrapping_add(11) & ((1 << 48) - 1);
        (self.0 >> (48 - n)) as u32
    }
    fn long(&mut self) -> i64 {
        let hi = self.bits(32) as i32;
        (i64::from(hi) << 32).wrapping_add(i64::from(self.bits(32) as i32))
    }
    fn bounded(&mut self, bound: u32) -> u32 {
        if bound.is_power_of_two() {
            return ((u64::from(bound) * u64::from(self.bits(31))) >> 31) as u32;
        }
        loop {
            let sample = self.bits(31);
            let remainder = sample % bound;
            if sample - remainder + (bound - 1) <= i32::MAX as u32 {
                return remainder;
            }
        }
    }
}

// BlockBehaviour.Properties.offsetType 与 Blocks 注册的 XYZ 植物。
pub(super) fn offset(pos: [i32; 3], horizontal: f32, vertical: f32) -> [f32; 3] {
    if horizontal == 0. {
        return [0.; 3];
    }
    let hash = position_seed([pos[0], 0, pos[2]]);
    let fraction = |shift: u32| ((hash >> shift) & 15i64) as f32 / 15.;
    let lateral = |shift| ((fraction(shift) - 0.5) * 0.5).clamp(-horizontal, horizontal);
    [lateral(0), (fraction(4) - 1.) * vertical, lateral(8)]
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_random_matches_java() {
        // java.util.Random(0).nextLong()，包含低位 int 的符号扩展。
        assert_eq!(LegacyRandom::new(0).long(), -4962768465676381896);
        let weighted = || Model::Weighted {
            total: 3,
            entries: vec![(1, Model::Part(2)), (3, Model::Part(4))],
        };
        let model = Model::Multipart(vec![weighted(), weighted()]);
        assert!(!weighted().can_select_pair(2, 4));
        assert!(model.can_select_pair(2, 2));
        for seed in -16..16 {
            let mut parts = Vec::new();
            model.collect(&mut LegacyRandom::new(seed), &mut parts);
            assert_eq!(parts[0], parts[1]);
        }
    }
}
