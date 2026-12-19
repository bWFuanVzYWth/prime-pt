//! 一次开启到关闭之间的实时会话。宿主设备借用随渲染器一起结束。
use prime_renderer::LiveRenderer;
pub use prime_renderer::{
    BorrowedDevice, CameraSnapshot, FrameStatus, GlobalReset, Renderer, Result, SamplingStrategies,
};
pub use world::TerrainEvent;
use world::World;
mod terrain_frame;
mod world;

pub struct App {
    // renderer 先结束在途帧，再释放命中着色器按地址读取的皮肤缓冲。
    world: World,
    instances: instances::Instances,
    snapshot: Option<(CameraSnapshot, [u32; 2])>,
    has_realtime_frame: bool,
}

impl App {
    /// 用真实游戏提供的逐项真值核对原始区块的原生解码。
    #[cfg(feature = "upload-bench")]
    pub fn verify_raw_capture(&self, packet: &[u8], expected: &[u8]) -> Result<()> {
        Ok(self.world.catalog.verify_raw(packet, expected)?)
    }

    /// 基准启动时固定 4³ 个虚拟区块，后续请求、捕获和发布沿正常路径执行。
    #[cfg(feature = "upload-bench")]
    pub fn set_bench_domain(&mut self, low: [i32; 3]) -> Result<()> {
        let low = low.map(i64::from);
        self.world.bench_bounds = Some(laser_engine::chunk_manager::Bounds::new(
            low,
            low.map(|v| v + 4),
        )?);
        Ok(())
    }

    /// 查询已发布到静态实例前缀的 BLAS 数量。最终采样可等待本会话帧 fence。
    #[cfg(feature = "upload-bench")]
    pub fn bench_visible(&mut self, drain: bool, sample: &mut [u64]) -> Result<usize> {
        if !matches!(sample.len(), 17 | 28 | 31) {
            return Err("invalid frame sample length".into());
        }
        if drain {
            self.world.renderer.dispatch()?.wait_for_frame()?;
        }
        let ns = |d: std::time::Duration| d.as_nanos() as u64;
        let times = std::mem::take(&mut self.world.timings);
        sample[0] = ns(times.upload);
        sample[1..5].copy_from_slice(&times.stages.map(ns));
        sample[5] = ns(times.batch);
        sample[6] = ns(self.world.renderer.dispatch()?.take_fence_wait());
        sample[7..11].copy_from_slice(&times.material.map(ns));
        sample[11..14].copy_from_slice(&times.counts);
        sample[14] = ns(times.first_ready);
        sample[15] = ns(times.receive_wait);
        sample[16] = times.sampled_slots as u64;
        if sample.len() >= 28 {
            sample[17..22].copy_from_slice(
                &[
                    times.region_plan,
                    times.coverage,
                    times.retire,
                    times.dynamic,
                    times.presented,
                ]
                .map(ns),
            );
            sample[22..26].copy_from_slice(&self.world.renderer.draw_times);
            sample[26] = ns(times.retire_geometry);
            sample[27] = times.retired_regions;
        }
        if sample.len() == 31 {
            sample[28..31].copy_from_slice(&[times.frame, times.received_frame, times.issued_jobs]);
        }
        Ok(self.world.static_count)
    }

    /// 计时结束后一次性输出槽样本，避免 I/O 进入帧间隔。
    #[cfg(feature = "upload-bench")]
    pub fn report_slots(&mut self) {
        use std::fmt::Write;
        let mut report = String::new();
        for [slot, grid, tint, color, emit, index] in self.world.slot_samples.drain(..) {
            writeln!(
                report,
                "prime_slot {slot} {grid} {tint} {color} {emit} {index}"
            )
            .unwrap();
        }
        for [collect, sort, emit] in self.world.band_samples.drain(..) {
            writeln!(report, "prime_band {collect} {sort} {emit}").unwrap();
        }
        print!("{report}");
    }
    /// 从宿主借用设备，为本次会话创建地形管理器。
    /// # Safety
    /// 设备和图形队列必须满足 LiveRenderer::new 的契约并存活到 App 销毁。
    pub unsafe fn new(
        host: BorrowedDevice,
        mode: Renderer,
        sampling: SamplingStrategies,
    ) -> Result<Self> {
        let renderer = unsafe { LiveRenderer::new(host, mode, sampling) };
        Ok(Self {
            instances: Default::default(),
            world: World::new(renderer),
            snapshot: None,
            has_realtime_frame: false,
        })
    }

