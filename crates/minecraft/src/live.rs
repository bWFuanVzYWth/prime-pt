//! Minecraft FFM 入口。ClientSession 串行化所有调用，设备相关调用限于渲染线程。
use prime_pt::{App, BorrowedDevice, CameraSnapshot, SamplingStrategies};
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
    renderer: i32,
    omm: i32,
    ser: i32,
    sampling: u32,
    ray_query: i32,
) -> *mut App {
    let Some(sampling) = SamplingStrategies::from_bits(sampling) else {
        eprintln!("prime_pt: unknown sampling strategy");
        return std::ptr::null_mut();
    };
    let host = BorrowedDevice {
        instance,
        physical,
        device,
        queue,
        family,
        opacity_micromap: omm != 0,
        shader_reorder: ser != 0,
        ray_query: ray_query != 0,
    };
    let result = match renderer {
        0 | 2 => unsafe { App::new(host, prime_pt::Renderer::RealtimePt, sampling) },
        1 => unsafe { App::new(host, prime_pt::Renderer::VanillaRt, sampling) },
        _ => Err("unknown renderer".into()),
    };
    match result {
        Ok(mut app) => {
            if renderer == 2 {
                unsafe { app.enable_rr() };
            }
            Box::into_raw(Box::new(app))
        }
        Err(error) => {
            eprintln!("prime_pt: {error}");
            std::ptr::null_mut()
        }
    }
}

/// 接收当前两张宿主图集里原版材质对应的矩形。
/// # Safety
/// app 独占，packet 在调用期间可读 bytes 字节。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_presets(app: *mut App, packet: *const u8, bytes: u32) -> i32 {
    status(unsafe { (*app).presets(std::slice::from_raw_parts(packet, bytes as usize)) })
}

/// 暂存一次资源换代的 sprite 覆盖率数据。
/// # Safety
/// 渲染线程独占 app；packet 在同步调用期间可读 bytes 字节。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_opacity(
    app: *mut App,
    width: u32,
    height: u32,
    packet: *const u8,
    bytes: u32,
) -> i32 {
    status(unsafe {
        (*app).opacity(
            [width, height],
            std::slice::from_raw_parts(packet, bytes as usize),
        )
    })
}

/// 转发区块通知；只访问可跨线程传递的捕获计划。
/// # Safety
/// app 有效，且宿主已串行化与会话的所有访问。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_terrain_event(app: *mut App, x: i32, y: i32, z: i32, kind: i32) {
    use prime_pt::TerrainEvent;
    let event = match kind {
        0 => TerrainEvent::BlockChanged,
        1 => TerrainEvent::ColumnLoaded,
        2 => TerrainEvent::ColumnRemoved,
        3 => TerrainEvent::BiomesChanged,
        _ => return,
    };
    unsafe { (*app).terrain_event([x, y, z], event) }
}

/// 按宿主剩余的纳秒数推进规划，返回待捕获的对齐原点和掩码，同时提交已经就绪的覆盖变化。
/// # Safety
/// app 有效且独占，origin 和 mask 分别指向可写的三个 i32 和一个 u64。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_plan(
    app: *mut App,
    x: i32,
    y: i32,
    z: i32,
    settings: i32,
    reload: i32,
    min_y: i32,
    max_y: i32,
    allow_build: i32,
    origin: *mut [i32; 3],
    mask: *mut u64,
) -> i32 {
    status(
        unsafe {
            (*app).plan(
                [x, y, z],
                settings,
                reload != 0,
                [min_y, max_y],
                allow_build != 0,
            )
        }
        .map(|(coord, dirty)| unsafe {
            origin.write(coord);
            mask.write(dirty);
        }),
    )
}

/// 发布本次捕获的数据。
/// # Safety
/// 渲染线程独占 app，packet 在调用期间可读 bytes 字节。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_sections(app: *mut App, packet: *const u8, bytes: u32) -> i32 {
    status(unsafe { (*app).publish(std::slice::from_raw_parts(packet, bytes as usize)) })
}

/// 提交当前模型资源代的新部件和皮肤。
/// # Safety
/// 渲染线程独占 app，packet 在调用期间可读 bytes 字节。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_models(app: *mut App, packet: *const u8, bytes: u32) -> i32 {
    status(unsafe { (*app).models(std::slice::from_raw_parts(packet, bytes as usize)) })
}

