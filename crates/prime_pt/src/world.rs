//! 管理三维覆盖、每块的捕获缓存与 BLAS，以及引用已发布覆盖的 TLAS。
use laser_engine::chunk_manager::{
    self, Bounds, Budget, Build, Chunk, Config, Handle, Plan, State, Target, Ticket, VisibleChange,
};
use prime_renderer::{LiveRenderer, RayGeometry, Result};
use std::{collections::HashMap, time::Instant};
use terrain::{Terrain, VirtualSection};

struct Region {
    batch: VirtualSection,
    geometry: [Option<RayGeometry>; 2],
    dirty: u64,
}

/// 同步 FFM 每轮只交回一个掩码和一份快照。提高构建额度需要同时扩展往返协议。
const BUDGET: Budget = Budget { requests: 1 };

const _: () = assert!(BUDGET.requests == 1);

/// 每次规划至多产生一个待响应操作。目录重载可独立于几何请求发生。
enum Capture {
    Catalog,
    Sections(Build, u64),
}

/// 捕获工作帧间续接，已捕获的槽再次变脏时重新排入 remaining。
/// 只有整批完成才建立 BLAS 并移交区块管理器；原点移动或缺列时撤销暂存。
struct PartialBatch {
    build: Build,
    remaining: u64,
    batch: VirtualSection,
    center: [i64; 3],
}
pub(super) struct World {
    pending_opacity: Option<mc_opacity::Catalog>,
    packer: terrain::RectanglePacker,
    partial: Option<PartialBatch>,
    center: [i64; 3],
    pub(super) renderer: LiveRenderer,
    pub(super) origin: [i32; 3],
    pub(super) catalog: Terrain,
    pub(super) static_count: usize,
    pub(super) static_generation: u64,
    regions: State<Region>,
    output: Plan,
    capture: Option<Capture>,
    /// 未齐的 6×6 列及其在途请求。加载通知合并到最后一列，取消或换代时释放。
    waiting: HashMap<Chunk, (Ticket, u64)>,
    settings: Option<i32>,
}

fn config() -> Config {
    Config::new(1, 4).unwrap()
}

impl World {
    pub(super) fn new(renderer: LiveRenderer) -> Self {
        Self {
            pending_opacity: None,
            packer: Default::default(),
            renderer,
            origin: [0; 3],
            partial: None,
            center: [0; 3],
            catalog: Terrain::default(),
            static_count: 0,
            static_generation: 0,
            regions: State::new(config()),
            output: Plan::with_capacity(BUDGET.requests, 0),
            capture: None,
            waiting: HashMap::new(),
            settings: None,
        }
    }

    fn dirty(&mut self, handle: Handle, mask: u64) {
        if mask == 0 {
            return;
        }
        if let Some(partial) = &mut self.partial {
            if self.regions.chunk(handle) == Some(partial.build.chunk) {
                partial.remaining |= mask;
                if let Some(current) = self.regions.resource_mut(handle) {
                    current.dirty |= mask;
                }
                return;
            }
        }
        // 待发布的替换若因编辑取消，下一次刷新仍从当前可见版本开始。
        if let Some(region) = self.regions.resource_mut(handle) {
            region.dirty |= mask;
            if !self
                .waiting
                .contains_key(&self.regions.chunk(handle).expect("occupied region"))
            {
                self.regions.invalidate(handle).expect("occupied region");
            }
        }
    }

    pub(super) fn invalidate(&mut self, pos: [i32; 3], column: bool, available: bool) {
        let [x, y, z] = pos;
        if !column {
            let chunk = Chunk::new(pos.map(|v| i64::from(v.div_euclid(4))), 0);
            if let Some(handle) = self.regions.find(chunk) {
                let slot = (y.rem_euclid(4) * 4 + z.rem_euclid(4)) * 4 + x.rem_euclid(4);
                self.dirty(handle, 1 << slot);
            }
            return;
        }
        let Some(bounds) = self.regions.config().bounds() else {
            return;
        };
        for cz in (z - 1).div_euclid(4)..=(z + 1).div_euclid(4) {
            for cx in (x - 1).div_euclid(4)..=(x + 1).div_euclid(4) {
                let mut mask = 0;
                for dz in 0..4 {
                    for dx in 0..4 {
                        if (cx * 4 + dx).abs_diff(x) <= 1 && (cz * 4 + dz).abs_diff(z) <= 1 {
                            mask |= 0x0001_0001_0001_0001u64 << (4 * dz + dx);
                        }
                    }
                }
                for cy in bounds.minimum()[1]..bounds.maximum()[1] {
                    let chunk = Chunk::new([i64::from(cx), cy, i64::from(cz)], 0);
                    if let Some((ticket, missing)) = self.waiting.get_mut(&chunk) {
                        let bit = 1 << ((z - cz * 4 + 1) * 6 + x - cx * 4 + 1);
                        if available {
                            *missing &= !bit;
                        } else {
                            *missing |= bit;
                        }
                        if *missing == 0 {
                            let ticket = *ticket;
                            self.waiting.remove(&chunk);
                            self.regions.cancel(ticket).expect("waiting capture");
                        }
                    }
                    if let Some(handle) = self.regions.find(chunk) {
                        self.dirty(handle, mask);
                    }
                }
            }
        }
    }

