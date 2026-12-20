"""用固定总光路数做 VCM 四波长、日盘链 2×2 等时对照。"""
import argparse
import subprocess
from pathlib import Path

import numpy as np

from bench_vcm_scenes import ROOT, Y, read, rmse

VIEWS = {
    "fiber": ("vcm-room", "23.375,82.85616,56.631", "23.3751,72.85616,56.631", 100, 70,
              "--sun", "0,-1,0"),
    "street": ("GNLXC_main_v1.0.1", "120,33,412", "211,42,349", 230, 66),
    "sun": ("光影测试", "7.891,15.663,-28.889", "3.15,12.4,-20.73", 70, 60,
            "--solar-ticks", "3000"),
}
MODES = {"mono": ["--vcm-single-wave"], "four": ["--vcm-four-wave"],
         "both": ["--vcm-four-wave", "--specular-chain"],
         "mc": ["--vcm-single-wave", "--specular-chain"]}
SEEDS = (101, 202, 303, 404)


def render(args, view):
    world, eye, target, radius, fov, *sun = VIEWS[view]
    base = [args.exe, args.cache / world, "--eye", eye, "--target", target, "--radius", radius,
            "--fov", fov, *sun, "--width", 320, "--height", 180, "--no-bloom", "--no-view-fog",
            "--vcm", "--vcm-photons", args.paths]

    def batch(folder, mode, options):
        directory = args.out / (view + "-" + folder)
        directory.mkdir(parents=True, exist_ok=True)
        command = list(map(str, [*base, *MODES[mode], *options, "--output", directory]))
        with (directory / "log").open("w", encoding="utf8") as log:
            print(subprocess.list2cmdline(command), file=log, flush=True)
            subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)

    for name, mode, samples, seeds in [("old-ref", "mono", 2048, "23456,78901"),
                                       ("ref4", "both", 1024, "11137,77421")]:
        batch(name, mode, ["--batch-spp", samples, "--batch-seeds", seeds])
    for i in range(2):
        modes = list(MODES)
        if view == "fiber":
            modes.remove("mc")  # 夜景没有太阳
        for mode in modes[::1 if i == 0 else -1]:
            seeds = ",".join(map(str, SEEDS[2*i:2*i+2]))
            batch(mode + str(i), mode, ["--batch-ms", args.ms, "--batch-seeds", seeds,
                                        "--batch-warmup", 24])


def report(args, view):
    def folder(name):
        return args.out / (view + "-" + name)

    # 单波长和四波长参考各占一半，避免用某一种策略单独定义目标。
    ref = np.mean([read(folder(tag) / f"{n}-{s}.exr")
                   for tag, n, seeds in [("old-ref", 2048, (23456, 78901)),
                                         ("ref4", 1024, (11137, 77421))]
                   for s in seeds], axis=0)
    y = ref @ Y
    for mode in MODES:
        if mode == "mc" and view == "fiber":
            continue
        dirs = [folder(mode + str(i // 2)) for i in range(len(SEEDS))]
        images = np.stack([read(d / f"ms{args.ms}-{s}.exr") for d, s in zip(dirs, SEEDS)])
        timings = [line.split(",") for d in dirs[::2] for line in (d / "log").read_text("utf8").splitlines()
                   if line.startswith("budget_result,")]
        if tuple(int(t[1]) for t in timings) != SEEDS:
            raise ValueError(f"Missing batch for {view} {mode}")
        iterations = np.mean([int(t[3]) for t in timings])
        ms = np.mean([float(t[4]) for t in timings])
        delta = images - ref
        chroma = images - (images @ Y)[..., None]
        log_y = np.log1p(np.maximum(images @ Y, 0) / y.mean())
        log_ref = np.log1p(np.maximum(y, 0) / y.mean())
        values = (iterations, ms, rmse(delta), rmse(delta @ Y), rmse(chroma.std(0, ddof=1)),
                  rmse(log_y - log_ref), rmse(delta[:, y < 4]), np.mean(delta @ Y) / y.mean())
        print(view, mode, *(f"{x:.7g}" for x in values), sep=",", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=ROOT / "target/release/app.exe")
    parser.add_argument("--cache", type=Path, default=ROOT / "output/virtual-sections")
    parser.add_argument("--out", type=Path, default=ROOT / "output/vcm-spectral")
    parser.add_argument("--views", nargs="+", choices=VIEWS, default=list(VIEWS))
    parser.add_argument("--paths", type=int, default=524288)
    parser.add_argument("--ms", type=int, default=2000)
    parser.add_argument("--analyze-only", action="store_true")
    args = parser.parse_args()
    print("view,mode,iterations,ms,rgb_rmse,y_rmse,chroma_std,log_y_rmse,rgb_ref_y_lt_4,y_bias")
    for view in args.views:
        if not args.analyze_only:
            render(args, view)
        report(args, view)
