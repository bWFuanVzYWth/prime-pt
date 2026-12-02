//! 工作帧独占目录、材质和旧网格。返回的候选只包含 CPU 数据，渲染线程验证票据后才能上传。
use laser_engine::chunk_manager::{Build, Handle};
use prime_renderer::Result;
use rayon::prelude::*;
use std::sync::mpsc;
use terrain::{Terrain, VirtualSection};

#[derive(Default)]
pub(super) struct RegionMeshes {
    pub(super) rectangles: terrain::RectangleCache,
    pub(super) batch: VirtualSection,
}

impl RegionMeshes {
    /// 单个退役批次占用一个工作线程，避免瞬移时许多线程同时向堆归还小网格。
    pub(super) fn retire(regions: Vec<Self>, catalog: &Terrain) {
        if !regions.is_empty() {
            catalog
                .worker_pool()
                .expect("prepared terrain pool")
                .spawn_fifo(move || drop(regions));
        }
    }
}

/// 宿主复用 FFM 缓冲，故仅保存目录后方的槽数据。票据由区块管理器持有至下一帧验收。
pub(super) struct SlotPacket {
    pub(super) epoch: usize,
    pub(super) mask: u64,
    pub(super) slots: Vec<u8>,
}
pub(super) struct CapturedBuild {
    pub(super) build: Build,
    pub(super) pieces: Vec<SlotPacket>,
    pub(super) batch: VirtualSection,
}

pub(super) struct PreparedBuild {
    #[cfg(feature = "upload-bench")]
    pub(super) stages: [std::time::Duration; 4],
    #[cfg(feature = "upload-bench")]
    pub(super) slots: Vec<[u64; 6]>,
    #[cfg(feature = "upload-bench")]
    pub(super) bands: Vec<[u64; 3]>,
    pub(super) batch: VirtualSection,
    pub(super) rectangles: terrain::RectangleCache,
    pub(super) geometry: Option<prime_renderer::PreparedSection>,
}

impl CapturedBuild {
    fn prepare(
        &mut self,
        previous: Option<&RegionMeshes>,
        catalog: &Terrain,
        materials: prime_renderer::SectionMaterials<'_>,
    ) -> Result<Option<PreparedBuild>> {
        let mut batch = std::mem::take(&mut self.batch);
        #[cfg(feature = "upload-bench")]
        let start = std::time::Instant::now();
        #[cfg(feature = "upload-bench")]
        let mut slots = Vec::new();
        for piece in &self.pieces {
            #[cfg(feature = "upload-bench")]
            slots.extend(catalog.profile_captured(&piece.slots, &mut batch, piece.mask)?);
            #[cfg(not(feature = "upload-bench"))]
            catalog.build_captured(&piece.slots, &mut batch, piece.mask)?;
        }
        if previous.is_some_and(|old| !batch.retain_changes(&old.batch)) {
            return Ok(None);
        }
        #[cfg(feature = "upload-bench")]
        let meshed = std::time::Instant::now();
        let mut packer = terrain::RectanglePacker::default();
        let ((v, a, i, e), rectangles) = batch.pack_update(
            previous.map(|r| (&r.batch, &r.rectangles)),
            catalog,
            &mut packer,
        );
        #[cfg(feature = "upload-bench")]
        let packed = std::time::Instant::now();
        let geometry = materials.prepare(v, a, i, e, catalog.worker_pool())?;
        Ok(Some(PreparedBuild {
            #[cfg(feature = "upload-bench")]
            slots,
            #[cfg(feature = "upload-bench")]
            bands: packer.band_times,
            #[cfg(feature = "upload-bench")]
            stages: [
                meshed - start,
                packer.merge_time,
                (packed - meshed).saturating_sub(packer.merge_time),
                packed.elapsed(),
            ],
            batch,
            rectangles,
            geometry,
        }))
    }
}