    pub(super) fn plan(
        &mut self,
        pos: [i32; 3],
        settings: i32,
        reload: bool,
        heights: [i32; 2],
        deadline: Instant,
    ) -> Result<([i32; 3], u64)> {
        if self.capture.is_some() {
            return Err("missing capture response".into());
        }
        self.center = pos.map(|v| i64::from(v.div_euclid(64)));
        if let Some(partial) = self.partial.take_if(|partial| {
            reload || self.settings != Some(settings) || partial.center != self.center
        }) {
            self.regions.cancel(partial.build.ticket)?;
        }
        if reload || self.settings != Some(settings) {
            let low = i64::from(heights[0].div_euclid(4));
            let high = i64::from(heights[1].div_euclid(4)) + 1;
            let bounds = Bounds::new(
                [i32::MIN.into(), low, i32::MIN.into()],
                [i32::MAX.into(), high, i32::MAX.into()],
            )?;
            self.renderer.dispatch()?.clear_geometry()?;
            self.static_count = 0;
            self.static_generation = self.static_generation.wrapping_add(1);
            self.regions = State::try_new(
                config()
                    .with_radius(((settings as u32 >> 8).div_ceil(4).saturating_sub(2)).max(4))?
                    .with_bounds(Some(bounds)),
            )?;
            self.waiting.clear();
            self.settings = Some(settings);
        }
        if reload {
            self.capture = Some(Capture::Catalog);
            return Ok(([0; 3], 0));
        }
        let center = self.center;
        self.output.clear();
        let budget = if self.partial.is_none() && Instant::now() < deadline {
            BUDGET
        } else {
            Budget::default()
        };
        let planned = chunk_manager::plan(
            &mut self.regions,
            Target::new(center)?,
            budget,
            &mut self.output,
        );
        for canceled in self.output.coverage.cancellations() {
            self.partial
                .take_if(|partial| partial.build.ticket == canceled.ticket);
            if self
                .waiting
                .get(&canceled.chunk)
                .is_some_and(|(ticket, _)| *ticket == canceled.ticket)
            {
                self.waiting.remove(&canceled.chunk);
            }
        }
        let published = planned
            .map_err(Into::into)
            .and_then(|_| self.publish_coverage(center));
        if let Err(error) = published {
            // 两份计划来自同一轮。GPU 尚未提交，释放家族锁并交回未派发的构建。
            for patch in self.output.coverage.patches() {
                self.regions.reject_patch(patch.token)?;
            }
            for build in self.output.builds.requests() {
                self.regions.fail(build.ticket)?;
            }
            return Err(error);
        }
        while let Some(region) = self.regions.take_retired(0) {
            for id in region.geometry.into_iter().flatten() {
                self.renderer.dispatch()?.release_geometry(id)?;
            }
        }
        if let Some(partial) = &self.partial {
            if Instant::now() >= deadline {
                return Ok(([0; 3], 0));
            }
            let build = partial.build;
            let mask = partial.remaining;
            self.capture = Some(Capture::Sections(build, mask));
            return Ok((build.chunk.coord.map(|v| (v * 4) as i32), mask));
        }
        let build = match self.output.builds.requests() {
            [] => return Ok(([0; 3], 0)),
            &[build] => build,
            _ => return Err("single capture plan exceeded its request budget".into()),
        };
        let region = self
            .regions
            .find(build.chunk)
            .and_then(|h| self.regions.resource(h));
        let mask = region.map_or(u64::MAX, |r| r.dirty);
        if mask == 0 {
            return Err("refresh without dirty sections".into());
        }
        self.capture = Some(Capture::Sections(build, mask));
        Ok((build.chunk.coord.map(|v| (v * 4) as i32), mask))
    }

