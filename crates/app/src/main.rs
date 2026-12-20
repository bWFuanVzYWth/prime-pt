//! 从一次完整地形导出构建离屏场景。进程只读取缓存，失效时由导出器从存档重建。
use clap::Parser;
use glam::DVec3;
use prime_renderer::{OffscreenPt, ReplayRegion, ReplayScene, Result, SequenceOptions};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};
use terrain::{ExportResources, RectanglePacker, Terrain, VirtualSection, section_path};

#[cfg(feature = "vcm")]
fn parse_vcm_term(name: &str) -> std::result::Result<prime_renderer::VcmTerm, &'static str> {
    use prime_renderer::VcmTerm::*;
    Ok(match name {
        "environment" => Environment,
        "emitter" => Emitter,
        "lamp" => Lamp,
        "sun" => Sun,
        "connection" => Connection,
        "sun-merge" => SunMerge,
        "lamp-merge" => LampMerge,
        "chain" => Chain,
        "sun-first" => SunFirst,
        "sun-caustic" => SunCaustic,
        "sun-indirect" => SunIndirect,
        _ => {
            return Err(
                "expected environment, emitter, lamp, sun, connection, sun-merge, lamp-merge, chain, sun-first, sun-caustic or sun-indirect",
            );
        }
    })
}

