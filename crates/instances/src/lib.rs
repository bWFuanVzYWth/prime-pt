//! 动态实例的模板、皮肤以及最近一次成功发布的帧。静态地形只提供共享的烘焙方块数据。

use laser_engine::vulkan::{AffineInstance, InstanceTransforms, SimilarityInstance, Translation};
use prime_renderer::{LiveRenderer, Result};
use terrain::Terrain;
mod features;
mod frame;
mod models;
/// 本轮准备发布的静态几何与平移实例，生命周期截止于同步发布返回。
pub type StaticPrefix<'a> = (&'a [&'a prime_renderer::RayGeometry], &'a [Translation]);
/// 一个渲染会话独占模板和皮肤。静态覆盖变化后须重新提交相对于新原点的动态实例。
#[derive(Default)]
pub struct Instances {
    blocks: Vec<u32>,
    block_face_gain: Vec<f32>,
    bone_base: u32,
    bone_gain: Vec<f32>,
    skins: Vec<u64>,
    last_frame: Vec<u8>,
    feature_geometry: Option<prime_renderer::RayGeometry>,
    feature_source: Vec<u8>,
}
fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N]> {
    let (v, tail) = bytes
        .split_at_checked(N)
        .ok_or("truncated feature packet")?;
    *bytes = tail;
    Ok(v.try_into()?)
}

impl Instances {
    /// 调用方已用静态 TLAS 替换上次动态发布，下一帧须重新绑定。
    pub fn static_replaced(&mut self) {
        self.last_frame.clear();
    }
}
