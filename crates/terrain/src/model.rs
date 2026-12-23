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
// 所有遍历按原版从左至右。工作表最多保存输入中已有的节点数，不按未验证的计数预分配。
impl Drop for Model {
    fn drop(&mut self) {
        fn detach(node: &mut Model, todo: &mut Vec<Model>) {
            match node {
                Model::Weighted { entries, .. } => todo.extend(entries.drain(..).map(|(_, m)| m)),
                Model::Multipart(children) => todo.append(children),
                _ => {}
            }
        }
        let mut todo = Vec::new();
        detach(self, &mut todo);
        while let Some(mut m) = todo.pop() {
            detach(&mut m, &mut todo)
        }
    }
}
impl Model {
    pub(super) fn read(r: &mut Reader) -> Result<Self> {
        let mut parents = Vec::new();
        loop {
            let mut m = match r.word()? {
                0 => Self::Empty,
                1 => Self::Part(r.word()?),
                tag @ (2 | 3) => {
                    let count = r.word()?;
                    let mut group = if tag == 2 {
                        Self::Weighted {
                            total: 0,
                            entries: Vec::new(),
                        }
                    } else {
                        Self::Multipart(Vec::new())
                    };
                    if count != 0 {
                        if let Self::Weighted { total, .. } = &mut group {
                            *total = r.word()?
                        }
                        parents.push((group, count));
                        continue;
                    }
                    if tag == 2 {
                        return Err("invalid model weights");
                    }
                    group
                }
                _ => return Err("unknown baked model"),
            };
            loop {
                let Some((mut group, left)) = parents.pop() else {
                    return Ok(m);
                };
                match &mut group {
                    Self::Weighted { total, entries } => {
                        entries.push((*total, m));
                        if left > 1 {
                            *total = total
                                .checked_add(r.word()?)
                                .ok_or("model weight overflow")?;
                        } else if *total == 0 || *total > i32::MAX as u32 {
                            return Err("invalid model weights");
                        }
                    }
                    Self::Multipart(children) => children.push(m),
                    _ => unreachable!(),
                }
                if left > 1 {
                    parents.push((group, left - 1));
                    break;
                }
                m = group;
            }
        }
    }
    // 后序归约，每个子节点只求值一次。子结果按输入顺序交给父节点。
    pub(super) fn fold<T>(&self, mut reduce: impl FnMut(&Self, &mut [T]) -> T) -> T {
        if matches!(self, Self::Part(_) | Self::Empty) {
            return reduce(self, &mut []);
        }
        let mut todo = vec![(self, None)];
        let mut values = Vec::new();
        while let Some((m, start)) = todo.pop() {
            if let Some(start) = start {
                let value = reduce(m, &mut values[start..]);
                values.truncate(start);
                values.push(value);
                continue;
            }
            match m {
                Self::Weighted { entries, .. } => {
                    todo.push((m, Some(values.len())));
                    todo.extend(entries.iter().rev().map(|(_, m)| (m, None)));
                }
                Self::Multipart(children) => {
                    todo.push((m, Some(values.len())));
                    todo.extend(children.iter().rev().map(|m| (m, None)));
                }
                _ => values.push(reduce(m, &mut [])),
            }
        }
        values.pop().unwrap()
    }
    pub(super) fn all_parts(&self, out: &mut Vec<u32>) {
        self.fold(|m, _: &mut [()]| {
            if let Self::Part(id) = m {
                out.push(*id)
            }
        })
    }
    pub(super) fn needs_seed(&self) -> bool {
        self.fold(|m, v| matches!(m, Self::Weighted { .. }) || v.contains(&true))
    }
    /// 加权分支互斥，只有 multipart 能同时选择不同子树中的部件。
    pub(super) fn can_select_pair(&self, a: u32, b: u32) -> bool {
        self.fold(|m, v: &mut [(u8, bool)]| {
            if let Self::Part(id) = m {
                return (u8::from(*id == a) | u8::from(*id == b) << 1, false);
            }
            let mut seen = 0;
            for &(mask, both) in v.iter() {
                if both
                    || matches!(m, Self::Multipart(_))
                        && (seen & 1 != 0 && mask & 2 != 0 || seen & 2 != 0 && mask & 1 != 0)
                {
                    return (3, true);
                }
                seen |= mask;
            }
            (seen, false)
        })
        .1
    }
    pub(super) fn collect(&self, rng: &mut LegacyRandom, parts: &mut Vec<u32>) {
        let mut current = self;
        let mut pending = Vec::new();
        loop {
            match current {
                Self::Empty => (),
                Self::Part(id) => parts.push(*id),
                Self::Weighted { total, entries } => {
                    let choice = rng.bounded(*total);
                    current = &entries[entries.partition_point(|(end, _)| *end <= choice)].1;
                    continue;
                }
                Self::Multipart(children) => {
                    let seed = rng.long();
                    if let Some((first, rest)) = children.split_first() {
                        if !rest.is_empty() {
                            pending.push((rest, seed));
                        }
                        *rng = LegacyRandom::new(seed);
                        current = first;
                        continue;
                    }
                }
            }
            let Some((siblings, seed)) = pending.pop() else {
                break;
            };
            let (first, rest) = siblings.split_first().unwrap();
            if !rest.is_empty() {
                pending.push((rest, seed))
            }
            *rng = LegacyRandom::new(seed);
            current = first;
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
    fn deep_model_roundtrip_and_truncated_input() {
        let mut data = Vec::new();
        for _ in 0..20000 {
            for word in [3u32, 1, 2, 1, 1] {
                data.extend(word.to_le_bytes());
            }
        }
        data.extend(1u32.to_le_bytes());
        data.extend(42u32.to_le_bytes());
        assert!(Model::read(&mut Reader(&data[..data.len() - 1])).is_err());
        let model = Model::read(&mut Reader(&data)).unwrap();
        assert!(model.needs_seed());
        assert!(!model.can_select_pair(42, 42));
        let mut parts = Vec::new();
        model.collect(&mut LegacyRandom::new(12), &mut parts);
        assert_eq!(parts, [42]);
    }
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