#[derive(Parser)]
#[command(about = "Render exported Minecraft terrain with Realtime PT")]
#[command(group(clap::ArgGroup::new("batch").args(["batch_spp","batch_ms"])))]
struct Args {
    /// Export directory containing scene.bin, catalog.bin and section meshes
    cache: PathBuf,
    #[arg(short, long, default_value = "terrain.png")]
    output: PathBuf,
    #[arg(long,default_value_t=1920,value_parser=clap::value_parser!(u32).range(1..))]
    width: u32,
    #[arg(long,default_value_t=1080,value_parser=clap::value_parser!(u32).range(1..))]
    height: u32,
    /// Accumulation budget in milliseconds, excluding setup, warmup and PNG
    #[arg(long,default_value_t=500,value_parser=clap::value_parser!(u64).range(1..))]
    ms: u64,
    /// Use an exact frame count and equally spaced poses for repeatable comparisons
    #[arg(long, conflicts_with = "ms")]
    frames: Option<std::num::NonZeroU32>,
    /// Camera position in world blocks (X,Y,Z)
    #[arg(long,value_parser=point,allow_hyphen_values=true,requires="target")]
    eye: Option<DVec3>,
    /// Look-at point in world blocks (X,Y,Z)
    #[arg(long,value_parser=point,allow_hyphen_values=true,requires="eye")]
    target: Option<DVec3>,
    /// Horizontal load radius around the look-at point in blocks
    #[arg(long,default_value_t=512,value_parser=clap::value_parser!(u32).range(1..))]
    radius: u32,
    /// Direction toward the sun in world coordinates
    #[arg(long, value_parser=point, default_value="-0.45,0.8,0.35",allow_hyphen_values=true)]
    sun: DVec3,
    /// Local solar time in Minecraft ticks: 0 is 06:00, 6000 noon, 12000 is 18:00
    #[arg(long, conflicts_with = "sun", value_parser = clap::value_parser!(u32).range(0..24000))]
    solar_ticks: Option<u32>,
    /// Observer latitude in degrees; north is positive
    #[arg(long, default_value_t = 30, allow_hyphen_values = true, requires = "solar_ticks",
        value_parser = clap::value_parser!(i32).range(-90..=90))]
    solar_latitude: i32,
    /// Ecliptic longitude: 0 spring equinox, 90 summer solstice, 270 winter solstice
    #[arg(long, default_value_t = 0, requires = "solar_ticks", value_parser = clap::value_parser!(u32).range(0..360))]
    solar_longitude: u32,
    /// Disable the display-only circular aperture filter; linear EXR is always unfiltered
    #[arg(long)]
    no_bloom: bool,
    /// Disable the independent camera-ray aerial perspective pass
    #[arg(long)]
    no_view_fog: bool,
    /// Preserve per-texel stained glass color and opacity, including pane borders
    #[arg(long)]
    no_seamless_glass: bool,
    /// Vertical field of view in degrees
    #[arg(long, default_value_t = 55.)]
    fov: f64,
    /// Use DLSS Ray Reconstruction in Performance mode for each 1 spp frame
    #[arg(long)]
    dlss_rr: bool,
    /// Start offset in blocks along the final camera's right axis
    #[arg(
        long,
        default_value_t = 0.,
        allow_hyphen_values = true,
        requires = "dlss_rr"
    )]
    strafe: f32,
    /// Starting yaw offset around world Y in degrees
    #[arg(
        long,
        default_value_t = 0.,
        allow_hyphen_values = true,
        requires = "dlss_rr"
    )]
    yaw: f32,
    /// Override progressive accumulation or frame-wise RR with a Sobol group (power of two, 0 aliases 1)
    #[arg(long)]
    sample_group: Option<u32>,
    #[arg(long, default_value_t = 0)]
    seed: u32,
    /// Static VCM (single wavelength by default with dispersion, no view fog)
    #[cfg(feature = "vcm")]
    #[arg(long, conflicts_with = "dlss_rr")]
    vcm: bool,
    /// Print per-frame GPU milliseconds for light tracing, index build and camera pass
    #[cfg(feature = "vcm")]
    #[arg(long, requires = "vcm")]
    vcm_profile: bool,
    /// Light paths per iteration (default: maximum supported)
    #[cfg(feature = "vcm")]
    #[arg(long, requires = "vcm")]
    vcm_photons: Option<u32>,
    /// Explicitly select the default single wavelength per iteration
    #[cfg(feature = "vcm")]
    #[arg(long, requires = "vcm")]
    vcm_single_wave: bool,
    /// Compare with four stratified wavelengths, sharing the total light path budget
    #[cfg(feature = "vcm")]
    #[arg(long, requires = "vcm", conflicts_with = "vcm_single_wave")]
    vcm_four_wave: bool,
    /// Select four wavelengths and trace camera layers in parallel, then reduce on GPU
    #[cfg(feature = "vcm")]
    #[arg(long, requires = "vcm", conflicts_with = "vcm_single_wave")]
    vcm_layered: bool,
    /// Isolate one VCM radiance term with its original MIS weight
    #[cfg(feature = "vcm")]
    #[arg(long, requires="vcm", conflicts_with_all=["vcm_stats","vcm_caustics"],value_parser = parse_vcm_term)]
    vcm_term: Option<prime_renderer::VcmTerm>,
    /// Use fixed glass and water IOR for offline PT or VCM comparisons
    #[arg(long, conflicts_with = "dlss_rr")]
    no_dispersion: bool,
    /// Write merge diagnostics instead of radiance (EXR R sun count, G lamp count, B hit fraction)
    #[cfg(feature = "vcm")]
    #[arg(long, requires = "vcm")]
    vcm_stats: bool,
    /// Isolate MIS-weighted merges following a nonempty all-delta light prefix, or their counts with --vcm-stats
    #[cfg(feature = "vcm")]
    #[arg(long, requires = "vcm")]
    vcm_caustics: bool,
    /// Sample solar illumination through smooth dielectric chains.
    #[arg(long, conflicts_with_all = ["dlss_rr"])]
    specular_chain: bool,
    /// Reuse scene and pipeline for a Cartesian product of exact spp counts and seeds.
    #[arg(long, value_delimiter=',', requires="batch_seeds", conflicts_with_all=["dlss_rr", "frames", "batch_ms"])]
    batch_spp: Vec<std::num::NonZeroU32>,
    /// Equal wall-clock accumulation budgets, excluding warmup and readback.
    #[arg(long, value_delimiter=',', requires="batch_seeds", conflicts_with_all=["batch_spp", "dlss_rr", "frames"])]
    batch_ms: Vec<std::num::NonZeroU64>,
    #[arg(long, value_delimiter = ',', requires = "batch")]
    batch_seeds: Vec<u32>,
    /// Untimed steady-load warmup before each batch; does not contribute to exported images.
    #[arg(long, default_value_t = 0, requires = "batch")]
    batch_warmup: u32,
    /// Path depth limit (PT 64 camera rays, RR 16, VCM 256 scattering events)
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=256))]
    bounces: Option<u32>,
    #[arg(long,default_value_t=SequenceOptions::default().roulette_start,value_parser=clap::value_parser!(u32).range(1..=256))]
    roulette_start: u32,
    /// Start primary rays in water for a submerged camera
    #[arg(long)]
    underwater: bool,
    /// Enable Vulkan validation
    #[arg(long)]
    validate: bool,
}

