/// 只有整体时序域被替换，或调用者明确要求重新开始，才允许作废全部消费者。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlobalReset {
    WorldReplaced,
    SceneDomainReplaced,
    RenderDomainChanged,
    ExplicitRequested,
}

/// 一个渲染会话的全局时序状态。消费者在录制前读取；提交成功后才接受当前帧。
/// 冷启动与失效后 accepted_frames 为零，采样器帧号由调用者独立维护。
#[derive(Default, Debug)]
pub struct FrameHistory {
    accepted_frames: u32,
    last_reset: Option<GlobalReset>,
}
impl FrameHistory {
    /// 当前历史域中已接受的帧数，供累积器与重建器判断首帧。
    pub fn accepted_frames(&self) -> u32 {
        self.accepted_frames
    }
    /// 最近一次全局失效的原因；新会话为 None。
    pub fn last_reset(&self) -> Option<GlobalReset> {
        self.last_reset
    }
    pub(crate) fn invalidate(&mut self, reason: GlobalReset) {
        self.accepted_frames = 0;
        self.last_reset = Some(reason);
    }
    pub(crate) fn accept(&mut self) {
        self.accepted_frames = self.accepted_frames.saturating_add(1);
    }
}
