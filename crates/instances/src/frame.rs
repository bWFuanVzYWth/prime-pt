use super::*;
use bytemuck::{Pod, Zeroable};

// Java DynamicCapture 的小端 ABI。各段紧密排列，允许输入地址未对齐。
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FallingBlock {
    state: u32,
    seed: [i32; 3],
    offset: [f32; 3],
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Particle {
    material: [u32; 6],
    offset: [f32; 3],
    rotation: [f32; 4],
    scale: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Bone {
    part: u32,
    skin: u32,
    tint: u32,
    light_level: u32,
    offset: [f32; 3],
    basis: [f32; 9],
}
struct Frame<'a> {
    eye: [f32; 3],
    blocks: &'a [u8],
    particles: &'a [u8],
    bones: &'a [u8],
    features: &'a [u8],
}
fn segment<'a, T: Pod>(bytes: &mut &'a [u8], len: u32) -> Result<&'a [u8]> {
    if !(len as usize).is_multiple_of(size_of::<T>()) {
        return Err("invalid instance stride".into());
    }
    let (head, tail) = bytes
        .split_at_checked(len as usize)
        .ok_or("truncated instance stream")?;
    *bytes = tail;
    Ok(head)
}
impl<'a> Frame<'a> {
    fn read(mut bytes: &'a [u8], origin: [i32; 3]) -> Result<Self> {
        let mut eye = [0.; 3];
        if bytes.is_empty() {
            return Ok(Self {
                eye,
                blocks: &[],
                particles: &[],
                bones: &[],
                features: &[],
            });
        }
        for i in 0..3 {
            eye[i] = (f64::from_le_bytes(take(&mut bytes)?) - f64::from(origin[i]) * 16.) as f32;
        }
        let lengths: [u32; 3] = bytemuck::pod_read_unaligned(&take::<12>(&mut bytes)?);
        let blocks = segment::<FallingBlock>(&mut bytes, lengths[0])?;
        let particles = segment::<Particle>(&mut bytes, lengths[1])?;
        let bones = segment::<Bone>(&mut bytes, lengths[2])?;
        Ok(Self {
            eye,
            blocks,
            particles,
            bones,
            features: bytes,
        })
    }
}
fn records<T: Pod>(bytes: &[u8]) -> impl Iterator<Item = T> + '_ {
    bytes
        .chunks_exact(size_of::<T>())
        .map(bytemuck::pod_read_unaligned)
}
#[derive(Default)]
struct Publication {
    // 部件可同时具有逐面原生亮度。顶层权重覆盖所有可发光面，着色时仍逐面求亮度。
    block_weights: Vec<f32>,
    bone_weights: Vec<f32>,
    emission: Vec<f32>,
    blocks: Vec<Translation>,
    particles: Vec<SimilarityInstance>,
    bones: Vec<AffineInstance>,
    sprites: Vec<[u32; 6]>,
    skins: Vec<u64>,
    tints: Vec<u32>,
}
impl Publication {
    fn blocks(&mut self, frame: &Frame, resources: &Instances, catalog: &Terrain) -> Result<()> {
        let mut parts = Vec::new();
        for block in records::<FallingBlock>(frame.blocks) {
            catalog.parts_at(block.state, block.seed, &mut parts)?;
            let emission = Terrain::emission_strength(catalog.light_level(block.state)?);
            for &id in &parts {
                let template = *resources
                    .blocks
                    .get(id as usize)
                    .ok_or("missing block template")?;
                self.blocks.push(Translation {
                    template,
                    offset: std::array::from_fn(|i| frame.eye[i] + block.offset[i]),
                });
                self.emission.push(emission);
                self.block_weights
                    .push(emission.max(resources.block_face_gain[id as usize]));
            }
        }
        Ok(())
    }
    fn particles(&mut self, frame: &Frame) -> Result<()> {
        let template = 0; // 目录首槽是共享粒子四边形。
        for p in records::<Particle>(frame.particles) {
            if p.material[0] > 2 {
                return Err("invalid particle atlas".into());
            }
            self.particles.push(SimilarityInstance {
                template,
                offset: std::array::from_fn(|i| frame.eye[i] + p.offset[i]),
                rotation: p.rotation,
                scale: p.scale,
            });
            self.sprites.push(p.material);
            self.emission.push(0.);
        }
        Ok(())
    }
    fn bones(&mut self, frame: &Frame, resources: &Instances) -> Result<()> {
        for bone in records::<Bone>(frame.bones) {
            if bone.light_level > 15 {
                return Err("invalid entity light level".into());
            }
            let template = resources
                .bone_base
                .checked_add(bone.part)
                .ok_or("invalid bone slot")?;
            self.bones.push(AffineInstance {
                template,
                offset: std::array::from_fn(|i| frame.eye[i] + bone.offset[i]),
                basis: bone.basis,
            });
            self.skins.push(
                *resources
                    .skins
                    .get(bone.skin as usize)
                    .ok_or("unknown skin")?,
            );
            self.tints.push(bone.tint);
            let emission = Terrain::emission_strength(bone.light_level as u8);
            let mask_gain = *resources
                .bone_gain
                .get(bone.part as usize)
                .ok_or("unknown bone template")?;
            self.bone_weights.push(emission.max(mask_gain));
            self.emission.push(emission);
        }
        Ok(())
    }
    fn submit(
        &mut self,
        renderer: &mut LiveRenderer,
        static_count: usize,
        prefix: Option<StaticPrefix>,
    ) -> Result<()> {
        // 命中按 TLAS 槽位寻址。16 B 头后依次为粒子材质、8 B 对齐皮肤地址、部件乘色。
        let particles = u32::try_from(static_count + self.blocks.len())?;
        let bones = particles
            .checked_add(self.particles.len().try_into()?)
            .ok_or("too many particles")?;
        let end = bones
            .checked_add(self.bones.len().try_into()?)
            .ok_or("too many bones")?;
        let lit = renderer.mode() == prime_renderer::Renderer::RealtimePt;
        let header = [particles, bones, end, u32::try_from(static_count)?];
        let columns: [&[u8]; 5] = [
            bytemuck::cast_slice(&header),
            bytemuck::cast_slice(&self.sprites),
            bytemuck::cast_slice(&self.skins),
            bytemuck::cast_slice(&self.tints),
            if lit {
                bytemuck::cast_slice(&self.emission)
            } else {
                &[]
            },
        ];
        let transforms = InstanceTransforms {
            translations: &self.blocks,
            similarities: &self.particles,
            affines: &self.bones,
        };
        let data = columns.concat();
        let emission = if lit {
            self.emission[..self.block_weights.len()].copy_from_slice(&self.block_weights);
            let start = self.emission.len() - self.bone_weights.len();
            self.emission[start..].copy_from_slice(&self.bone_weights);
            self.emission.as_slice()
        } else {
            &[]
        };
        match prefix {
            Some((templates, placements)) => {
                renderer.dispatch()?.replace_translations_and_dynamic(
                    templates, placements, transforms, &data, emission,
                )?
            }
            None => renderer
                .dispatch()?
                .replace_dynamic_lit(transforms, &data, emission)?,
        }
        Ok(())
    }
}
impl Instances {
    /// 三个连续输入段分别编码下落方块、粒子和生物部件。相同输入只在静态前缀仍有效时复用。
    pub fn publish(
        &mut self,
        renderer: &mut LiveRenderer,
        catalog: &Terrain,
        origin: [i32; 3],
        static_count: usize,
        packet: &[u8],
        prefix: Option<StaticPrefix>,
    ) -> Result<()> {
        if prefix.is_none() && !self.last_frame.is_empty() && self.last_frame == packet {
            return Ok(());
        }
        let frame = Frame::read(packet, origin)?;
        if self.last_frame.is_empty()
            && frame.blocks.is_empty()
            && frame.particles.is_empty()
            && frame.bones.is_empty()
            && frame.features.is_empty()
            && self.feature_geometry.is_none()
        {
            if let Some((templates, placements)) = prefix {
                renderer
                    .dispatch()?
                    .replace_translations(templates, placements)?;
            }
            return Ok(());
        }
        let mut output = Publication::default();
        output.blocks(&frame, self, catalog)?;
        output.particles(&frame)?;
        output.bones(&frame, self)?;
        let old = self.feature_geometry;
        let changed = self.feature_source.as_slice() != frame.features;
        let feature = if changed {
            features::build(renderer, frame.features)?
        } else {
            old
        };
        if feature.is_some() {
            output.blocks.push(Translation {
                template: self.bone_base + u32::try_from(self.bone_gain.len())?,
                offset: frame.eye,
            });
            // 平移段位于粒子和骨骼之前，发光倍率与同一实例槽对齐。
            output.emission.insert(output.block_weights.len(), 0.);
            output.block_weights.push(1.);
        }
        // 有些下落方块没有可见部件；实际动态流为空时只在需要撤下旧实例或更新前缀时发布。
        let visible =
            !(output.blocks.is_empty() && output.particles.is_empty() && output.bones.is_empty());
        if visible || !self.last_frame.is_empty() || prefix.is_some() || changed {
            renderer.dispatch()?.set_dynamic_geometry(feature)?;
            if let Err(error) = output.submit(renderer, static_count, prefix) {
                let dispatch = renderer.dispatch()?;
                dispatch.set_dynamic_geometry(old)?;
                if changed && let Some(geometry) = feature {
                    dispatch.release_geometry(geometry)?;
                }
                return Err(error);
            }
        }
        if changed {
            if let Some(geometry) = old {
                renderer.dispatch()?.release_geometry(geometry)?;
            }
            self.feature_geometry = feature;
            self.feature_source.clear();
            self.feature_source.extend_from_slice(frame.features);
        }
        self.last_frame.clear();
        if visible {
            self.last_frame.extend_from_slice(packet);
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn item_mask_enables_light_sampling_without_making_the_whole_item_emissive() {
        let resources = Instances {
            bone_base: 10,
            bone_gain: vec![0.75],
            skins: vec![1234],
            ..Default::default()
        };
        let bone = Bone {
            tint: 0xffffffff,
            ..Zeroable::zeroed()
        };
        let frame = Frame {
            eye: [0.; 3],
            blocks: &[],
            particles: &[],
            bones: bytemuck::bytes_of(&bone),
            features: &[],
        };
        let mut output = Publication::default();
        output.bones(&frame, &resources).unwrap();
        assert_eq!(output.emission, [0.]);
        assert_eq!(output.bone_weights, [0.75]);
        assert_eq!(output.bones[0].template, 10);
        assert_eq!(output.skins, [1234]);
    }
    #[test]
    fn streams_have_independent_strides_and_bounds() {
        assert_eq!(
            [
                size_of::<FallingBlock>(),
                size_of::<Particle>(),
                size_of::<Bone>()
            ],
            [28, 56, 64]
        );
        let mut packet = vec![0; 24];
        packet.extend(bytemuck::cast_slice(&[28u32, 0, 64]));
        packet.extend([1; 28]);
        packet.extend([3; 64]);
        let frame = Frame::read(&packet, [1, 0, -1]).unwrap();
        assert_eq!(frame.eye, [-16., 0., 16.]);
        assert!(frame.particles.is_empty());
        assert_eq!(frame.blocks, &[1; 28]);
        assert_eq!(frame.bones, &[3; 64]);
        packet.pop();
        assert!(Frame::read(&packet, [0; 3]).is_err());
        packet[24] = 27;
        assert!(Frame::read(&packet, [0; 3]).is_err());
    }
}