fn point(s: &str) -> std::result::Result<DVec3, String> {
    let xyz: Vec<f64> = s
        .split(',')
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()
        .map_err(|_| "expected X,Y,Z")?;
    let point = DVec3::from_array(xyz.try_into().map_err(|_| "expected three coordinates")?);
    if !point.is_finite() {
        return Err("coordinates must be finite".into());
    }
    Ok(point)
}

fn default_target(resources: &ExportResources) -> Result<DVec3> {
    // 在水平包围盒中心附近选一个实际存在的列，从该列最高的非空批次取景。
    let mut lo = [i32::MAX; 2];
    let mut hi = [i32::MIN; 2];
    for &([x, _, z], _) in &resources.sections {
        for (i, c) in [x, z].into_iter().enumerate() {
            lo[i] = lo[i].min(c);
            hi[i] = hi[i].max(c);
        }
    }
    let center = std::array::from_fn::<_, 2, _>(|i| (f64::from(lo[i]) + f64::from(hi[i])) * 0.5);
    let distance = |[x, _, z]: [i32; 3]| (f64::from(x) - center[0]).hypot(f64::from(z) - center[1]);
    let (coord, _) = resources
        .sections
        .iter()
        .min_by(|(a, _), (b, _)| distance(*a).total_cmp(&distance(*b)).then(b[1].cmp(&a[1])))
        .ok_or("empty terrain export")?;
    Ok(DVec3::from_array(coord.map(|c| f64::from(c) * 64. + 32.)))
}

