//! 一次开启到关闭之间的实时会话。宿主设备借用随渲染器一起结束。
use prime_renderer::LiveRenderer;
pub use prime_renderer::{BorrowedDevice, CameraSnapshot, FrameStatus, Result};
use terrain::{Terrain, VirtualSection};

pub struct App {
    renderer: LiveRenderer,
    terrain: Terrain,
}

impl App {
    /// 从宿主借用设备，为本次会话创建空地形和捕获计划。
    /// # Safety
    /// 设备和图形队列必须满足 LiveRenderer::bind_host 的契约并存活到 App 销毁。
    pub unsafe fn new(host: BorrowedDevice) -> Self {
        let mut renderer = LiveRenderer::default();
        unsafe {
            renderer.bind_host(host);
        }
        Self {
            renderer,
            terrain: Terrain::default(),
        }
    }

    /// 返回当前虚拟 section，供 Minecraft 转发变化并取得待捕获掩码。
    pub fn batch(&mut self) -> &mut VirtualSection {
        &mut self.terrain.batch
    }

    /// 消费捕获快照并向渲染器发布本次地形。
    pub fn publish(&mut self, packet: &[u8]) -> Result<()> {
        self.terrain.apply(packet)?;
        let (vertices, storage) = self.terrain.pack()?;
        self.renderer.upload(&vertices, &storage)
    }

    /// 使用本帧借入的相机和图像渲染当前批次。
    /// # Safety
    /// 图像和图集须满足 LiveRenderer::draw 的布局、同步和生命周期要求。
    pub unsafe fn frame(
        &mut self,
        camera: &CameraSnapshot,
        target: u64,
        depth: u64,
        atlas: u64,
        width: u32,
        height: u32,
    ) -> Result<FrameStatus> {
        unsafe {
            self.renderer.draw(
                camera,
                self.terrain.batch.origin(),
                target,
                depth,
                atlas,
                width,
                height,
            )
        }
    }
}