/// 按需查询光追输入分辨率。高 32 位宽、低 32 位高，未就绪时返回 0。
/// # Safety
/// 宿主在查询期间独占有效的 app。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_trace_extent(app: *mut App) -> u64 {
    match unsafe { (*app).trace_extent() } {
        Ok([w, h]) => (u64::from(w) << 32) | u64::from(h),
        Err(_) => 0,
    }
}

/// 保存当前帧的线性 RGB。路径为宿主准备的 UTF-8 文件名，调用返回后可释放。
/// # Safety
/// 渲染线程独占 app，path 在调用期间指向以零结尾的有效字节串。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_save_exr(app: *mut App, path: *const std::ffi::c_char) -> i32 {
    let path = unsafe { std::ffi::CStr::from_ptr(path) };
    status(
        path.to_str()
            .map_err(Into::into)
            .and_then(|s| unsafe { (*app).save_exr(s.as_ref()) }),
    )
}

/// 绘制到本帧宿主附件。返回 0 表示未提交，1 表示实时画面，2 表示快照。
/// -1 表示绘制失败，-2 表示 SDK 失败，宿主释放会话后可以改用普通 PT。
/// # Safety
/// 渲染线程独占 app，camera 对齐且可读。图像须满足 App::frame 的约束。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_frame(
    app: *mut App,
    camera: *const CameraSnapshot,
    target: u64,
    depth: u64,
    atlas: u64,
    particles: u64,
    items: u64,
    ticks: u64,
    features: *const u8,
    bytes: u32,
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    z: i32,
    settings: i32,
    min_y: i32,
    max_y: i32,
) -> i32 {
    match unsafe {
        (*app).frame(
            &*camera,
            target,
            depth,
            [atlas, particles, items],
            [ticks as u32, (ticks >> 32) as u32],
            std::slice::from_raw_parts(features, bytes as usize),
            width,
            height,
            [x, y, z],
            settings,
            [min_y, max_y],
        )
    } {
        Ok(prime_pt::FrameStatus::Submitted) => {
            if unsafe { (*app).snapshot_active() } {
                2
            } else {
                1
            }
        }
        Ok(_) => 0,
        Err(error)
            if matches!(
                error.downcast_ref(),
                Some(prime_renderer::VulkanError::Streamline(_))
            ) =>
        {
            eprintln!("prime_pt: {error}");
            -2
        }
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

/// 配置仅用于上传基准的有限规划域。
/// # Safety
/// 渲染线程独占有效会话，且尚未安装目录。
#[cfg(feature = "upload-bench")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_bench_domain(app: &mut App, x: i32, y: i32, z: i32) -> i32 {
    status(app.set_bench_domain([x, y, z]))
}

/// 返回真实静态实例数，最终帧可要求等待 GPU 完成。
/// # Safety
/// 渲染线程独占有效会话，设备仍存活。sample 指向对齐且独占可写的 words 个 u64。
#[cfg(feature = "upload-bench")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_bench_frame(
    app: &mut App,
    drain: i32,
    sample: *mut u64,
    words: u32,
) -> i32 {
    if !matches!(words, 17 | 28 | 31) || sample.is_null() {
        return -1;
    }
    app.bench_visible(drain != 0, unsafe {
        std::slice::from_raw_parts_mut(sample, words as usize)
    })
    .map_or(-1, |n| n as i32)
}

/// 在基准会话的当前资源代上校验原版输入。
/// # Safety
/// 两段缓冲在调用期间分别可读 len 和 size 字节，宿主独占会话。
#[cfg(feature = "upload-bench")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_bench_verify_capture(
    app: &App,
    packet: *const u8,
    len: u32,
    expected: *const u8,
    size: u32,
) -> i32 {
    status(unsafe {
        app.verify_raw_capture(
            std::slice::from_raw_parts(packet, len as usize),
            std::slice::from_raw_parts(expected, size as usize),
        )
    })
}

/// 在基准计时区间外排出本轮采样。
/// # Safety
/// 渲染线程独占有效会话。
#[cfg(feature = "upload-bench")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn prime_bench_report(app: &mut App) {
    app.report_slots();
}
