//! 管理三维覆盖、每块的捕获缓存与 BLAS，以及引用已发布覆盖的 TLAS。
use crate::terrain_frame::{
    BuildInput, CapturedBuild, FrameWork, FrameWorker, RegionMeshes, SlotPacket,
};
use laser_engine::chunk_manager::{
    self, Bounds, Budget, Build, Chunk, Config, Handle, Plan, State, Target, Ticket, VisibleChange,
};
use prime_renderer::{LiveRenderer, RayGeometry, Result};
use std::collections::HashMap;
use terrain::{Terrain, VirtualSection};

/// 静态地形更新的准入事件。只有整列安装和实际移除会改变邻域就绪状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerrainEvent {
    BlockChanged,
    ColumnLoaded,
    ColumnRemoved,
    BiomesChanged,
}

/// 快照采样本 section 外一圈方块。每个受影响的 64³ 区域只交付一个槽掩码。
fn block_regions(pos: [i32; 3], mut visit: impl FnMut([i64; 3], u64)) {
    let low = pos.map(|v| (i64::from(v) - 1).div_euclid(16));
    let high = pos.map(|v| (i64::from(v) + 1).div_euclid(16));
    let regions = |i: usize| low[i].div_euclid(4)..=high[i].div_euclid(4);
    let slots =
        |i: usize, region: i64| (low[i] - region * 4).max(0)..=(high[i] - region * 4).min(3);
    for y in regions(1) {
        for z in regions(2) {
            for x in regions(0) {
                let mut mask = 0;
                for sy in slots(1, y) {
                    for sz in slots(2, z) {
                        for sx in slots(0, x) {
                            mask |= 1 << (sy * 16 + sz * 4 + sx);
                        }
                    }
                }
                visit([x, y, z], mask);
            }
        }
    }
}

struct Region {
    meshes: RegionMeshes,
    geometry: Option<RayGeometry>,
    dirty: u64,
}

/// 每次 FFM 往返只交接一个 virtual section，宿主按每帧额度决定调用次数。
const SINGLE_REQUEST: Budget = Budget { requests: 1 };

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
    pieces: Vec<SlotPacket>,
    batch: VirtualSection,
    center: [i64; 3],
}
#[cfg(feature = "upload-bench")]
#[derive(Default)]
pub(super) struct UploadTimings {
    pub region_plan: std::time::Duration,
    pub coverage: std::time::Duration,
    pub retire: std::time::Duration,
    pub retire_geometry: std::time::Duration,
    pub retired_regions: u64,
    pub frame: u64,
    pub received_frame: u64,
    pub issued_jobs: u64,
    pub dynamic: std::time::Duration,
    pub presented: std::time::Duration,
    pub upload: std::time::Duration,
    pub sampled_slots: usize,
    pub receive_wait: std::time::Duration,
    pub first_ready: std::time::Duration,
    pub stages: [std::time::Duration; 4],
    pub batch: std::time::Duration,
    pub material: [std::time::Duration; 4],
    pub counts: [u64; 3],
}

pub(super) struct World {
    #[cfg(feature = "upload-bench")]
    pub(super) bench_bounds: Option<Bounds>,
    #[cfg(feature = "upload-bench")]
    pub(super) timings: UploadTimings,
    #[cfg(feature = "upload-bench")]
    pub(super) slot_samples: Vec<[u64; 6]>,
    #[cfg(feature = "upload-bench")]
    pub(super) band_samples: Vec<[u64; 3]>,
    pending_opacity: Option<mc_opacity::Catalog>,
    pending_presets: Option<Vec<u8>>,
    worker: Option<FrameWorker>,
    in_flight: bool,
    #[cfg(feature = "upload-bench")]
    frame: u64,
    tickets: Vec<Build>,
    catalog_deltas: Vec<Vec<u8>>,
    retired: Vec<RegionMeshes>,
    captures: Vec<CapturedBuild>,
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
    pub(super) fn snapshot_terrain(&mut self) {
        let origin = self.origin;
        self.renderer
            .snapshot_terrain(self.regions.visible().filter_map(|(_, chunk, region)| {
                region.geometry.as_ref()?;
                Some(std::array::from_fn(|i| {
                    (chunk.coord[i] * 64 - i64::from(origin[i]) * 16) as f32
                }))
            }));
    }

    pub(super) fn has_coverage(&self) -> bool {
        self.regions.visible().next().is_some()
    }