    /// 按宿主协商结果启用 RR。
    /// # Safety
    /// 遵守 LiveRenderer::enable_rr 的设备和独占契约。
    pub unsafe fn enable_rr(&mut self) {
        unsafe {
            self.world.renderer.enable_rr();
        }
    }

    /// 显式发布全局时序域的失效事件。
    pub fn invalidate_history(&mut self, reason: GlobalReset) {
        self.world.renderer.invalidate_history(reason);
    }

    /// 在资源目录发布前交接同代图集所有动画帧的覆盖范围。
    pub fn opacity(&mut self, extent: [u32; 2], bytes: &[u8]) -> Result<()> {
        self.world
            .stage_opacity(mc_opacity::Catalog::from_packet(extent, bytes)?)
    }
    /// 暂存与下一次模型目录一起发布的原版 sprite 布局。
    pub fn presets(&mut self, packet: &[u8]) -> Result<()> {
        self.world.stage_presets(packet)
    }
    /// 转发来自 Minecraft 的 section 或整列更新。列卸载撤销就绪证明，完整列到达可唤醒等待者。
    pub fn terrain_event(&mut self, pos: [i32; 3], event: TerrainEvent) {
        self.world.terrain_event(pos, event);
    }

    /// 推进三维覆盖并返回本帧需要捕获的 section 原点与槽位。
    /// 捕获阶段用 `allow_build = true` 逐个请求 virtual section。每帧结束捕获后，
    /// 实时宿主由 `frame` 在捕获结束时合并发布静态覆盖与动态实例，包括零额度帧。
    /// 非零掩码要求宿主在下一轮规划前恰好调用一次 [`Self::publish`]，只交回选中的槽位。
    /// 掩码为零时，资源重载仍需交回一次目录包。捕获或发布失败由宿主关闭本次会话。
    pub fn plan(
        &mut self,
        pos: [i32; 3],
        settings: i32,
        reload: bool,
        heights: [i32; 2],
        allow_build: bool,
    ) -> Result<([i32; 3], u64)> {
        let before = self.world.static_generation;
        let plan = self
            .world
            .plan(pos, settings, reload, heights, allow_build)?;
        if self.world.static_generation != before {
            self.instances.static_replaced();
        }
        Ok(plan)
    }

