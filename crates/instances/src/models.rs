use super::*;
impl Instances {
    /// 接收资源代内的部件与皮肤。换代前撤回引用旧地址的动态 TLAS。
    pub fn models(
        &mut self,
        renderer: &mut LiveRenderer,
        catalog: &Terrain,
        mut bytes: &[u8],
    ) -> Result<()> {
        if u32::from_le_bytes(take(&mut bytes)?) != 0 {
            return Err("missing model catalog header".into());
        }
        let mode = renderer.mode();
        let block = renderer.hit_record(prime_renderer::DecodeKey::BLOCK)?;
        let particle = renderer.hit_record(prime_renderer::DecodeKey::PARTICLE)?;
        let bone = renderer.hit_record(prime_renderer::DecodeKey::BONE)?;
        let item = renderer.hit_record(prime_renderer::DecodeKey::ITEM)?;
        let (mut builder, atlas) = renderer.begin_templates()?;
        let one = 1f32.to_bits();
        let billboard = [[[-1., -1., 0.], [-1., 1., 0.], [1., 1., 0.], [1., -1., 0.]]];
        let attributes = mode.layout().quad_attributes(
            &billboard,
            vec![1, 0x1ffffff, one, one, one, 0, 0, 0, 0, one],
            &[],
        )?;
        let slot = builder.build_template(&billboard, bytemuck::cast_slice(&attributes))?;
        builder.set_hit_record(slot, particle)?;

        let mut next = Instances::default();
        let emits = catalog.emitting_parts();
        // 目录构建结束即释放索引。实例仍按原部件编号直接寻址。
        let mut templates = std::collections::HashMap::new();
        let mut key = Vec::new();
        for id in catalog.untinted_part_ids() {
            next.blocks.resize(id as usize + 1, u32::MAX);
            next.block_face_gain.resize(id as usize + 1, 0.);
            let emitting = emits[id as usize];
            key.clear();
            key.push(u32::from(emitting));
            let quads = catalog.untinted_quads(id, atlas)?;
            for (points, flags, indices, level) in quads.clone() {
                key.extend_from_slice(bytemuck::cast_slice::<_, u32>(points));
                key.extend([flags, indices[0], indices[1], u32::from(level)]);
            }
            let (slot, gain) = match templates.get(&key) {
                Some(&known) => known,
                None => {
                    let entry = block_template(
                        &mut builder,
                        mode,
                        catalog.uses_opacity(),
                        quads,
                        emitting,
                    )?;
                    builder.set_hit_record(entry.0, block)?;
                    templates.insert(std::mem::take(&mut key), entry);
                    entry
                }
            };
            next.blocks[id as usize] = slot;
            next.block_face_gain[id as usize] = gain;
        }
        drop(templates);
        next.bone_base = builder.next_slot()?;
        let mut bone_count = 0usize;
        while !bytes.is_empty() {
            let kind = u32::from_le_bytes(take(&mut bytes)?);
            match kind {
                1 | 4 => {
                    let id = u32::from_le_bytes(take(&mut bytes)?);
                    let source = if kind == 4 {
                        Some(u32::from_le_bytes(take(&mut bytes)?))
                    } else {
                        None
                    };
                    if source.is_some_and(|v| v != 0 && v != 2) {
                        return Err("invalid item atlas".into());
                    }
                    let mut gain = 0_f32;
                    let count = u32::from_le_bytes(take(&mut bytes)?) as usize;
                    if count == 0 || count > bytes.len() / 80 || id as usize != bone_count {
                        return Err("invalid bone template".into());
                    }
                    let mut positions = Vec::with_capacity(count);
                    let mut attributes = vec![0x01ffffff; 1 + count];
                    attributes[0] = count as u32;
                    for _ in 0..count {
                        let points: [[f32; 5]; 4] =
                            bytemuck::pod_read_unaligned(&take::<80>(&mut bytes)?);
                        if let Some(source) = source {
                            gain = gain.max(atlas.map_or(0., |atlas| {
                                atlas.quad_emission(source, points.map(|v| [v[3], v[4]]))
                            }));
                        }
                        positions.push(points.map(|v| [v[0], v[1], v[2]]));
                        for v in points {
                            attributes.extend([v[3].to_bits(), v[4].to_bits()]);
                        }
                    }
                    // 同一部件可在普通、着火或自身发光的实例之间共享。可见辐射由每帧实例决定。
                    let emission = match mode {
                        prime_renderer::Renderer::RealtimePt => vec![1.; count],
                        prime_renderer::Renderer::VanillaRt => Vec::new(),
                    };
                    let attributes = mode.layout().quad_attributes(&positions, attributes, &[])?;
                    let slot =
                        builder.build_template(&positions, bytemuck::cast_slice(&attributes))?;
                    builder.set_hit_record(slot, if source.is_some() { item } else { bone })?;
                    next.bone_gain.push(gain);
                    if !emission.is_empty() {
                        builder.set_lights(
                            slot,
                            &prime_renderer::quad_lights(
                                &positions,
                                &emission,
                                &attributes[1..=count],
                            ),
                        )?;
                    }
                    bone_count += 1;
                }
                3 => {
                    let id = u32::from_le_bytes(take(&mut bytes)?);
                    let source = u32::from_le_bytes(take(&mut bytes)?);
                    if id as usize != next.skins.len() || (source != 0 && source != 2) {
                        return Err("invalid item atlas skin".into());
                    }
                    next.skins
                        .push(builder.upload_shader_data(bytemuck::cast_slice(&[0_u32, source]))?);
                }
                2 => {
                    let id = u32::from_le_bytes(take(&mut bytes)?);
                    let header = bytes.get(..8).ok_or("missing skin dimensions")?;
                    let [w, h]: [u32; 2] = bytemuck::pod_read_unaligned(header);
                    let len = usize::try_from(u64::from(w) * u64::from(h))?
                        .checked_mul(4)
                        .and_then(|n| n.checked_add(8))
                        .ok_or("skin size overflow")?;
                    if w == 0 || h == 0 || id as usize != next.skins.len() {
                        return Err("invalid skin".into());
                    }
                    let (data, tail) = bytes.split_at_checked(len).ok_or("truncated skin")?;
                    let mut packed = data.to_vec();
                    if mode == prime_renderer::Renderer::RealtimePt {
                        let table = prime_renderer::skin_alias([w, h], &data[8..])?;
                        packed.extend_from_slice(bytemuck::cast_slice(&table));
                    }
                    next.skins.push(builder.upload_shader_data(&packed)?);
                    bytes = tail;
                }
                _ => return Err("invalid model resource".into()),
            }
        }
        builder.install_preserving_static()?;
        *self = next;
        Ok(())
    }
}

