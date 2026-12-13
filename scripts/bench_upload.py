"""运行隔离的 Minecraft 上传回归，保留逐帧观测与可比较的汇总。"""
import argparse
import csv
import json
import math
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]


def percentiles(values):
    ordered = sorted(values)
    return {name: ordered[math.ceil(len(ordered) * p) - 1]
            for name, p in (("p50", .5), ("p95", .95), ("p99", .99), ("max", 1))}


def distribution(nanoseconds):
    return {name: ns / 1e6 for name, ns in percentiles(nanoseconds).items()}


def native_distributions(messages, verify, frames):
    def samples(marker, width):
        rows = [list(map(int, row.split())) for row in re.findall(marker + r" ([0-9 ]+)", messages)]
        if not rows or any(len(row) != width for row in rows):
            raise RuntimeError(f"missing or malformed {marker} samples")
        return rows

    def summarize(rows, names, start=0):
        return {name: distribution([row[i] for row in rows]) for i, name in enumerate(names, start)}

    slots = samples("prime_slot", 6)
    if len(slots) != 4096:
        raise RuntimeError(f"incomplete native slot timings: {len(slots)}")
    names = ("grid", "tint_layers", "biome_colors", "emit_mesh", "index_cells")
    pos = 0
    for frame in frames:
        end = pos + frame["sampled_slots"]
        if end > pos:
            frame["slot_peak_ns"] = {name: max(row[i] for row in slots[pos:end])
                                     for i, name in enumerate(names, 1)}
        pos = end
    if pos != len(slots):
        raise RuntimeError("slot samples do not match frames")
    bands = summarize(samples("prime_band", 3), ("collect", "sort", "decompose_emit"))
    kernels = {}
    template_cells = {}
    if verify:
        rows = samples("prime_kernel", 7)
        templates = dict(samples("prime_template", 2))
        cases = {0: "air_min", 21: "stone_swamp", 63: "mixed_radius7",
                 32: "global_max", 5: "global_radius0"}
        for slot, case in cases.items():
            selected = [row for row in rows if row[0] == slot]
            if slot not in templates or len(selected) != 31 or any(row[-1] != 20000 for row in selected):
                raise RuntimeError(f"incomplete kernel benchmark: {case}")
            template_cells[case] = templates[slot]
            kernels[case] = summarize(selected, ("parse", "grid", "tint_layers", "biome_colors",
                                                  "face_masks_20000"), 1)
    return summarize(slots, names, 1), bands, kernels, template_cells