    /// 消费本轮唯一的捕获响应。前八字节为小端 6×6 缺列掩码，位号为 z*6+x。
    /// 返回后宿主可覆盖输入缓冲；完整槽包在本帧绘制前派发，下一帧绘制前收回结果并报告计算错误。
    /// 接着的八字节为下帧续捕的槽位。缺列掩码非零时只允许资源目录，保留构建请求直至依赖补齐；重复或未请求的响应返回错误。
    pub fn publish(&mut self, packet: &[u8]) -> Result<()> {
        let (mask, payload) = packet
            .split_at_checked(8)
            .ok_or("missing dependency mask")?;
        let missing = u64::from_le_bytes(mask.try_into()?);
        let (remaining, payload) = payload
            .split_at_checked(8)
            .ok_or("missing remaining mask")?;
        self.world
            .respond_slice(payload, missing, u64::from_le_bytes(remaining.try_into()?))?;
        Ok(())
    }
    /// 显式构建整代实例模板，撤回旧 TLAS 后一起替换目录和皮肤。
    pub fn models(&mut self, packet: &[u8]) -> Result<()> {
        self.snapshot = None;
        self.has_realtime_frame = false;
        self.world.collect_for_models()?;
        self.instances
            .models(&mut self.world.renderer, &self.world.catalog, packet)
    }
    /// 使用本帧借入的相机和图像渲染当前批次。
    /// # Safety
    /// 图像和图集须满足 LiveRenderer::draw 的布局、同步和生命周期要求。
    pub unsafe fn frame(
        &mut self,
        camera: &CameraSnapshot,
        target: u64,
        depth: u64,
        atlas: [u64; 3],
        atlas_ticks: [u32; 2],
        features: &[u8],
        width: u32,
        height: u32,
        player: [i32; 3],
        settings: i32,
        heights: [i32; 2],
    ) -> Result<FrameStatus> {
        if camera.snapshot_requested() {
            if let Some((captured, ticks)) = &mut self.snapshot {
                captured.update_snapshot_settings(camera);
                return unsafe {
                    self.world.renderer.draw(
                        captured,
                        self.world.origin,
                        target,
                        depth,
                        atlas,
                        *ticks,
                        width,
                        height,
                    )
                };
            }
        } else {
            self.snapshot = None;
        }
        let mut published = false;
        let before = self.world.static_generation;
        self.world.plan_with_scene(
            player,
            settings,
            false,
            heights,
            false,
            |renderer, catalog, origin, prefix| {
                self.instances.publish(
                    renderer,
                    catalog,
                    origin,
                    prefix.1.len(),
                    features,
                    Some(prefix),
                )?;
                published = true;
                Ok(())
            },
        )?;
        #[cfg(feature = "upload-bench")]
        let dynamic = std::time::Instant::now();
        if !published {
            if before != self.world.static_generation {
                self.instances.static_replaced();
            }
            self.instances.publish(
                &mut self.world.renderer,
                &self.world.catalog,
                self.world.origin,
                self.world.static_count,
                features,
                None,
            )?;
        }
        #[cfg(feature = "upload-bench")]
        {
            self.world.timings.dynamic += dynamic.elapsed();
        }
        // 从实时切入时连空场景也按当前内容冻结。仅直接冷启离线时等首批可见覆盖，
        // 否则还没完成首次建网就会永远停在加载画面。
        let requested = camera.snapshot_requested();
        let camera = camera
            .with_snapshot(requested && (self.has_realtime_frame || self.world.has_coverage()));
        // 首次从 RR 切入时还需要本代材质键。快照期间保留未派发的批次，恢复实时后再交给工作线程。
        if !camera.snapshot_requested() {
            self.world.dispatch_captures()?;
        } else {
            self.world.snapshot_terrain();
        }
        let status = unsafe {
            self.world.renderer.draw(
                &camera,
                self.world.origin,
                target,
                depth,
                atlas,
                atlas_ticks,
                width,
                height,
            )?
        };
        if matches!(status, FrameStatus::Submitted) {
            self.has_realtime_frame |= !requested;
            if camera.snapshot_requested() {
                self.snapshot = Some((camera, atlas_ticks));
                eprintln!(
                    "Offline snapshot accepted ({} terrain instances)",
                    self.world.static_count
                );
            }
            #[cfg(feature = "upload-bench")]
            let presented = std::time::Instant::now();
            self.world.presented();
            #[cfg(feature = "upload-bench")]
            {
                self.world.timings.presented += presented.elapsed();
            }
        }
        Ok(status)
    }

    /// 当前管线主射线的输入尺寸，跟随重建档位和离线管线切换。初始化前返回错误。
    pub fn trace_extent(&mut self) -> Result<[u32; 2]> {
        let extent = self.world.renderer.dispatch()?.trace_extent()?;
        Ok([extent.width, extent.height])
    }

    /// 同步导出最近提交的 PT 帧。调用期间宿主独占设备队列，失败不重置采样与曝光。
    pub fn save_exr(&mut self, path: &std::path::Path) -> Result<()> {
        self.world.renderer.save_exr(path)
    }

    /// 已提交快照的资源留在当前会话中，直至宿主切回实时或换代。
    pub fn snapshot_active(&self) -> bool {
        self.snapshot.is_some()
    }
}