fn block_template<'a>(
    dispatch: &mut laser_engine::vulkan::TemplateBuilder,
    mode: prime_renderer::Renderer,
    uses_opacity: bool,
    quads: impl ExactSizeIterator<Item = (&'a [[f32; 5]; 4], u32, [u32; 2], u8)>,
    emits: bool,
) -> Result<(u32, f32)> {
    let count = quads.len();
    let mut positions = Vec::with_capacity(count);
    let mut attr = vec![0; 1 + count];
    attr[0] = count.try_into()?;
    attr.reserve(8 * count);
    let mut indices = Vec::new();
    let mut gains = Vec::with_capacity(count);
    if uses_opacity {
        indices.reserve_exact(2 * count);
    }
    for (i, (points, flags, maps, light_level)) in quads.enumerate() {
        gains.push(Terrain::emission_strength(light_level));
        if uses_opacity {
            indices.extend(maps);
        }
        positions.push(points.map(|v| [v[0], v[1], v[2]]));
        attr[1 + i] = 0xffffff | (flags << 24);
        for v in points {
            attr.extend([v[3].to_bits(), v[4].to_bits()]);
        }
    }
    let max_gain = gains.iter().copied().fold(0., f32::max);
    let attr = mode.layout().quad_attributes(&positions, attr, &gains)?;
    let bytes = bytemuck::cast_slice(&attr);
    let slot = if indices.is_empty() {
        dispatch.build_template(&positions, bytes)?
    } else {
        dispatch.build_template_with_micromap(&positions, bytes, &indices)?
    };
    if mode == prime_renderer::Renderer::RealtimePt && (emits || max_gain > 0.) {
        if emits {
            gains.fill(1.);
        }
        dispatch.set_lights(
            slot,
            &prime_renderer::quad_lights(&positions, &gains, &attr[1..=count]),
        )?;
    }
    Ok((slot, max_gain))
}
