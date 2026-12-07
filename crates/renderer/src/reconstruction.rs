use crate::Result;
use glam::{Mat4, Vec4};
use laser_engine::{
    streamline::{Application, Frame},
    vulkan::RayDispatch,
};
use mc_rt_surface::Camera;

const APPLICATION: Application<'static> = Application {
    engine_version: c"prime_pt",
    project_id: c"29d665c9-1f37-4e82-bd7b-5a17aac30bcd",
};
fn projection(c: Camera) -> (Mat4, Mat4) {
    let [pos, forward, right, up] = c.map(|v| Vec4::from_array(v).truncate());
    let pose = Mat4::from_cols(
        right.normalize().extend(0.),
        up.normalize().extend(0.),
        forward.normalize().extend(0.),
        pos.extend(1.),
    );
    let projection = Mat4::perspective_lh(
        2. * up.length().atan(),
        right.length() / up.length(),
        0.01,
        1e6,
    );
    (pose, projection)
}
fn halton(mut n: u32, base: u32) -> f32 {
    let mut weight = 1.;
    let mut value = 0.;
    while n != 0 {
        weight /= base as f32;
        value += weight * (n % base) as f32;
        n /= base;
    }
    value - 0.5
}
/// 由持有唯一渲染会话的调用方保证设备和 Streamline 的生命周期。
pub(crate) unsafe fn prepare(
    dispatch: &mut RayDispatch,
    p: &mut realtime_pt::Params,
    quality: laser_engine::streamline::Quality,
) -> Result<()> {
    unsafe { prepare_impl(dispatch, p, quality, None) }
}
/// 消融固定相机采样点，但 SDK 帧号仍正常递增；只供诊断测试，不改变游戏抖动。
#[cfg(test)]
pub(crate) unsafe fn prepare_fixed(
    dispatch: &mut RayDispatch,
    p: &mut realtime_pt::Params,
    quality: laser_engine::streamline::Quality,
) -> Result<()> {
    unsafe { prepare_impl(dispatch, p, quality, Some([0.; 2])) }
}
unsafe fn prepare_impl(
    dispatch: &mut RayDispatch,
    p: &mut realtime_pt::Params,
    quality: laser_engine::streamline::Quality,
    fixed_jitter: Option<[f32; 2]>,
) -> Result<()> {
    let input = unsafe { dispatch.prepare_reconstruction(APPLICATION, quality)? };
    let (camera, proj) = projection(p.camera);
    let (previous, old_proj) = projection(p.previous_camera);
    let view = camera.inverse();
    let clip_to_previous = old_proj * previous.inverse() * camera * proj.inverse();
    let xyz = |v: [f32; 4]| Vec4::from_array(v).truncate();
    let up = xyz(p.camera[3]);
    let right = xyz(p.camera[2]);
    let ratio = dispatch.extent().0 as f32 / input[0] as f32;
    let phases = (8. * ratio * ratio).round().max(1.) as u32;
    let phase = p.frame % phases + 1;
    let jitter = fixed_jitter.unwrap_or([halton(phase, 2), halton(phase, 3)]);
    if !clip_to_previous.is_finite()
        || !proj.is_finite()
        || !view.is_finite()
        || !proj.inverse().is_finite()
    {
        return Err(format!(
            "invalid RR camera: current={:?}, previous={:?}",
            p.camera, p.previous_camera
        )
        .into());
    }
    dispatch.set_reconstruction_frame(Frame {
        command: 0,
        index: p.frame,
        reset: u32::from(p.history_frames == 0),
        jitter: jitter.map(|x| -x),
        near_plane: 0.01,
        far_plane: 1e6,
        fov: 2. * up.length().atan(),
        aspect: right.length() / up.length(),
        position: xyz(p.camera[0]).to_array(),
        up: up.normalize().to_array(),
        right: right.normalize().to_array(),
        forward: xyz(p.camera[1]).normalize().to_array(),
        world_to_view: view.to_cols_array(),
        view_to_world: camera.to_cols_array(),
        view_to_clip: proj.to_cols_array(),
        clip_to_view: proj.inverse().to_cols_array(),
        clip_to_previous: clip_to_previous.to_cols_array(),
        previous_to_clip: (proj * view * previous * old_proj.inverse()).to_cols_array(),
        images: Default::default(),
    })?;
    p.rr_jitter = jitter;
    Ok(())
}
