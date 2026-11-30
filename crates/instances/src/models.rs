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
        let mut builder = renderer.dispatch()?.begin_templates();
        let one = 1f32.to_bits();
        let billboard = [[[-1., -1., 0.], [-1., 1., 0.], [1., 1., 0.], [1., -1., 0.]]];
        let attributes = mode.quad_attributes(
            &billboard,
            vec![1, 0x1ffffff, one, one, one, 0, 0, 0, 0, one],
        )?;
        let slot = builder.build_template(&billboard, bytemuck::cast_slice(&attributes))?;
        builder.set_hit_record(slot, particle)?;

        let mut next = Instances::default();
        for id in catalog.untinted_part_ids() {
            next.blocks.resize(id as usize + 1, u32::MAX);
            let slot = block_template(&mut builder, mode, catalog, id)?;
            builder.set_hit_record(slot, block)?;
            next.blocks[id as usize] = slot;
        }
        next.bone_base = builder.next_slot()?;
        let mut bone_count = 0usize;
        while !bytes.is_empty() {
            match u32::from_le_bytes(take(&mut bytes)?) {
                1 => {
                    let id = u32::from_le_bytes(take(&mut bytes)?);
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
                        positions.push(points.map(|v| [v[0], v[1], v[2]]));
                        for v in points {
                            attributes.extend([v[3].to_bits(), v[4].to_bits()]);
                        }
                    }
                    let attributes = mode.quad_attributes(&positions, attributes)?;
                    let slot =
                        builder.build_template(&positions, bytemuck::cast_slice(&attributes))?;
                    builder.set_hit_record(slot, bone)?;
                    bone_count += 1;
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
                    next.skins.push(builder.upload_shader_data(data)?);
                    bytes = tail;
                }
                _ => return Err("invalid model resource".into()),
            }
        }
        builder.install()?;
        *self = next;
        Ok(())
    }
}

fn block_template(
    dispatch: &mut laser_engine::vulkan::TemplateBuilder,
    mode: prime_renderer::Renderer,
    catalog: &Terrain,
    id: u32,
) -> Result<u32> {
    let quads = catalog.untinted_quads(id)?;
    let count = quads.len();
    let mut positions = Vec::with_capacity(count);
    let mut attr = vec![0; 1 + count];
    attr[0] = count.try_into()?;
    attr.reserve(8 * count);
    let mut indices = Vec::new();
    if catalog.uses_opacity() {
        indices.reserve_exact(2 * count);
    }
    for (i, (points, flags, maps)) in quads.enumerate() {
        if catalog.uses_opacity() {
            indices.extend(maps);
        }
        positions.push(points.map(|v| [v[0], v[1], v[2]]));
        attr[1 + i] = 0xffffff | (flags << 24);
        for v in points {
            attr.extend([v[3].to_bits(), v[4].to_bits()]);
        }
    }
    let attr = mode.quad_attributes(&positions, attr)?;
    let bytes = bytemuck::cast_slice(&attr);
    Ok(if indices.is_empty() {
        dispatch.build_template(&positions, bytes)?
    } else {
        dispatch.build_template_with_micromap(&positions, bytes, &indices)?
    })
}