    /// 本轮独占全部待确认变化。先校验整批，再根据同一视图构建 TLAS。
    /// GPU 失败时旧覆盖和原点仍有效；成功后 CPU 提交和原点更新均无失败路径。
    fn publish_coverage(&mut self, center: [i64; 3]) -> Result<()> {
        let mut rebuild = false;
        for patch in self.output.coverage.patches() {
            for change in self.regions.patch_resources(patch.token)? {
                let handle = match change {
                    VisibleChange::Upsert {
                        handle, resource, ..
                    } => {
                        rebuild |= resource.geometry.iter().any(Option::is_some);
                        handle
                    }
                    VisibleChange::Remove { handle, .. } => handle,
                };
                rebuild |= self.regions.is_visible(handle)
                    && self
                        .regions
                        .resource(handle)
                        .is_some_and(|region| region.geometry.iter().any(Option::is_some));
            }
        }
        let publication = self
            .regions
            .prepare_publication(self.output.coverage.patches(), 0)?;
        if rebuild {
            let mut geometries = Vec::new();
            let mut instances = Vec::new();
            for (_, chunk, region) in publication.prepared_visible() {
                for geometry in region.geometry.iter().flatten() {
                    instances.push(laser_engine::vulkan::Translation {
                        template: u32::try_from(geometries.len())?,
                        offset: std::array::from_fn(|i| ((chunk.coord[i] - center[i]) * 64) as f32),
                    });
                    geometries.push(geometry);
                }
            }
            self.renderer
                .dispatch()?
                .replace_translations(&geometries, &instances)?;
            self.static_count = instances.len();
            self.static_generation = self.static_generation.wrapping_add(1);
            self.origin = center.map(|v| (v * 4) as i32);
        }
        publication.commit_with(|old, next| next.batch.inherit_unchanged(&mut old.batch));
        Ok(())
    }

    pub(super) fn presented(&mut self) {
        self.regions.presented();
    }

    pub(super) fn stage_opacity(&mut self, catalog: mc_opacity::Catalog) -> Result<()> {
        if !matches!(self.capture, Some(Capture::Catalog)) || self.pending_opacity.is_some() {
            return Err("unexpected opacity atlas".into());
        }
        self.pending_opacity = Some(catalog);
        Ok(())
    }

