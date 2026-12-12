"""在水晶及普通存档机位上比较 PT 的太阳镜面链开关，使用线性 HDR 和独立种子参考。"""
import argparse
import csv
from pathlib import Path
import subprocess

import numpy as np

from bench_vcm_crystals import VIEWS as CRYSTALS
from bench_vcm_probes import ROOT, SEEDS, VIEWS, Y, metrics, read


def scene(cache, view):
    if view in CRYSTALS:
        eye, target, sun = CRYSTALS[view]
        return [cache / "采葛LLYSH终", "--eye", eye, "--target", target, "--sun", sun,
                "--radius", 168, "--fov", 48]
    prefix, eye, target, radius, fov = VIEWS[view]
    worlds = list(cache.glob(prefix + "*"))
    if len(worlds) != 1:
        raise ValueError(f"Expected one export for {prefix}, found {worlds}")
    return [worlds[0], "--eye", eye, "--target", target, "--radius", radius, "--fov", fov]


def render(args, view, name, chain, timed, seeds, budget):
    folder = args.output / view / name
    folder.mkdir(parents=True, exist_ok=True)
    cmd = [args.exe, *scene(args.cache, view), "--width", 640, "--height", 360,
           "--no-bloom", "--no-view-fog", "--batch-seeds", ",".join(map(str, seeds)),
           "--batch-warmup", 8, "--batch-ms" if timed else "--batch-spp", budget,
           "--output", folder]
    if chain:
        cmd.append("--specular-chain")
    command = list(map(str, cmd))
    with (folder / "run.log").open("w", encoding="utf8") as log:
        print(subprocess.list2cmdline(command), file=log, flush=True)
        subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)
    rows = [line.split(",") for line in (folder / "run.log").read_text("utf8").splitlines()
            if line.startswith(("batch_result,", "budget_result,"))]
    if [int(row[1]) for row in rows] != list(seeds):
        raise ValueError(f"Incomplete run in {folder}")
    prefix = f"ms{budget}" if timed else str(budget)
    return [(int(row[-3]), float(row[-2]), read(folder / f"{prefix}-{seed}.exr"))
            for seed, row in zip(seeds, rows)]


def compare(args, view):
    # 参考和待测图使用不同扰乱种子。参考本身用镜面链，不能单靠 RMSE 验证无偏性。
    reference = render(args, view, "reference", True, False, (775139, 161423), args.ref_spp)
    ref = np.mean([rgb for _, _, rgb in reference], axis=0)
    for timed, budget in [(False, args.spp), (True, args.ms)]:
        for chain in (False, True):
            name = ("chain" if chain else "pt") + ("-time" if timed else "-spp")
            runs = render(args, view, name, chain, timed, SEEDS, budget)
            # 不同种子的像素间方差先在各像素上估计，再整图平均，避免把几何对比度当成噪声。
            y = np.stack([rgb @ Y for _, _, rgb in runs])
            sd = np.sqrt(y.var(axis=0, ddof=1).mean())
            print(view, name, f"rms_sd={sd:.6g}, peak={y.max():.6g}", flush=True)
            for seed, (spp, ms, rgb) in zip(SEEDS, runs):
                yield dict(view=view, mode=name, seed=seed, spp=spp, ms=ms, ms_frame=ms/spp,
                           rms_sd=sd, peak_y=(rgb @ Y).max(), **metrics(ref, rgb))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=ROOT / "target/release/app.exe")
    parser.add_argument("--cache", type=Path, default=ROOT / "output/virtual-sections")
    parser.add_argument("--output", type=Path, default=ROOT / "output/specular-chain")
    parser.add_argument("--views", nargs="+", choices=[*CRYSTALS, *VIEWS], default=list(CRYSTALS))
    parser.add_argument("--spp", type=int, default=64)
    parser.add_argument("--ms", type=int, default=1000)
    parser.add_argument("--ref-spp", type=int, default=1024)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    with (args.output / "results.csv").open("w", newline="", encoding="utf8") as f:
        writer = None
        for view in args.views:
            for row in compare(args, view):
                if writer is None:
                    writer = csv.DictWriter(f, fieldnames=row.keys())
                    writer.writeheader()
                writer.writerow(row)
                f.flush()


if __name__ == "__main__":
    main()