// 每批移动目录和旧网格的所有权。工作线程只接触 CPU 数据；句柄和票据始终由宿主验证。
pub(super) struct BuildInput {
    pub(super) handle: Handle,
    pub(super) capture: CapturedBuild,
    pub(super) previous: Option<RegionMeshes>,
}
pub(super) struct BuildOutput {
    pub(super) handle: Handle,
    pub(super) build: Build,
    pub(super) previous: Option<RegionMeshes>,
    pub(super) result: Result<Option<PreparedBuild>>,
}
pub(super) struct FrameWork {
    #[cfg(feature = "upload-bench")]
    pub(super) frame: u64,
    pub(super) catalog: Terrain,
    pub(super) materials: prime_renderer::FrameMaterials,
    pub(super) inputs: Vec<BuildInput>,
    pub(super) partial: Option<CapturedBuild>,
    pub(super) deltas: Vec<Vec<u8>>,
    pub(super) retired: Vec<RegionMeshes>,
}
pub(super) struct FrameOutput {
    #[cfg(feature = "upload-bench")]
    pub(super) frame: u64,
    pub(super) catalog: Terrain,
    pub(super) materials: prime_renderer::FrameMaterials,
    pub(super) builds: Vec<BuildOutput>,
    pub(super) partial: Option<CapturedBuild>,
    pub(super) status: Result<()>,
}
impl FrameWork {
    fn run(self) -> FrameOutput {
        let Self {
            #[cfg(feature = "upload-bench")]
            frame,
            mut catalog,
            materials,
            mut inputs,
            mut partial,
            deltas,
            retired,
        } = self;
        let mut builds = Vec::with_capacity(inputs.len());
        let status = (|| -> Result<()> {
            // 按捕获时的目录代分组。同代任务可任意窃取；只有旧协议中的实际目录修改才引入屏障。
            for (epoch, next_delta) in deltas
                .iter()
                .map(Some)
                .chain(std::iter::once(None))
                .enumerate()
            {
                let n = inputs
                    .partition_point(|i| i.capture.pieces.last().is_some_and(|p| p.epoch <= epoch));
                if n != 0 {
                    catalog
                        .worker_pool()
                        .expect("prepared terrain pool")
                        .install(|| {
                            builds.par_extend(inputs.par_drain(..n).map(|mut input| {
                                let result = input.capture.prepare(
                                    input.previous.as_ref(),
                                    &catalog,
                                    materials.view(),
                                );
                                BuildOutput {
                                    handle: input.handle,
                                    build: input.capture.build,
                                    previous: input.previous,
                                    result,
                                }
                            }));
                        });
                }
                // 跨代续捕必须先按旧规则解开早到的片段，然后才能安装新目录。
                let next = inputs.first_mut().map(|i| &mut i.capture);
                for capture in next.into_iter().chain(partial.iter_mut()) {
                    let n = capture.pieces.partition_point(|p| p.epoch <= epoch);
                    for piece in capture.pieces.drain(..n) {
                        catalog.build_captured(&piece.slots, &mut capture.batch, piece.mask)?;
                    }
                }
                if let Some(delta) = next_delta {
                    catalog.install_catalog_delta(delta)?;
                }
            }
            Ok(())
        })();
        // 即使目录损坏，所有借出的旧网格也必须归还。
        builds.extend(inputs.into_iter().map(|i| BuildOutput {
            handle: i.handle,
            build: i.capture.build,
            previous: i.previous,
            result: Ok(None),
        }));
        RegionMeshes::retire(retired, &catalog);
        FrameOutput {
            #[cfg(feature = "upload-bench")]
            frame,
            catalog,
            materials,
            builds,
            partial,
            status,
        }
    }
}
pub(super) struct FrameWorker {
    sender: Option<mpsc::Sender<FrameWork>>,
    results: mpsc::Receiver<FrameOutput>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl FrameWorker {
    /// 启动单个批次接收线程。所有建网任务在目录自有的 Rayon 池中执行。
    pub(super) fn new() -> Result<Self> {
        let (sender, work) = mpsc::channel::<FrameWork>();
        let (completed, results) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("terrain-frame".into())
            .spawn(move || {
                while let Ok(work) = work.recv() {
                    if completed.send(work.run()).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            sender: Some(sender),
            results,
            thread: Some(thread),
        })
    }

    /// 交出上一帧已归还的目录。调用方至多保有一个在途批次。
    pub(super) fn submit(&self, work: FrameWork) -> Result<()> {
        self.sender
            .as_ref()
            .unwrap()
            .send(work)
            .map_err(|_| "terrain worker stopped".into())
    }

    /// 在下一帧发布前取回整批及其目录和缓存。
    pub(super) fn receive(&self) -> Result<FrameOutput> {
        self.results
            .recv()
            .map_err(|_| "terrain worker stopped".into())
    }
}
impl Drop for FrameWorker {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
