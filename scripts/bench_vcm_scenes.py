"""对导出的地形做 VCM 合并统计、固定轮数和等时误差回放。"""
import argparse
import csv
from pathlib import Path
import subprocess

import numpy as np
import OpenEXR

ROOT = Path(__file__).resolve().parents[1]
VIEWS = {
    "street": ("GNLXC", "120,33,412", "211,42,349", 230, 66),
    "interior": ("GNLXC", "746.5,63.65,582.5", "754.5,63.4,568.5", 220, 72),
    "cavern": ("采葛", "1621.678,64.957,1899.560", "1620.845,64.780,1899.036", 256, 70),
    "lava": ("采葛", "1508,362,501", "1542,205,426", 380, 56),
}
SEEDS = (39133, 981241, 8771)
Y = np.array([0.2126, 0.7152, 0.0722])


def render(args, view, directory):
    """复用会话做多种子测试。诊断与参考单独运行，不计入预算。"""
    world, eye, target, radius, fov = VIEWS[view]
    matches = sorted(args.cache.glob(world + "*"))
    if len(matches) != 1:
        raise ValueError(f"Expected one export for {world}, found {matches}")
    common = [args.exe, matches[0], "--vcm", "--vcm-photons", args.paths,
              "--width", 640, "--height", 360, "--eye", eye, "--target", target,
              "--radius", radius, "--fov", fov, "--no-bloom", "--no-view-fog"]
    for mode in ("stats", "spp", "ms", "ref"):
        folder = directory / mode
        folder.mkdir(parents=True, exist_ok=True)
        cmd = common + ["--output", folder / "stats.exr" if mode == "stats" else folder]
        if mode == "stats":
            cmd += ["--vcm-stats", "--frames", 16]
        else:
            seeds = "138265,138266" if mode == "ref" else ",".join(map(str, SEEDS))
            cmd += ["--batch-seeds", seeds]
            cmd += ["--batch-ms", 2000] if mode == "ms" else ["--batch-spp", 512 if mode == "ref" else 64]
        command = list(map(str, cmd))
        print(view, mode, flush=True)
        with (folder / "run.log").open("w", encoding="utf8") as log:
            print(subprocess.list2cmdline(command), file=log, flush=True)
            subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)


def read(path):
    """读取未曝光的线性 RGB 或诊断计数。"""
    with OpenEXR.File(str(path)) as file:
        rgb = file.channels()["RGB"].pixels.astype(np.float64)
    if not np.all(np.isfinite(rgb)):
        raise ValueError(f"Non-finite values in {path}")
    return rgb


def rmse(error):
    return np.sqrt(np.mean(np.square(error)))


def metrics(ref, rgb):
    """与引擎统一的整图线性、对数和低频误差。"""
    y = ref @ Y
    scale = y.mean()
    if not scale > 0:
        raise ValueError("Empty or nonpositive reference")
    # 与 render_analysis 保持相同的径向频率门限，去掉直流项。
    # 整数比较恰落在频带边界上的频点，避免浮点舍入丢掉四个对称频点。
    h, w = y.shape
    iy, ix = np.arange(h, dtype=np.int64)[:, None], np.arange(w, dtype=np.int64)[None, :]
    low = (32 * np.minimum(ix, w - ix) * h)**2 + (32 * np.minimum(iy, h - iy) * w)**2 <= (w * h)**2
    low[0, 0] = False
    err = rgb @ Y - y
    log_err = np.log1p(np.maximum(rgb @ Y, 0) / scale) - np.log1p(np.maximum(y, 0) / scale)
    low_power = np.sum(np.abs(np.fft.fft2(err)[low])**2) / err.size**2
    return dict(rgb_rmse=rmse(rgb - ref), y_rmse=rmse(err), log_y_rmse=rmse(log_err),
                y_low_power=low_power, y_bias=err.mean(), ref_y=scale)


def analyze(view, directory):
    """每个种子独立计算，参考图平均两个独立的 512 spp 批次。"""
    ref = (read(directory / "ref/512-138265.exr") + read(directory / "ref/512-138266.exr")) / 2
    ref = ref.astype("f")
    OpenEXR.File({}, {"RGB": ref}).write(str(directory / "ref.exr"))
    ref = ref.astype(np.float64)
    sun, lamp, hit = read(directory / "stats/stats.exr").mean(axis=(0, 1))
    for mode in ("spp", "ms"):
        folder = directory / mode
        lines = (folder / "run.log").read_text("utf8").splitlines()
        samples = [s.split(",") for s in lines if s.startswith(("batch_result,", "budget_result,"))]
        if [int(s[1]) for s in samples] != list(SEEDS):
            raise ValueError(f"Incomplete batch in {folder}")
        for data in samples:
            seed, spp, ms = int(data[1]), int(data[-3]), float(data[-2])
            prefix = "64" if mode == "spp" else "ms2000"
            rgb = read(folder / f"{prefix}-{seed}.exr")
            yield dict(view=view, mode=mode, seed=seed, spp=spp, ms=ms,
                       ms_frame=ms / spp, sun_merges=sun, lamp_merges=lamp, hit=hit,
                       **metrics(ref, rgb))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=ROOT / "target/release/app.exe")
    parser.add_argument("--cache", type=Path, default=ROOT / "output/virtual-sections")
    parser.add_argument("--out", type=Path, default=ROOT / "output/vcm-scenes")
    parser.add_argument("--views", nargs="+", choices=VIEWS, default=list(VIEWS))
    parser.add_argument("--paths", type=int, default=524288)
    parser.add_argument("--analyze-only", action="store_true")
    args = parser.parse_args()
    rows = []
    for view in args.views:
        folder = args.out / view
        if not args.analyze_only:
            render(args, view, folder)
        rows.extend(analyze(view, folder))
    with (args.out / "results.csv").open("w", newline="", encoding="utf8") as file:
        writer = csv.DictWriter(file, fieldnames=rows[0].keys())
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
