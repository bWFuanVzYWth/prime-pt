//! Minecraft FFM 入口。ClientSession 串行化所有调用，设备相关调用限于渲染线程。
use prime_pt::{App, BorrowedDevice, CameraSnapshot};
fn status(result: prime_pt::Result<()>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("prime_pt: {err}");
            -1
        }
    }
}

/// 新建会话，返回由 prime_reset 消费的独占句柄。
/// # Safety
/// 宿主须满足 App::new 的设备约束。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_device(
    instance: u64,
    physical: u64,
    device: u64,
    queue: u64,
    family: u32,
) -> *mut App {
    Box::into_raw(Box::new(unsafe {
        App::new(BorrowedDevice {
            instance,
            physical,
            device,
            queue,
            family,
        })
    }))
}

/// 转发区块通知；只访问可跨线程传递的捕获计划。
/// # Safety
/// app 有效，且宿主已串行化与会话的所有访问。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_dirty(app: *mut App, x: i32, y: i32, z: i32, column: i32) {
    unsafe {
        (*app).batch().invalidate(x, y, z, column != 0);
    }
}

/// 写入批次原点并返回脏 section 掩码。
/// # Safety
/// app 有效且独占，origin 指向三个可写的 i32。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_plan(
    app: *mut App,
    x: i32,
    y: i32,
    z: i32,
    settings: i32,
    reload: i32,
    origin: *mut [i32; 3],
) -> u64 {
    let plan = unsafe { (*app).batch() };
    let dirty = plan.take([x, y, z], settings, reload != 0);
    unsafe {
        origin.write(plan.origin());
    }
    dirty
}

/// 发布本次捕获的数据。
/// # Safety
/// 渲染线程独占 app，packet 在调用期间可读 bytes 字节。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_sections(app: *mut App, packet: *const u8, bytes: u32) -> i32 {
    status(unsafe { (*app).publish(std::slice::from_raw_parts(packet, bytes as usize)) })
}

/// 绘制到本帧宿主附件。
/// # Safety
/// 渲染线程独占 app，camera 对齐且可读。图像须满足 App::frame 的约束。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_frame(
    app: *mut App,
    camera: *const CameraSnapshot,
    target: u64,
    depth: u64,
    atlas: u64,
    width: u32,
    height: u32,
) -> i32 {
    match unsafe { (*app).frame(&*camera, target, depth, atlas, width, height) } {
        Ok(prime_pt::FrameStatus::Submitted) => 1,
        Ok(_) => 0,
        Err(error) => status(Err(error)),
    }
}

/// 销毁本次会话，释放其地形、渲染器与宿主借用。
/// # Safety
/// 渲染线程须恰好一次交回 prime_device 创建的句柄，此后不得再次使用。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_reset(app: *mut App) {
    drop(unsafe { Box::from_raw(app) });
}