    pub(super) fn respond_slice(
        &mut self,
        packet: &[u8],
        missing: u64,
        remaining: u64,
    ) -> Result<()> {
        let (build, mask) = match self.capture.take().ok_or("unexpected capture response")? {
            Capture::Catalog if missing == 0 && remaining == 0 => {
                self.catalog
                    .apply(packet, &mut VirtualSection::default(), 0)?;
                if let Some(mut opacity) = self.pending_opacity.take() {
                    let gpu = self.renderer.dispatch()?;
                    let limits = gpu
                        .micromap_limits()
                        .ok_or("opacity micromaps unavailable")?;
                    self.catalog.prepare_opacity(&mut opacity, limits)?;
                    prime_renderer::upload_opacity(gpu, opacity.maps())?;
                }
                return Ok(());
            }
            Capture::Sections(build, mask)
                if missing == 0 && remaining & !mask == 0 && remaining != mask =>
            {
                (build, mask & !remaining)
            }
            Capture::Sections(build, _)
                if missing != 0 && missing < (1 << 36) && remaining == 0 =>
            {
                self.partial = None;
                self.catalog
                    .apply(packet, &mut VirtualSection::default(), 0)?;
                self.waiting.insert(build.chunk, (build.ticket, missing));
                return Ok(());
            }
            _ => return Err("invalid dependency mask".into()),
        };
        let mut batch = self
            .partial
            .take()
            .map(|partial| partial.batch)
            .unwrap_or_default();
        self.catalog.apply(packet, &mut batch, mask)?;
        if remaining != 0 {
            self.partial = Some(PartialBatch {
                build,
                remaining,
                batch,
                center: self.center,
            });
            return Ok(());
        }
        let previous = self
            .regions
            .find(build.chunk)
            .and_then(|h| self.regions.resource(h))
            .map(|region| &region.batch);
        let (vertices, attributes, indices) =
            batch.pack_over(previous, &self.catalog, &mut self.packer);
        let geometry = if vertices.is_empty() {
            [None, None]
        } else {
            prime_renderer::build_static_quads(
                self.renderer.mode(),
                self.renderer.dispatch()?,
                vertices,
                attributes,
                indices,
            )?
        };
        let region = Region {
            batch,
            geometry,
            dirty: 0,
        };
        if let Err(rejected) = self.regions.complete(build.ticket, region) {
            for id in rejected.resource.geometry.into_iter().flatten() {
                self.renderer.dispatch()?.release_geometry(id)?;
            }
            return Err(rejected.error.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deadline() -> Instant {
        Instant::now() + std::time::Duration::from_secs(60)
    }

    #[test]
    fn missing_halo_sleeps_until_last_column_returns() {
        let mut world = World::new(LiveRenderer::default());
        let bounds = Bounds::new([0; 3], [1; 3]).unwrap();
        world.regions = State::new(config().with_bounds(Some(bounds)));
        world.settings = Some(0);
        let plan = |w: &mut World| w.plan([0; 3], 0, false, [0, 3], deadline()).unwrap().1;
        assert_eq!(plan(&mut world), u64::MAX);
        let catalog = [0u8; 16];
        world.respond_slice(&catalog, 1 | 1 << 35, 0).unwrap();
        world.invalidate([-1, 0, -1], true, true);
        world.invalidate([-1, 0, -1], true, true);
        assert_eq!(plan(&mut world), 0);
        world.invalidate([-1, 0, -1], true, false);
        world.invalidate([4, 0, 4], true, true);
        assert_eq!(plan(&mut world), 0);
        world.invalidate([-1, 0, -1], true, true);
        assert_eq!(plan(&mut world), u64::MAX);
        let mut packet = vec![0u32; 4];
        for slot in 0..64 {
            packet.extend([slot, 0]);
        }
        world
            .respond_slice(bytemuck::cast_slice(&packet), 0, 0)
            .unwrap();
        assert_eq!(plan(&mut world), 0);
        assert_eq!(world.regions.visible().count(), 1);
    }

    #[test]
    fn partial_capture_revisits_edited_slots_before_publication() {
        let mut world = World::new(LiveRenderer::default());
        world.regions =
            State::new(config().with_bounds(Some(Bounds::new([0; 3], [1; 3]).unwrap())));
        world.settings = Some(0);
        let plan = |w: &mut World| w.plan([0; 3], 0, false, [0, 3], deadline()).unwrap().1;
        assert_eq!(
            world
                .plan([0; 3], 0, false, [0, 3], Instant::now())
                .unwrap()
                .1,
            0
        );
        assert_eq!(plan(&mut world), u64::MAX);
        let first = [0u32, 0, 0, 0, 0, 0];
        world
            .respond_slice(bytemuck::cast_slice(&first), 0, !1)
            .unwrap();
        assert_eq!(world.regions.visible().count(), 0);
        assert_eq!(
            world
                .plan([0; 3], 0, false, [0, 3], Instant::now())
                .unwrap()
                .1,
            0
        );
        world.invalidate([0; 3], false, false);
        assert_eq!(plan(&mut world), u64::MAX);
        let mut packet = vec![0u32; 4];
        for slot in 0..64 {
            packet.extend([slot, 0]);
        }
        world
            .respond_slice(bytemuck::cast_slice(&packet), 0, 0)
            .unwrap();
        assert_eq!(plan(&mut world), 0);
        assert_eq!(world.regions.visible().count(), 1);
    }

    #[test]
    fn vertical_motion_reuses_overlap_and_edits_capture_one_slot() {
        let mut world = World::new(LiveRenderer::default());
        let bounds = Bounds::new([0, -1, 0], [1, 12, 1]).unwrap();
        world.regions = State::new(config().with_bounds(Some(bounds)));
        world.settings = Some(0);
        let settle = |world: &mut World, y| {
            for _ in 0..40 {
                let (_, mask) = world
                    .plan([0, y, 0], 0, false, [-4, 47], deadline())
                    .unwrap();
                if mask == 0 {
                    return;
                }
                let mut packet = vec![0u32; 4];
                for slot in 0..64 {
                    if mask & (1 << slot) != 0 {
                        packet.extend([slot, 0]);
                    }
                }
                world
                    .respond_slice(bytemuck::cast_slice(&packet), 0, 0)
                    .unwrap();
            }
            panic!("coverage did not settle");
        };
        let key = |y| Chunk::new([0, y, 0], 0);
        settle(&mut world, 0);
        let overlap = world.regions.find(key(3)).unwrap();
        assert!(world.regions.is_visible(overlap));
        assert!(world.regions.find(key(10)).is_none());
        settle(&mut world, 8 * 64);
        assert!(world.regions.find(key(-1)).is_none());
        assert_eq!(world.regions.find(key(3)), Some(overlap));
        assert!(
            world
                .regions
                .is_visible(world.regions.find(key(10)).unwrap())
        );
        world.invalidate([1, 13, 2], false, false);
        assert_eq!(
            world
                .plan([0, 512, 0], 0, false, [-4, 47], deadline())
                .unwrap(),
            ([0, 12, 0], 1 << 25)
        );
        assert!(
            world
                .plan([0, 512, 0], 0, false, [-4, 47], deadline())
                .is_err()
        );
        let packet = [0u32, 0, 0, 0, 25, 0];
        world
            .respond_slice(bytemuck::cast_slice(&packet), 0, 0)
            .unwrap();
        assert!(
            world
                .respond_slice(bytemuck::cast_slice(&packet), 0, 0)
                .is_err()
        );
        // 即使本轮捕获时间已耗尽，瞬移也会在一次规划中撤下所有旧叶。
        assert!(world.regions.visible().count() > 8);
        let (_, mask) = world
            .plan([64000, 512, 0], 0, false, [-4, 47], Instant::now())
            .unwrap();
        assert_eq!(mask, 0);
        assert_eq!(world.regions.visible().count(), 0);
    }
}