fn main() -> Result<()> {
    let args = Args::parse();
    if !(0.0 < args.fov && args.fov < 179.) {
        return Err("field of view must be between 0 and 179 degrees".into());
    }
    let start = Instant::now();
    let sun = if let Some(ticks) = args.solar_ticks {
        let orbit =
            atmosphere::SolarOrbit::from_degrees(args.solar_latitude, args.solar_longitude)?;
        let angle = ((f64::from(ticks) - 6000.) * (std::f64::consts::TAU / 24000.)) as f32;
        let sun = orbit.direction(angle)?;
        eprintln!(
            "Solar orbit: latitude={} longitude={} ticks={ticks} direction={sun:?}",
            args.solar_latitude, args.solar_longitude
        );
        sun
    } else {
        args.sun.as_vec3().to_array()
    };
    let catalog = fs::read(args.cache.join("catalog.bin"))?;
    let export = ExportResources::load(&args.cache, &catalog)?;
    let mut terrain = Terrain::default();
    terrain.enable_pbr();
    terrain.apply(&catalog, &mut VirtualSection::default(), 0)?;
    let atlas = mers::material_resources(&export.presets)?;
    let target = match args.target {
        Some(p) => p,
        None => default_target(&export)?,
    };
    let eye = args.eye.unwrap_or(target + DVec3::new(-150., 140., 180.));
    let forward = (target - eye)
        .try_normalize()
        .ok_or("invalid view direction")?;
    let up_axis = if forward.y.abs() > 0.9999 {
        DVec3::NEG_Z
    } else {
        DVec3::Y
    };
    let right = forward.cross(up_axis).normalize();
    let up = right.cross(forward);
    let scale = (args.fov.to_radians() * 0.5).tan();
    let aspect = f64::from(args.width) / f64::from(args.height);
    let mut camera = [DVec3::ZERO, forward, right * (scale * aspect), up * scale]
        .map(|v| v.as_vec3().extend(0.).to_array());
    camera[0][3] = f32::from(args.underwater);
    let mut regions = Vec::new();
    terrain.prepare_workers()?;
    let mut packer = RectanglePacker::default();
    let mut quads = 0usize;
    for (coord, key) in export.sections {
        let origin = DVec3::from_array(coord.map(|c| f64::from(c) * 64.));
        let radius = f64::from(args.radius);
        if origin.x > target.x + radius
            || origin.x + 64. < target.x - radius
            || origin.z > target.z + radius
            || origin.z + 64. < target.z - radius
        {
            continue;
        }
        let path = section_path(&args.cache, coord);
        let section = VirtualSection::load(&path, &key)
            .map_err(|e| format!("{}: {e}; refresh the world export", path.display()))?;
        let (positions, attributes, _, emission) = section.pack_over(None, &terrain, &mut packer);
        if positions.is_empty() {
            continue;
        }
        quads += positions.len();
        regions.push(ReplayRegion {
            positions,
            attributes,
            emission,
            offset: (origin - eye).as_vec3().to_array(),
        });
    }
    if regions.is_empty() {
        return Err("no terrain in requested area".into());
    }
    eprintln!(
        "Loaded {} regions, {quads} quads in {:.3}s; eye={eye}, target={target}",
        regions.len(),
        start.elapsed().as_secs_f64()
    );
    let scene = ReplayScene {
        world_y: Some(eye.y as f32),
        sun,
        camera,
        extent: [args.width, args.height],
        atlas_size: atlas.block_size(),
        atlas: export.rgba,
        regions,
    };
    #[cfg(feature = "vcm")]
    let vcm = args.vcm;
    #[cfg(not(feature = "vcm"))]
    let vcm = false;
    let mut session = if !args.dlss_rr && !vcm && !args.no_dispersion {
        let mut sampling = prime_renderer::SamplingStrategies::default();
        if args.specular_chain {
            sampling = sampling.with_specular_chain();
        }
        OffscreenPt::dispersive(scene, &atlas, args.validate, sampling)?
    } else if args.specular_chain && !vcm {
        OffscreenPt::with_sampling(
            scene,
            &atlas,
            args.validate,
            prime_renderer::SamplingStrategies::default().with_specular_chain(),
        )?
    } else if args.dlss_rr {
        unsafe { OffscreenPt::new_rr(scene, &atlas, args.validate)? }
    } else {
        #[cfg(feature = "vcm")]
        if args.vcm {
            let mut session = OffscreenPt::new_vcm(
                scene,
                &atlas,
                args.validate,
                args.vcm_photons,
                prime_renderer::VcmDiagnostics {
                    counts: args.vcm_stats,
                    caustics: args.vcm_caustics,
                    layered: args.vcm_layered,
                    four_waves: args.vcm_four_wave,
                    term: args.vcm_term,
                    specular_chain: args.specular_chain,
                },
            )?;
            session.set_vcm_profile(args.vcm_profile)?;
            session.set_vcm_dispersion(!args.no_dispersion);
            session
        } else {
            OffscreenPt::new(scene, &atlas, args.validate)?
        }
        #[cfg(not(feature = "vcm"))]
        OffscreenPt::new(scene, &atlas, args.validate)?
    };
    session.set_circular_bloom(!args.no_bloom)?;
    session.set_view_fog(!args.no_view_fog);
    session.set_seamless_glass(!args.no_seamless_glass);
    let options = SequenceOptions {
        strafe_blocks: args.strafe,
        yaw_degrees: args.yaw,
        sample_group: args.sample_group,
        seed: args.seed,
        max_path_rays: args.bounces,
        roulette_start: args.roulette_start,
    };
    if !args.batch_spp.is_empty() || !args.batch_ms.is_empty() {
        if let Some(frames) = std::num::NonZeroU32::new(args.batch_warmup) {
            session.render_frames(options, frames)?;
        }
        for ms in &args.batch_ms {
            for &seed in &args.batch_seeds {
                let stats = session.render(
                    SequenceOptions { seed, ..options },
                    Duration::from_millis(ms.get()),
                )?;
                fs::create_dir_all(&args.output)?;
                let output = args.output.join(format!("ms{ms}-{seed}.exr"));
                session.save(&output)?;
                println!(
                    "budget_result,{seed},{ms},{},{:.6},{}",
                    stats.samples,
                    stats.elapsed.as_secs_f64() * 1000.,
                    output.display()
                );
            }
        }
        fs::create_dir_all(&args.output)?;
        for frames in args.batch_spp {
            for &seed in &args.batch_seeds {
                let stats = session.render_frames(SequenceOptions { seed, ..options }, frames)?;
                let output = args.output.join(format!("{frames}-{seed}.exr"));
                session.save(&output)?;
                println!(
                    "batch_result,{seed},{frames},{:.6},{}",
                    stats.elapsed.as_secs_f64() * 1000.,
                    output.display()
                );
            }
        }
        session.close()?;
        return Ok(());
    }
    let stats = match args.frames {
        Some(frames) => session.render_frames(options, frames)?,
        None => session.render(options, Duration::from_millis(args.ms))?,
    };
    session.save(&args.output)?;
    session.close()?;
    let limit = match args.frames {
        Some(n) => format!("{n} frames"),
        None => format!("{} ms budget", args.ms),
    };
    println!(
        "{}x{}  {} spp  {:.2} ms accumulation ({limit})  {:.3}s total  {}",
        args.width,
        args.height,
        stats.samples,
        stats.elapsed.as_secs_f64() * 1000.,
        start.elapsed().as_secs_f64(),
        args.output.display()
    );
    Ok(())
}