    pub(super) fn new(renderer: LiveRenderer) -> Self {
        Self {
            #[cfg(feature = "upload-bench")]
            bench_bounds: None,
            #[cfg(feature = "upload-bench")]
            timings: Default::default(),
            #[cfg(feature = "upload-bench")]
            slot_samples: Vec::new(),
            #[cfg(feature = "upload-bench")]
            band_samples: Vec::new(),
            pending_opacity: None,
            pending_presets: None,
            worker: None,
            in_flight: false,
            #[cfg(feature = "upload-bench")]
            frame: 0,
            tickets: Vec::new(),
            catalog_deltas: Vec::new(),
            retired: Vec::new(),
            captures: Vec::new(),
            renderer,
            origin: [0; 3],
            partial: None,
            center: [0; 3],
            catalog: Terrain::default(),
            static_count: 0,
            static_generation: 0,
            regions: State::new(config()),
            output: Plan::with_capacity(SINGLE_REQUEST.requests, 0),
            capture: None,
            waiting: HashMap::new(),
            settings: None,
        }
    }

    fn dirty(&mut self, handle: Handle, mask: u64) {
        if mask == 0 {
            return;
        }
        if !self.captures.is_empty()
            && let Some(i) = self
                .captures
                .iter()
                .position(|c| Some(c.build.chunk) == self.regions.chunk(handle))
        {
            let capture = self.captures.remove(i);
            self.regions
                .cancel(capture.build.ticket)
                .expect("queued capture");
        }
        if let Some(i) = self
            .tickets
            .iter()
            .position(|b| Some(b.chunk) == self.regions.chunk(handle))
        {
            let build = self.tickets.swap_remove(i);
            self.regions
                .cancel(build.ticket)
                .expect("in-flight capture");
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

    pub(super) fn terrain_event(&mut self, pos: [i32; 3], event: TerrainEvent) {
        let availability = match event {
            TerrainEvent::BlockChanged => {
                block_regions(pos, |coord, mask| {
                    if let Some(handle) = self.regions.find(Chunk::new(coord, 0)) {
                        self.dirty(handle, mask);
                    }
                });
                return;
            }
            TerrainEvent::ColumnLoaded => Some(true),
            TerrainEvent::ColumnRemoved => Some(false),
            TerrainEvent::BiomesChanged => None,
        };
        let [x, _, z] = pos.map(i64::from);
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
                    let chunk = Chunk::new([cx, cy, cz], 0);
                    if let Some(available) = availability
                        && let Some((ticket, missing)) = self.waiting.get_mut(&chunk)
                    {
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
        allow_build: bool,
    ) -> Result<([i32; 3], u64)> {
        let result = self.plan_with_scene(
            pos,
            settings,
            reload,
            heights,
            allow_build,
            |renderer, _, _, (geometry, placements)| {
                renderer
                    .dispatch()?
                    .replace_translations(geometry, placements)?;
                Ok(())
            },
        )?;
        if !allow_build && !reload {
            self.dispatch_captures()?;
        }
        Ok(result)
    }

    pub(super) fn plan_with_scene(
        &mut self,
        pos: [i32; 3],
        settings: i32,
        reload: bool,
        heights: [i32; 2],
        allow_build: bool,
        publish: impl FnOnce(
            &mut LiveRenderer,
            &Terrain,
            [i32; 3],
            instances::StaticPrefix,
        ) -> Result<()>,
    ) -> Result<([i32; 3], u64)> {
        if self.capture.is_some() {
            return Err("missing capture response".into());
        }
        self.center = pos.map(|v| i64::from(v.div_euclid(64)));
        // 当前帧的规划和原始捕获与上一批并行。只有绘制前的发布或资源换代需要归还目录。
        if self.in_flight && (!allow_build || reload || self.settings != Some(settings)) {
            self.collect_frame(reload || self.settings != Some(settings))?;
        }
        if reload || self.settings != Some(settings) {
            self.captures.clear();
            self.catalog_deltas.clear();
        }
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
            #[cfg(feature = "upload-bench")]
            let bounds = self.bench_bounds.unwrap_or(bounds);
            self.renderer
                .clear_geometry(prime_renderer::GlobalReset::SceneDomainReplaced)?;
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
        let budget = if self.partial.is_none() && allow_build {
            SINGLE_REQUEST
        } else {
            Budget::default()
        };
        let plan = if allow_build {
            chunk_manager::plan_builds
        } else {
            chunk_manager::plan
        };
        #[cfg(feature = "upload-bench")]
        let planning = std::time::Instant::now();
        let planned = plan(
            &mut self.regions,
            Target::new(center)?,
            budget,
            &mut self.output,
        );
        for canceled in self.output.coverage.cancellations() {
            self.tickets.retain(|build| build.ticket != canceled.ticket);
            self.captures
                .retain(|work| work.build.ticket != canceled.ticket);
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
        #[cfg(feature = "upload-bench")]
        {
            self.timings.region_plan += planning.elapsed();
        }
        #[cfg(feature = "upload-bench")]
        let coverage = std::time::Instant::now();
        let published = planned
            .map_err(Into::into)
            .and_then(|_| self.publish_coverage(center, publish));
        #[cfg(feature = "upload-bench")]
        {
            self.timings.coverage += coverage.elapsed();
        }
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
        #[cfg(feature = "upload-bench")]
        let retiring = std::time::Instant::now();
        while let Some(region) = self.regions.take_retired(0) {
            #[cfg(feature = "upload-bench")]
            {
                self.timings.retired_regions += 1;
            }
            if let Some(id) = region.geometry {
                #[cfg(feature = "upload-bench")]
                let gpu = std::time::Instant::now();
                self.renderer.dispatch()?.release_geometry(id)?;
                #[cfg(feature = "upload-bench")]
                {
                    self.timings.retire_geometry += gpu.elapsed();
                }
            }
            self.retired.push(region.meshes);
        }
        #[cfg(feature = "upload-bench")]
        {
            self.timings.retire += retiring.elapsed();
        }
        if let Some(partial) = &self.partial {
            if !allow_build {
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
    fn publish_coverage(
        &mut self,
        center: [i64; 3],
        publish: impl FnOnce(
            &mut LiveRenderer,
            &Terrain,
            [i32; 3],
            instances::StaticPrefix,
        ) -> Result<()>,
    ) -> Result<()> {
        if self.output.coverage.patches().is_empty() {
            return Ok(());
        }
        let mut rebuild = false;
        for patch in self.output.coverage.patches() {
            for change in self.regions.patch_resources(patch.token)? {
                let handle = match change {
                    VisibleChange::Upsert {
                        handle, resource, ..
                    } => {
                        rebuild |= resource.geometry.is_some();
                        handle
                    }
                    VisibleChange::Remove { handle, .. } => handle,
                };
                rebuild |= self.regions.is_visible(handle)
                    && self
                        .regions
                        .resource(handle)
                        .is_some_and(|region| region.geometry.is_some());
            }
        }
        let publication = self
            .regions
            .prepare_publication(self.output.coverage.patches(), 0)?;
        if rebuild {
            let mut geometries = Vec::new();
            let mut instances = Vec::new();
            for (_, chunk, region) in publication.prepared_visible() {
                if let Some(geometry) = &region.geometry {
                    instances.push(laser_engine::vulkan::Translation {
                        template: u32::try_from(geometries.len())?,
                        offset: std::array::from_fn(|i| ((chunk.coord[i] - center[i]) * 64) as f32),
                    });
                    geometries.push(geometry);
                }
            }
            let origin = center.map(|v| (v * 4) as i32);
            publish(
                &mut self.renderer,
                &self.catalog,
                origin,
                (&geometries, &instances),
            )?;
            self.static_count = instances.len();
            self.static_generation = self.static_generation.wrapping_add(1);
            self.origin = origin;
        }
        publication.commit_with(|old, next| {
            next.meshes.batch.inherit_unchanged(&mut old.meshes.batch);
            next.meshes.rectangles.inherit(&mut old.meshes.rectangles);
        });
        Ok(())
    }

    /// 稀有的动态模板独立重载也需要完整地形目录。
    pub(super) fn collect_for_models(&mut self) -> Result<()> {
        if self.in_flight {
            self.collect_frame(false)?;
        }
        Ok(())
    }

    pub(super) fn presented(&mut self) {
        self.regions.presented();
    }

    pub(super) fn stage_presets(&mut self, packet: &[u8]) -> Result<()> {
        if !matches!(self.capture, Some(Capture::Catalog)) || self.pending_presets.is_some() {
            return Err("unexpected preset atlas".into());
        }
        self.pending_presets = Some(packet.to_vec());
        Ok(())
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
                if self.pending_presets.is_some() {
                    self.catalog.enable_pbr();
                }
                self.catalog
                    .apply(packet, &mut VirtualSection::default(), 0)?;
                let atlas = self
                    .pending_presets
                    .take()
                    .map(|packet| mers::material_resources(&packet))
                    .transpose()?;
                let key_atlas = atlas
                    .as_ref()
                    .filter(|_| self.renderer.mode() == prime_renderer::Renderer::RealtimePt);
                self.renderer
                    .prepare_materials(self.catalog.material_keys(key_atlas)?)?;
                self.renderer.install_material_atlas(atlas)?;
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
                let (delta, slots) = Terrain::split_capture(packet)?;
                if !slots.is_empty() {
                    return Err("unexpected slots for missing columns".into());
                }
                if !delta.is_empty() {
                    self.catalog_deltas.push(delta.to_vec());
                }
                self.partial = None;
                self.waiting.insert(build.chunk, (build.ticket, missing));
                return Ok(());
            }
            _ => return Err("invalid dependency mask".into()),
        };
        let (mut pieces, batch) = self
            .partial
            .take()
            .map(|p| (p.pieces, p.batch))
            .unwrap_or_default();
        let slots = self.queue_delta(packet)?;
        pieces.push(SlotPacket {
            epoch: self.catalog_deltas.len(),
            mask,
            slots: slots.to_vec(),
        });
        if remaining != 0 {
            self.partial = Some(PartialBatch {
                build,
                remaining,
                pieces,
                batch,
                center: self.center,
            });
        } else {
            self.captures.push(CapturedBuild {
                build,
                pieces,
                batch,
            });
        }
        Ok(())
    }

    fn queue_delta<'a>(&mut self, packet: &'a [u8]) -> Result<&'a [u8]> {
        let (delta, slots) = Terrain::split_capture(packet)?;
        if !delta.is_empty() {
            self.catalog_deltas.push(delta.to_vec());
        }
        Ok(slots)
    }

    /// 每个更新场景的实时帧调用一次。上一批必须已归还，冻结时保留未派发的批次。
    pub(super) fn dispatch_captures(&mut self) -> Result<()> {
        debug_assert!(!self.in_flight);
        #[cfg(feature = "upload-bench")]
        {
            self.frame += 1;
            self.timings.frame = self.frame;
            self.timings.issued_jobs = self.captures.len() as u64;
        }
        if self.captures.is_empty() && self.catalog_deltas.is_empty() {
            if !self.retired.is_empty() {
                self.catalog.prepare_workers()?;
                let retired = std::mem::take(&mut self.retired);
                RegionMeshes::retire(retired, &self.catalog);
            }
            return Ok(());
        }
        self.catalog.prepare_workers()?;
        if self.worker.is_none() {
            self.worker = Some(FrameWorker::new()?);
        }
        let mut inputs = Vec::with_capacity(self.captures.len());
        for capture in self.captures.drain(..) {
            let build = capture.build;
            let handle = self
                .regions
                .find(build.chunk)
                .ok_or("capture lost its region")?;
            let previous = self
                .regions
                .resource_mut(handle)
                .map(|r| std::mem::take(&mut r.meshes));
            self.tickets.push(build);
            inputs.push(BuildInput {
                handle,
                capture,
                previous,
            });
        }
        let partial = self
            .partial
            .as_mut()
            .filter(|p| !p.pieces.is_empty() && !self.catalog_deltas.is_empty())
            .map(|p| CapturedBuild {
                build: p.build,
                pieces: std::mem::take(&mut p.pieces),
                batch: std::mem::take(&mut p.batch),
            });
        let work = FrameWork {
            #[cfg(feature = "upload-bench")]
            frame: self.frame,
            partial,
            deltas: std::mem::take(&mut self.catalog_deltas),
            catalog: std::mem::take(&mut self.catalog),
            materials: self.renderer.take_frame_materials(),
            inputs,
            retired: std::mem::take(&mut self.retired),
        };
        self.worker.as_ref().unwrap().submit(work)?;
        self.in_flight = true;
        Ok(())
    }

    /// 归还目录与旧缓存，检查仍有效的票据，再按规划顺序上传。换代时撤销整批。
    fn collect_frame(&mut self, discard: bool) -> Result<()> {
        #[cfg(feature = "upload-bench")]
        let start = std::time::Instant::now();
        let output = self.worker.as_ref().unwrap().receive()?;
        self.in_flight = false;
        self.catalog = output.catalog;
        self.renderer.restore_frame_materials(output.materials);
        #[cfg(feature = "upload-bench")]
        {
            self.timings.received_frame = output.frame;
            let wait = start.elapsed();
            self.timings.first_ready += wait;
            self.timings.receive_wait += wait;
            self.timings.batch += wait;
        }
        let mut builds = output.builds;
        for job in &mut builds {
            if let Some(old) = job.previous.take() {
                if let Some(region) = self.regions.resource_mut(job.handle) {
                    region.meshes = old;
                } else {
                    self.retired.push(old);
                }
            }
        }
        if let Some(capture) = output.partial {
            let ticket = capture.build.ticket;
            if let Some(partial) = self.partial.as_mut().filter(|p| p.build.ticket == ticket) {
                partial.batch = capture.batch;
            } else if let Some(complete) =
                self.captures.iter_mut().find(|p| p.build.ticket == ticket)
            {
                complete.batch = capture.batch;
            }
        }
        if let Err(error) = output.status {
            for job in self.tickets.drain(..) {
                self.regions.fail(job.ticket)?;
            }
            return Err(error);
        }
        // 零额度帧可以直接到达新位置，尚未运行捕获规划。先撤回域外根，再检查或上传结果。
        if !discard {
            let target = Target::new(self.center)?;
            let config = *self.regions.config();
            for i in (0..self.tickets.len()).rev() {
                if !config.contains_root(self.tickets[i].chunk, target) {
                    self.regions.cancel(self.tickets.swap_remove(i).ticket)?;
                }
            }
        }
        let (builds, stale): (Vec<_>, Vec<_>) = builds
            .into_iter()
            .partition(|job| !discard && self.tickets.iter().any(|b| b.ticket == job.build.ticket));
        if !stale.is_empty() {
            self.catalog
                .worker_pool()
                .unwrap()
                .spawn_fifo(move || drop(stale));
        }
        if discard {
            for job in self.tickets.drain(..) {
                self.regions.cancel(job.ticket)?;
            }
            return Ok(());
        }
        #[cfg(feature = "upload-bench")]
        let start = std::time::Instant::now();
        let mut ready = Vec::with_capacity(builds.len());
        let result: Result<()> = (|| {
            let validated = builds
                .into_iter()
                .map(|job| Ok((job.build, job.handle, job.result?)))
                .collect::<Result<Vec<_>>>()?;
            for (build, handle, prepared) in validated {
                let region = if let Some(prepared) = prepared {
                    #[cfg(feature = "upload-bench")]
                    {
                        self.timings.sampled_slots += prepared.slots.len();
                        self.slot_samples.extend(prepared.slots);
                        self.band_samples.extend(prepared.bands);
                        if let Some(mesh) = &prepared.geometry {
                            for (peak, time) in
                                self.timings.material.iter_mut().zip(mesh.material_times)
                            {
                                *peak = (*peak).max(time);
                            }
                            for (sum, value) in
                                self.timings.counts.iter_mut().zip(mesh.bench_counts())
                            {
                                *sum += value;
                            }
                        }
                        for (peak, time) in self.timings.stages.iter_mut().zip(prepared.stages) {
                            *peak = (*peak).max(time);
                        }
                    }
                    #[cfg(feature = "upload-bench")]
                    let upload = std::time::Instant::now();
                    let geometry = match prepared.geometry {
                        Some(mesh) => Some(mesh.upload(self.renderer.dispatch()?)?),
                        None => None,
                    };
                    #[cfg(feature = "upload-bench")]
                    {
                        self.timings.upload += upload.elapsed();
                    }
                    Some(Region {
                        meshes: RegionMeshes {
                            batch: prepared.batch,
                            rectangles: prepared.rectangles,
                        },
                        geometry,
                        dirty: 0,
                    })
                } else {
                    None
                };
                ready.push((build, handle, region));
            }
            Ok(())
        })();
        #[cfg(feature = "upload-bench")]
        {
            self.timings.batch += start.elapsed();
        }
        if let Err(error) = result {
            for (_, _, region) in ready {
                if let Some(id) = region.and_then(|r| r.geometry) {
                    self.renderer.dispatch()?.release_geometry(id)?;
                }
            }
            for job in self.tickets.drain(..) {
                self.regions.fail(job.ticket)?;
            }
            return Err(error);
        }
        self.tickets.clear();
        let mut ready = ready.into_iter();
        while let Some((build, handle, region)) = ready.next() {
            let ticket = build.ticket;
            let result = if let Some(region) = region {
                self.regions
                    .complete(ticket, region)
                    .map_err(|r| (r.error, r.resource.geometry))
            } else {
                self.regions
                    .complete_unchanged(ticket)
                    .map(|updated| {
                        if updated {
                            self.regions
                                .resource_mut(handle)
                                .expect("visible refresh")
                                .dirty = 0;
                        }
                    })
                    .map_err(|e| (e, None))
            };
            if let Err((error, geometry)) = result {
                if let Some(id) = geometry {
                    self.renderer.dispatch()?.release_geometry(id)?;
                }
                for (job, _, region) in ready {
                    if let Some(id) = region.and_then(|r| r.geometry) {
                        self.renderer.dispatch()?.release_geometry(id)?;
                    }
                    self.regions.fail(job.ticket)?;
                }
                return Err(error.into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_halo_visits_each_virtual_region_once() {
        use std::collections::BTreeMap;
        for x in [-65, -64, -17, -1, 0, 1, 15, 16, 62, 63, 64] {
            for y in [-64, -1, 0, 8, 16] {
                for z in [-16, 0, 15, 63] {
                    let mut expected = BTreeMap::new();
                    for by in y - 1..=y + 1 {
                        for bz in z - 1..=z + 1 {
                            for bx in x - 1..=x + 1 {
                                let section =
                                    [bx, by, bz].map(|v: i32| i64::from(v.div_euclid(16)));
                                let [sx, sy, sz] = section.map(|v| v.rem_euclid(4));
                                *expected
                                    .entry(section.map(|v| v.div_euclid(4)))
                                    .or_insert(0u64) |= 1 << (sy * 16 + sz * 4 + sx);
                            }
                        }
                    }
                    block_regions([x, y, z], |coord, mask| {
                        assert_eq!(expected.remove(&coord), Some(mask))
                    });
                    assert!(expected.is_empty());
                }
            }
        }
    }

    #[test]
    fn four_captures_share_one_coverage_publication() {
        let mut world = World::new(LiveRenderer::default());
        world.regions =
            State::new(config().with_bounds(Some(Bounds::new([0; 3], [2, 1, 2]).unwrap())));
        world.settings = Some(0);
        let mut packet = vec![0u32; 4];
        for slot in 0..64 {
            packet.extend([slot, 0]);
        }
        for _ in 0..4 {
            assert_eq!(
                world.plan([0; 3], 0, false, [0, 3], true).unwrap().1,
                u64::MAX
            );
            world
                .respond_slice(bytemuck::cast_slice(&packet), 0, 0)
                .unwrap();
            assert_eq!(world.regions.visible().count(), 0);
        }
        assert_eq!(world.plan([0; 3], 0, false, [0, 3], false).unwrap().1, 0);
        assert!(world.in_flight);
        assert_eq!(world.regions.visible().count(), 0);
        world.plan([0; 3], 0, false, [0, 3], false).unwrap();
        assert_eq!(world.output.coverage.patches().len(), 4);
        assert_eq!(world.regions.visible().count(), 4);
        world.plan([0; 3], 0, false, [0, 3], false).unwrap();
        assert!(world.output.coverage.patches().is_empty());
    }

    #[test]
    fn edits_revoke_queued_snapshots_and_failed_batches_release_tickets() {
        let mut world = World::new(LiveRenderer::default());
        world.regions =
            State::new(config().with_bounds(Some(Bounds::new([0; 3], [2, 1, 1]).unwrap())));
        world.settings = Some(0);
        let plan = |w: &mut World| w.plan([0; 3], 0, false, [0, 3], true).unwrap();
        let mut empty = vec![0u32; 4];
        for slot in 0..64 {
            empty.extend([slot, 0]);
        }
        let (origin, mask) = plan(&mut world);
        assert_eq!(mask, u64::MAX);
        world
            .respond_slice(bytemuck::cast_slice(&empty), 0, 0)
            .unwrap();
        world.terrain_event(origin.map(|v| v * 16 + 8), TerrainEvent::BlockChanged);
        assert!(world.captures.is_empty());
        assert_eq!(plan(&mut world), (origin, mask));
        world
            .respond_slice(bytemuck::cast_slice(&empty), 0, 0)
            .unwrap();
        assert_ne!(plan(&mut world).0, origin);
        // 只损坏第二个任务。整批 CPU 结果都不能发布，两个 ticket 均可重试。
        world
            .respond_slice(bytemuck::cast_slice(&[0u32; 4]), 0, 0)
            .unwrap();
        world.plan([0; 3], 0, false, [0, 3], false).unwrap();
        assert!(world.plan([0; 3], 0, false, [0, 3], false).is_err());
        assert_eq!(world.regions.visible().count(), 0);
        for _ in 0..2 {
            assert_eq!(plan(&mut world).1, u64::MAX);
            world
                .respond_slice(bytemuck::cast_slice(&empty), 0, 0)
                .unwrap();
        }
        world.plan([0; 3], 0, false, [0, 3], false).unwrap();
        world.plan([0; 3], 0, false, [0, 3], false).unwrap();
        assert_eq!(world.regions.visible().count(), 2);
    }

    #[test]
    fn edit_between_frames_replaces_the_in_flight_ticket() {
        let mut world = World::new(LiveRenderer::default());
        world.regions =
            State::new(config().with_bounds(Some(Bounds::new([0; 3], [1; 3]).unwrap())));
        world.settings = Some(0);
        let plan = |w: &mut World, capture| w.plan([0; 3], 0, false, [0, 3], capture).unwrap().1;
        let mut empty = vec![0u32; 4];
        for slot in 0..64 {
            empty.extend([slot, 0]);
        }
        assert_eq!(plan(&mut world, true), u64::MAX);
        world
            .respond_slice(bytemuck::cast_slice(&empty), 0, 0)
            .unwrap();
        plan(&mut world, false);
        let old = world.tickets[0].ticket;
        world.terrain_event([8; 3], TerrainEvent::BlockChanged);
        assert_eq!(plan(&mut world, true), u64::MAX);
        assert!(world.in_flight);
        world
            .respond_slice(bytemuck::cast_slice(&empty), 0, 0)
            .unwrap();
        plan(&mut world, false);
        assert_eq!(world.regions.visible().count(), 0);
        assert_ne!(world.tickets[0].ticket, old);
        plan(&mut world, false);
        assert_eq!(world.regions.visible().count(), 1);
        assert!(!world.in_flight);
    }

    #[test]
    fn zero_budget_teleport_discards_out_of_range_jobs_before_upload() {
        let mut world = World::new(LiveRenderer::default());
        world.regions =
            State::new(config().with_bounds(Some(Bounds::new([0; 3], [1; 3]).unwrap())));
        world.settings = Some(0);
        world.plan([0; 3], 0, false, [0, 3], true).unwrap();
        // 若处理了已过期的候选，消费帧会报告槽包错误。
        world.respond_slice(&[0; 16], 0, 0).unwrap();
        world.plan([0; 3], 0, false, [0, 3], false).unwrap();
        world.plan([64000, 0, 0], 0, false, [0, 3], false).unwrap();
        assert_eq!(world.regions.visible().count(), 0);
        assert!(!world.in_flight);
    }

    #[test]
    fn reload_discards_the_previous_frames_geometry() {
        let mut world = World::new(LiveRenderer::default());
        world.regions =
            State::new(config().with_bounds(Some(Bounds::new([0; 3], [1; 3]).unwrap())));
        world.settings = Some(0);
        world.plan([0; 3], 0, false, [0, 3], true).unwrap();
        let mut empty = vec![0u32; 4];
        for slot in 0..64 {
            empty.extend([slot, 0]);
        }
        world
            .respond_slice(bytemuck::cast_slice(&empty), 0, 0)
            .unwrap();
        world.plan([0; 3], 0, false, [0, 3], false).unwrap();
        assert!(world.in_flight);
        world.plan([0; 3], 0, true, [0, 3], false).unwrap();
        assert!(!world.in_flight);
        assert!(world.tickets.is_empty());
        assert_eq!(world.regions.visible().count(), 0);
        assert!(matches!(world.capture, Some(Capture::Catalog)));
    }

    #[test]
    fn missing_halo_sleeps_until_last_column_returns() {
        let mut world = World::new(LiveRenderer::default());
        let bounds = Bounds::new([0; 3], [1; 3]).unwrap();
        world.regions = State::new(config().with_bounds(Some(bounds)));
        world.settings = Some(0);
        let plan = |w: &mut World| w.plan([0; 3], 0, false, [0, 3], true).unwrap().1;
        assert_eq!(plan(&mut world), u64::MAX);
        let catalog = [0u8; 16];
        world.respond_slice(&catalog, 1 | 1 << 35, 0).unwrap();
        world.terrain_event([-1, 0, -1], TerrainEvent::BiomesChanged);
        world.terrain_event([4, 0, 4], TerrainEvent::BiomesChanged);
        assert_eq!(plan(&mut world), 0);
        world.terrain_event([-1, 0, -1], TerrainEvent::ColumnLoaded);
        world.terrain_event([-1, 0, -1], TerrainEvent::ColumnLoaded);
        assert_eq!(plan(&mut world), 0);
        world.terrain_event([-1, 0, -1], TerrainEvent::ColumnRemoved);
        world.terrain_event([4, 0, 4], TerrainEvent::ColumnLoaded);
        assert_eq!(plan(&mut world), 0);
        world.terrain_event([-1, 0, -1], TerrainEvent::ColumnLoaded);
        assert_eq!(plan(&mut world), u64::MAX);
        let mut packet = vec![0u32; 4];
        for slot in 0..64 {
            packet.extend([slot, 0]);
        }
        world
            .respond_slice(bytemuck::cast_slice(&packet), 0, 0)
            .unwrap();
        assert_eq!(plan(&mut world), 0);
        assert_eq!(world.plan([0; 3], 0, false, [0, 3], false).unwrap().1, 0);
        assert_eq!(world.regions.visible().count(), 0);
        world.plan([0; 3], 0, false, [0, 3], false).unwrap();
        assert_eq!(world.regions.visible().count(), 1);
    }

    #[test]
    fn partial_capture_revisits_edited_slots_before_publication() {
        let mut world = World::new(LiveRenderer::default());
        world.regions =
            State::new(config().with_bounds(Some(Bounds::new([0; 3], [1; 3]).unwrap())));
        world.settings = Some(0);
        let plan = |w: &mut World| w.plan([0; 3], 0, false, [0, 3], true).unwrap().1;
        assert_eq!(world.plan([0; 3], 0, false, [0, 3], false).unwrap().1, 0);
        assert_eq!(plan(&mut world), u64::MAX);
        let first = [0u32, 0, 0, 0, 0, 0];
        world
            .respond_slice(bytemuck::cast_slice(&first), 0, !1)
            .unwrap();
        assert_eq!(world.regions.visible().count(), 0);
        assert_eq!(world.plan([0; 3], 0, false, [0, 3], false).unwrap().1, 0);
        world.terrain_event([8; 3], TerrainEvent::BlockChanged);
        assert_eq!(plan(&mut world), u64::MAX);
        let mut packet = vec![0u32; 4];
        for slot in 0..64 {
            packet.extend([slot, 0]);
        }
        world
            .respond_slice(bytemuck::cast_slice(&packet), 0, 0)
            .unwrap();
        assert_eq!(plan(&mut world), 0);
        assert_eq!(world.plan([0; 3], 0, false, [0, 3], false).unwrap().1, 0);
        assert_eq!(world.regions.visible().count(), 0);
        world.plan([0; 3], 0, false, [0, 3], false).unwrap();
        assert_eq!(world.regions.visible().count(), 1);
    }

    #[test]
    fn partial_catalog_delta_returns_to_a_capture_completed_next_frame() {
        let mut world = World::new(LiveRenderer::default());
        world.regions =
            State::new(config().with_bounds(Some(Bounds::new([0; 3], [1; 3]).unwrap())));
        world.settings = Some(0);
        let plan = |w: &mut World, capture| w.plan([0; 3], 0, false, [0, 3], capture).unwrap().1;
        assert_eq!(plan(&mut world, true), u64::MAX);
        // 含一个状态对增量和槽 0，必须在工作帧持有的目录中解包。
        let first = [0u32, 0, 0, 12, 0, 0, 0, 0, 0];
        world
            .respond_slice(bytemuck::cast_slice(&first), 0, !1)
            .unwrap();
        plan(&mut world, false);
        assert!(world.in_flight);
        assert_eq!(plan(&mut world, true), !1);
        let mut packet = vec![0u32; 4];
        for slot in 1..64 {
            packet.extend([slot, 0]);
        }
        world
            .respond_slice(bytemuck::cast_slice(&packet), 0, 0)
            .unwrap();
        plan(&mut world, false);
        assert_eq!(world.regions.visible().count(), 0);
        plan(&mut world, false);
        let handle = world.regions.find(Chunk::new([0; 3], 0)).unwrap();
        let mut first_only = VirtualSection::default();
        world
            .catalog
            .build_captured(bytemuck::cast_slice(&[0u32, 0]), &mut first_only, 1)
            .unwrap();
        assert!(!first_only.retain_changes(&world.regions.resource(handle).unwrap().meshes.batch));
    }

    #[test]
    fn vertical_motion_reuses_overlap_and_edits_capture_one_slot() {
        let mut world = World::new(LiveRenderer::default());
        let bounds = Bounds::new([0, -1, 0], [1, 12, 1]).unwrap();
        world.regions = State::new(config().with_bounds(Some(bounds)));
        world.settings = Some(0);
        let settle = |world: &mut World, y| {
            for _ in 0..40 {
                let (_, mask) = world.plan([0, y, 0], 0, false, [-4, 47], true).unwrap();
                if mask == 0 {
                    world.plan([0, y, 0], 0, false, [-4, 47], false).unwrap();
                    if !world.in_flight && world.output.coverage.patches().is_empty() {
                        return;
                    }
                    continue;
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
        let generation = world.static_generation;
        world.terrain_event([24, 216, 40], TerrainEvent::BlockChanged);
        assert_eq!(
            world.plan([0, 512, 0], 0, false, [-4, 47], true).unwrap(),
            ([0, 12, 0], 1 << 25)
        );
        assert!(world.plan([0, 512, 0], 0, false, [-4, 47], true).is_err());
        let packet = [0u32, 0, 0, 0, 25, 0];
        world
            .respond_slice(bytemuck::cast_slice(&packet), 0, 0)
            .unwrap();
        assert!(
            world
                .respond_slice(bytemuck::cast_slice(&packet), 0, 0)
                .is_err()
        );
        assert_eq!(
            world.plan([0, 512, 0], 0, false, [-4, 47], true).unwrap().1,
            0
        );
        assert!(world.output.coverage.patches().is_empty());
        assert_eq!(world.static_generation, generation);
        world.plan([0, 512, 0], 0, false, [-4, 47], false).unwrap();
        world.plan([0, 512, 0], 0, false, [-4, 47], false).unwrap();
        assert_eq!(world.regions.resource(overlap).unwrap().dirty, 0);
        // 即使本帧构建额度已耗尽，瞬移也会在一次规划中撤下所有旧叶。
        assert!(world.regions.visible().count() > 8);
        let (_, mask) = world
            .plan([64000, 512, 0], 0, false, [-4, 47], false)
            .unwrap();
        assert_eq!(mask, 0);
        assert_eq!(world.regions.visible().count(), 0);
    }
}
