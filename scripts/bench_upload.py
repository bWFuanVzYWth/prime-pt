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
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def distribution(values):
    ordered = sorted(values)
    return {name: ordered[math.ceil(len(ordered) * p) - 1] / 1e6
            for name, p in (("p50", .5), ("p95", .95), ("p99", .99), ("max", 1))}


def run(args):
    with tempfile.TemporaryDirectory(prefix="prime-upload-") as tmp:
        game = Path(tmp)
        host = game / "saves/host"
        for name in ("level.dat", "data/minecraft/world_gen_settings.dat"):
            dest = host / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(args.world / name, dest)
        if (args.world / "datapacks").is_dir():
            shutil.copytree(args.world / "datapacks", host / "datapacks")
        (game / "config").mkdir()
        for key, value in (("first-hit", "REALTIME_PT"), ("build-budget", str(args.budget))):
            (game / f"config/prime-pt-{key}.txt").write_text(value, encoding="ascii")
        (game / "options.txt").write_text(
            'preferredGraphicsBackend:"vulkan"\nrenderDistance:8\nsimulationDistance:5\n'
            'maxFps:260\nenableVsync:false\npauseOnLostFocus:false\nonboardAccessibility:false\n'
            'overrideWidth:854\noverrideHeight:480\n', encoding="ascii")
        gradle = ROOT / ("gradlew.bat" if os.name == "nt" else "gradlew")
        cmd = [str(gradle), "--console=plain", "runClient",
               f"-PuploadBenchDir={game}", f"-PbenchSeed={args.seed}"]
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
        gpu = re.search(r"Using graphics device: (.*)", messages)
        scene = re.search(r"Prepared REALTIME_PT scene \((.*?)\)", messages)
        return {
            "workload": {"version": 1, "seed": args.seed, "blocks": 256**3, "stones": info["stones"],
                         "sections": 64, "budget": args.budget, "mode": "REALTIME_PT",
                         "gpu": gpu[1].strip() if gpu else None, "features": scene[1] if scene else None,
                         "cpu": platform.processor(), "host": args.world.name},
            "total_ms": info["total_ns"] / 1e6, "sections_per_second": 64e9 / info["total_ns"],
            "final_fence_ms": info["drain_ns"] / 1e6,
            "interval_ms": distribution([f["gap_ns"] for f in frames]),
            "host_upload_ms": distribution([f["host_upload_ns"] for f in frames]),
            "capture_verified": args.verify_capture,
            "first_capture_ms": frames[0]["capture_ns"] / 1e6,
            "later_capture_ms": distribution([f["capture_ns"] for f in frames[1:]]) if len(frames) > 1 else None,
            "capture_ms": distribution([f["capture_ns"] for f in frames]),
            "native_frame_ms": distribution([f["native_frame_ns"] for f in frames]),
            "stages_ms": {name: distribution([f[name + "_ns"] for f in frames])
                          for name in ("mesh_peak", "merge_peak", "assemble_peak", "material_peak", "batch", "fence_wait",
                                       "decode_peak", "route_peak", "encode_peak", "concat_peak", "raw_copy")},
            "capture_packet_bytes": sum(f["packet_bytes"] for f in frames),
            "geometry": {k: sum(f[k] for f in frames) for k in ("quads", "groups", "attribute_bytes")},
            "frames": frames,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--world", type=Path, default=ROOT / "run/saves/New World",
                        help="只读的 26.3 主世界宿主，仅读取世界配置")
    parser.add_argument("--verify-capture", action="store_true", help="计时后用原版方块、颜色和遮挡规则对照原生解码")
    parser.add_argument("--seed", type=int, default=227)
    parser.add_argument("--budget", type=int, choices=range(1, 65), default=2)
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
        deltas = [(result["total_ms"] / baseline["total_ms"] - 1) * 100,
                  (result["interval_ms"]["p95"] / baseline["interval_ms"]["p95"] - 1) * 100]
        print(f"total {deltas[0]:+.2f}%, interval P95 {deltas[1]:+.2f}%")
        if args.max_regression_pct is not None and max(deltas) > args.max_regression_pct:
            raise SystemExit(1)


if __name__ == "__main__":
    main()
