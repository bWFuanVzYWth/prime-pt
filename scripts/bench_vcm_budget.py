"""逐波长与四层 VCM 的等时、等工作量对照。"""
import argparse
import subprocess
from pathlib import Path

import numpy as np

from bench_vcm_probes import ROOT, Y, read, rmse
from bench_vcm_spectral import SEEDS, VIEWS

# 每档只改变总光路数和光谱组织。实景档额外恢复游戏的探测数规则。
CASES = {
    "budget": "q19 m17 m19 q17 q15 m15 m13 q13 q21 m21 q23 m23",
    "matched": "q19 m17",
    "real": "q19 q23 q21 q17",
    "one4k": "m21 m23 m19 m22 m17 m20 m13",
}


def render(args, view, size, paths, folder, options):
    if args.analyze_only:
        return
    world, eye, target, radius, fov, *sun = VIEWS[view]
    w, h = size
    cmd = [args.exe, args.cache / world, "--eye", eye, "--target", target, "--radius", radius,
           "--fov", fov, *sun, "--width", w, "--height", h, "--no-bloom", "--no-view-fog",
           "--vcm", "--vcm-photons", paths, "--specular-chain", *options, "--output", folder]
    folder.mkdir(parents=True, exist_ok=True)
    with (folder / "log").open("w", encoding="utf8") as log:
        command = list(map(str, cmd))
        print(subprocess.list2cmdline(command), file=log, flush=True)
        subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)


def reference_4k(args, view):
    # 参考图使用独立种子和两种光路预算，保留全部高亮样本。
    ref = None
    for power, seed in [(20, 23456), (22, 78901)]:
        folder = args.out / f"{view}-one4k-ref{power}"
        render(args, view, (3840, 2160), 1 << power, folder,
               ["--vcm-single-wave", "--batch-spp", 512, "--batch-seeds", seed])
        image = read(folder / f"512-{seed}.exr")
        ref = image if ref is None else (ref + image) * 0.5
    return ref


def sample(args, view, case, variant, ref):
    waves = 1 if variant.startswith("m") else 4
    paths = 1 << int(variant[1:])
    folder = args.out / f"{view}-{case}-{variant}"
    size = {"real": (854, 480), "one4k": (3840, 2160)}.get(case, (320, 180))
    seeds = SEEDS if case in ("matched", "one4k") else SEEDS[:3]
    warmup = 4 if case == "one4k" else 12
    cmd = ["--vcm-profile", "--batch-warmup", warmup, "--batch-seeds", ",".join(map(str, seeds))]
    if variant.startswith("q"):
        cmd.append("--vcm-layered")
    elif variant.startswith("s"):
        cmd.append("--vcm-four-wave")
    elif case != "one4k":
        cmd.append("--vcm-single-wave")
    if case in ("budget", "matched"):
        cmd += ["--vcm-probes", 2048]
    if case == "matched":
        cmd += ["--batch-spp", 256 // waves]
    else:
        cmd += ["--batch-ms", {"real": 1800, "one4k": 4000}.get(case, 1500)]
    render(args, view, size, paths, folder, cmd)
    log = (folder / "log").read_text("utf8").splitlines()
    gpu = np.array([line.split()[1:4] for line in log if line.startswith("vcm_gpu_ms ")], float)[warmup:]
    results = [line.split(",") for line in log if line.startswith(("batch_result,", "budget_result,"))]
    if tuple(int(t[1]) for t in results) != seeds:
        raise ValueError(f"Incomplete run in {folder}")
    if case == "matched":
        frames = 256 // waves
        ms = np.mean([float(t[3]) for t in results])
        prefix = str(frames)
    else:
        frames = np.mean([int(t[3]) for t in results])
        ms = np.mean([float(t[4]) for t in results])
        prefix = "ms" + results[0][2]
    if len(gpu) != round(len(seeds) * frames):
        raise ValueError(f"Unexpected frame count in {folder}")
    images = np.stack([read(folder / f"{prefix}-{s}.exr") for s in seeds])
    y = images @ Y
    chroma = images - y[..., None]
    values = [frames, ms, *np.percentile(gpu.sum(axis=1), [50, 95]),
              rmse(chroma.std(0, ddof=1)), rmse(y.std(0, ddof=1))]
    if case in ("budget", "matched") and args.reference:
        ref = np.mean([read(args.reference / f"{view}-{tag}" / f"{n}-{seed}.exr")
                       for tag, n, pair in [("old-ref", 2048, (23456, 78901)),
                                            ("ref4", 1024, (11137, 77421))]
                       for seed in pair], axis=0)
    if ref is not None:
        ry = ref @ Y
        log_y = np.log1p(np.maximum(y, 0) / ry.mean())
        log_ref = np.log1p(np.maximum(ry, 0) / ry.mean())
        values += [rmse(images - ref), rmse(y - ry), rmse(log_y - log_ref)]
    else:
        values += [np.nan] * 3
    if case in ("real", "one4k") and view == "fiber":
        # 固定 EXR 裁剪区域，排除画面两旁的亮灯。
        crop = (images[:, 720:1202, 1322:2280] if case == "one4k"
                else images[:, 160:267, 294:507])
        cy = crop @ Y
        values += [rmse((crop - cy[..., None]).std(0, ddof=1)), rmse(cy.std(0, ddof=1))]
    else:
        values += [np.nan, np.nan]
    print(view, case, variant[0], waves, paths, *(f"{x:.7g}" for x in values), sep=",", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=ROOT / "target/release/app.exe")
    parser.add_argument("--cache", type=Path, default=ROOT / "output/virtual-sections")
    parser.add_argument("--out", type=Path, default=ROOT / "output/vcm-budget")
    parser.add_argument("--reference", type=Path, help="Reference directory from bench_vcm_spectral.py")
    parser.add_argument("--views", nargs="+", choices=VIEWS, default=["fiber", "street"])
    parser.add_argument("--cases", nargs="+", choices=CASES, default=["budget", "matched", "real"])
    parser.add_argument("--analyze-only", action="store_true")
    args = parser.parse_args()
    print("scene,case,mode,waves,paths,frames,ms,gpu_p50,gpu_p95,chroma_std,y_std,rgb_rmse,y_rmse,log_y_rmse,crop_chroma_std,crop_y_std")
    for case in args.cases:
        for view in args.views:
            variants = CASES[case].split()
            if case == "real" and view == "fiber":
                variants += ["s23", "s21", "s19", "s17"]
            ref = reference_4k(args, view) if case == "one4k" else None
            if case == "one4k" and view == "street":
                variants.reverse()
            for variant in variants:
                sample(args, view, case, variant, ref)