def run(args):
    game = ROOT / "build/upload-bench-runs" / uuid4().hex
    game.mkdir(parents=True)
    try:
        host = game / "saves/host"
        for name in ("level.dat", "data/minecraft/world_gen_settings.dat"):
            dest = host / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(args.world / name, dest)
        if (args.world / "datapacks").is_dir():
            shutil.copytree(args.world / "datapacks", host / "datapacks")
        (game / "config").mkdir()
        # 固定上传基准的 1 spp 原生 PT 工作量，避免游戏首选项改变历史对比。
        settings = {"path_tracing": "on", "dlss_rr": "off", "primary_split": "off",
                    "specular_chain": "off", "mesh_budget": args.mesh_budget}
        (game / "config/prime-pt.properties").write_text(
            "".join(f"{key}={value}\n" for key, value in settings.items()), encoding="ascii")
        (game / "options.txt").write_text(
            'preferredGraphicsBackend:"vulkan"\nrenderDistance:8\nsimulationDistance:5\n'
            'maxFps:260\nenableVsync:false\npauseOnLostFocus:false\nonboardAccessibility:false\n'
            'overrideWidth:854\noverrideHeight:480\n', encoding="ascii")
        gradle = ROOT / ("gradlew.bat" if os.name == "nt" else "gradlew")
        cmd = [str(gradle), "--console=plain", "runClient",
               f"-PuploadBenchDir={game}", f"-PbenchSeed={args.seed}"]
        if args.scene == "mixed":
            cmd.append("-PbenchMixed=true")
        if args.verify_capture:
            cmd.append("-PverifyCapture=true")
        log = game / "launch.log"
        with log.open("wb") as stream:
            process = subprocess.run(cmd, cwd=ROOT, stdout=stream, stderr=subprocess.STDOUT)
        messages = log.read_text(encoding="utf8", errors="replace")
        if (process.returncode or not (game / "upload.tsv").is_file() or
                (args.verify_capture and "Verified raw capture cases=5" not in messages)):
            errors = [s for s in messages.splitlines() if re.search(r'Exception|ERROR|Caused by|mismatch|prime_pt:', s)]
            raise RuntimeError("\n".join(errors[-25:] + messages.splitlines()[-20:]))
        lines = (game / "upload.tsv").read_text().splitlines()
        info = {k: int(v) for k, v in next(csv.DictReader(lines[:2], delimiter="\t")).items()}
        frames = [{k: int(v) for k, v in row.items()}
                  for row in csv.DictReader(lines[2:], delimiter="\t")]
        if not frames or frames[-1]["visible"] != 64 or info["visible"] != 64 or info["seed"] != args.seed:
            raise RuntimeError("incomplete upload benchmark")
        if frames[0]["visible"] or frames[0]["sampled_slots"] or frames[0]["host_upload_ns"]:
            raise RuntimeError("terrain result was consumed in its issuing frame")
        gpu = re.search(r"Using graphics device: (.*)", messages)
        scene = re.search(r"Prepared REALTIME_PT scene \((.*?)\)", messages)
        binary = re.search(r"prime_bench_native ([0-9a-f]{64})", messages)
        expected = rf"primary_split=off specular_chain=off mesh_budget={args.mesh_budget}\b"
        if not scene or not re.search(expected, messages):
            raise RuntimeError("upload benchmark requires native PT with primary_split and specular_chain off at the requested mesh budget")
        if not binary:
            raise RuntimeError("missing benchmark DLL fingerprint")
        slots, bands, kernels, template_cells = native_distributions(messages, args.verify_capture, frames)
        for frame in frames:
            frame["outside_native_ns"] = frame["gap_ns"] - frame["capture_ns"] - frame["native_frame_ns"]
            frame["native_other_ns"] = frame["native_frame_ns"] - frame["batch_ns"]
        core_equivalents = sum(f["cpu_ns"] for f in frames) / sum(f["gap_ns"] for f in frames)
        fixture = {"stones": info["stones"]} if args.scene == "stone" else {"scene": "mixed", "occupied": info["stones"]}
        return {
            "workload": {"version": 2, "seed": args.seed, "blocks": 256**3, **fixture,
                         "sections": 64, "mode": "realtime", **settings,
                         "gpu": gpu[1].strip() if gpu else None, "features": scene[1],
                         "cpu": platform.processor(), "host": args.world.name},
            "total_ms": info["total_ns"] / 1e6, "sections_per_second": 64e9 / info["total_ns"],
            "final_fence_ms": info["drain_ns"] / 1e6,
            "interval_ms": distribution([f["gap_ns"] for f in frames]),
            "host_upload_ms": distribution([f["host_upload_ns"] for f in frames]),
            "slot_stages_ms": slots, "band_stages_ms": bands, "kernel_bench_ms": kernels,
            "process_cpu": {"core_equivalents": core_equivalents, "logical_cpus": info["logical_cpus"],
                            "frame_core_equivalents": percentiles(f["cpu_ns"] / f["gap_ns"] for f in frames),
                            "percent": 100 * core_equivalents / info["logical_cpus"]},
            "kernel_template_cells": template_cells,
            "capture_verified": args.verify_capture, "native_sha256": binary[1],
            "first_capture_ms": frames[0]["capture_ns"] / 1e6,
            "later_capture_ms": distribution([f["capture_ns"] for f in frames[1:]]) if len(frames) > 1 else None,
            "capture_ms": distribution([f["capture_ns"] for f in frames]),
            "native_frame_ms": distribution([f["native_frame_ns"] for f in frames]),
            "stages_ms": {name: distribution([f[name + "_ns"] for f in frames])
                          for name in ("mesh_peak", "merge_peak", "assemble_peak", "material_peak", "batch", "fence_wait",
                                       "decode_peak", "route_peak", "encode_peak", "concat_peak", "raw_copy", "first_ready", "receive_wait", "native_other", "outside_native")},
            "capture_packet_bytes": sum(f["packet_bytes"] for f in frames),
            "geometry": {k: sum(f[k] for f in frames) for k in ("quads", "groups", "attribute_bytes")},
            "frames": frames,
        }
    finally:
        shutil.rmtree(game)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--world", type=Path, default=ROOT / "run/saves/New World",
                        help="只读的 26.3 主世界宿主，仅读取世界配置")
    parser.add_argument("--verify-capture", action="store_true", help="计时后用原版方块、颜色和遮挡规则对照原生解码")
    parser.add_argument("--scene", choices=("stone", "mixed"), default="stone", help="相同占用分布的石头或混合地形")
    parser.add_argument("--seed", type=int, default=227)
    parser.add_argument("--mesh-budget", type=int, choices=range(1, 65), default=2)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--max-regression-pct", type=float,
                        help="总耗时或帧间隔 P95 超过基线的容许涨幅时返回非零")
    args = parser.parse_args()
    if not -(1 << 63) <= args.seed < 1 << 63:
        parser.error("seed must fit a Java long")
    if args.max_regression_pct is not None and (not args.baseline or
            not math.isfinite(args.max_regression_pct) or args.max_regression_pct < 0):
        parser.error("a nonnegative finite tolerance requires --baseline")
    if args.baseline and args.baseline.resolve() == args.output.resolve():
        parser.error("baseline and output must differ")
    baseline = json.loads(args.baseline.read_text(encoding="utf8")) if args.baseline else None
    result = run(args)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2) + "\n", encoding="utf8")
    print(json.dumps({k: v for k, v in result.items() if k != "frames"}, indent=2))
    if baseline:
        if baseline["workload"] != result["workload"]:
            raise SystemExit("incompatible benchmark configurations")
        if "geometry" in baseline and baseline["geometry"] != result["geometry"]:
            raise SystemExit("geometry differs from baseline")
        deltas = [(result["total_ms"] / baseline["total_ms"] - 1) * 100,
                  (result["interval_ms"]["p95"] / baseline["interval_ms"]["p95"] - 1) * 100]
        print(f"total {deltas[0]:+.2f}%, interval P95 {deltas[1]:+.2f}%")
        if args.max_regression_pct is not None and max(deltas) > args.max_regression_pct:
            raise SystemExit(1)


if __name__ == "__main__":
    main()
