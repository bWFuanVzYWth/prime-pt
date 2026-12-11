"""在采葛的三个水晶群机位上对照发射引导。先测完整图，再按相同种子和帧数重放焦散层。"""
import argparse
import csv
from pathlib import Path
import subprocess

import numpy as np
import OpenEXR

from bench_vcm_probes import ROOT, SEEDS, Y, metrics, read


# 机位、目标、指向太阳的向量。所有机位采用相同 FOV 和载入范围。
VIEWS = {
    "01": ("1307.5,-4.23,1279.15", "1307.5,-9.75,1281.5", "-0.45,0.8,0.35"),
    "20": ("1504.54,-3.23,1047.32", "1502.5,-8.75,1048.5", "-0.22,1,-0.24"),
    "02": ("1709,-2.75,846.9", "1704.5,-5.75,849.5", "-0.45,0.8,0.35"),
}


def prefix(view, probes):
    return f"case{view}-{probes}-"


def samples(folder, tag, timed):
    group = "ms" if timed else "full64"
    lines = (folder / f"{tag}{group}.log").read_text("utf8").splitlines()
    batch = [line.split(",") for line in lines if line.startswith(("batch_result,", "budget_result,"))]
    if [int(s[1]) for s in batch] != list(SEEDS):
        raise ValueError(f"Incomplete batch for {tag}{group}")
    for row in batch:
        yield int(row[1]), int(row[-3]), float(row[-2])


def render(args, view):
    eye, target, sun = VIEWS[view]
    common = [args.exe, args.cache, "--vcm", "--eye", eye, "--target", target, "--sun", sun,
              "--radius", 168, "--fov", 48, "--width", 640, "--height", 360,
              "--vcm-photons", 524288, "--no-bloom", "--no-view-fog"]

    def run(probes, name, options, *, layer=False, batch=False, png=False):
        key = prefix(view, probes) + name
        suffix = "" if batch else ".png" if png else ".exr"
        cmd = common + ["--vcm-probes", probes] + options
        if layer:
            cmd.append("--vcm-caustics")
        cmd.extend(["--output", args.out / (key + suffix)])
        command = list(map(str, cmd))
        print(key, flush=True)
        with (args.out / (key + ".log")).open("w", encoding="utf8") as log:
            print(subprocess.list2cmdline(command), file=log, flush=True)
            subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)

    seeds = ["--batch-seeds", ",".join(map(str, SEEDS))]
    for mode in ("stats", "spp", "ms", "ref", "replay"):
        for n in (0, args.probes):
            if mode == "stats":
                run(n, "stats", ["--vcm-stats", "--frames", 16, "--seed", SEEDS[0]], layer=True)
            elif mode == "spp":
                for layer in (False, True):
                    run(n, "vm64" if layer else "full64", ["--batch-spp", 64] + seeds,
                        layer=layer, batch=True)
            elif mode == "ms":
                run(n, "ms", ["--batch-ms", 2000] + seeds, batch=True)
            elif mode == "ref":
                for layer in (False, True):
                    run(n, "vmref" if layer else "fullref",
                        ["--frames", 512, "--seed", 138265 + int(n != 0)], layer=layer)
            else:
                for seed, count, _ in samples(args.out, prefix(view, n), True):
                    run(n, f"vmms-{seed}", ["--frames", count, "--seed", seed], layer=True)
    run(args.probes, "preview", ["--frames", 1024, "--seed", 138266], png=True)
    for n in (0, args.probes):
        run(n, "caustic", ["--frames", 512, "--seed", 138266], layer=True, png=True)


def image_metrics(reference, image):
    # 同时报告误差最大的 0.1% 像素对总平方误差的贡献，以识别极亮离群点。
    energy = np.sum((image - reference)**2, axis=2).ravel()
    count = int(np.ceil(energy.size * .001))
    head = np.partition(energy, -count)[-count:]
    total = energy.sum()
    return dict(**metrics(reference, image), mean_y=(image @ Y).mean(),
                top_0_1_pct_mse_share=head.sum() / total if total else 0.)


def analyze(folder, view, probes):
    """合并层沿用 VCM 的通量和 MIS 权重。不同提议可改变策略间的贡献分摊。"""
    budgets = (0, probes)
    refs = {}
    for layer in ("full", "vm"):
        ref = np.mean([read(folder / f"{prefix(view, n)}{layer}ref.exr") for n in budgets], axis=0)
        ref = ref.astype("f")
        OpenEXR.File({}, {"RGB": ref}).write(str(folder / f"case{view}-{layer}-ref.exr"))
        refs[layer] = ref.astype(np.float64)
    fraction = (refs["vm"] @ Y).mean() / (refs["full"] @ Y).mean()
    for n in budgets:
        tag = prefix(view, n)
        sun, lamps, hit = read(folder / f"{tag}stats.exr").mean(axis=(0, 1))
        for timed in (False, True):
            for layer in ("full", "vm"):
                # 直接测三个种子之间的波动，排除有限参考图噪声的影响。
                images = []
                records = []
                for seed, count, ms in samples(folder, tag, timed):
                    if timed:
                        name = f"ms/ms2000-{seed}" if layer == "full" else f"vmms-{seed}"
                    else:
                        name = f"{layer}64/64-{seed}"
                    image = read(folder / f"{tag}{name}.exr")
                    images.append(image)
                    records.append(dict(
                        view=view, mode="ms" if timed else "spp", probes=n, seed=seed,
                        layer=layer, spp=count, full_ms=ms, ms_frame=ms/count,
                        caustic_fraction=fraction, sun_merges=sun, lamp_merges=lamps, hit=hit,
                        **image_metrics(refs[layer], image)))
                noise = np.sqrt(np.mean(np.var(images, axis=0, ddof=1)))
                for record in records:
                    yield dict(**record, rgb_noise=noise)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=ROOT / "target/release/app.exe")
    parser.add_argument("--cache", type=Path, default=ROOT / "output/virtual-sections/采葛LLYSH终")
    parser.add_argument("--out", type=Path, default=ROOT / "output/crystal-vcm")
    parser.add_argument("--views", nargs="+", choices=VIEWS, default=list(VIEWS))
    parser.add_argument("--probes", type=int, default=16384)
    parser.add_argument("--analyze-only", action="store_true")
    args = parser.parse_args()
    if not 0 < args.probes <= 524288 or args.probes % 16:
        parser.error("Expected a positive multiple of 16 probes within the light path budget")
    args.out.mkdir(parents=True, exist_ok=True)
    rows = []
    for view in args.views:
        if not args.analyze_only:
            render(args, view)
        rows.extend(analyze(args.out, view, args.probes))
    with (args.out / "results.csv").open("w", newline="", encoding="utf8") as file:
        writer = csv.DictWriter(file, fieldnames=rows[0].keys())
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
