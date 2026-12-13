"""在完整单人存档副本上记录 32 区块视距、预算 8 的真实加载帧。"""
import argparse
import csv
import json
import math
import os
from pathlib import Path
import re
import shutil
import subprocess
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]


def run(world, output, fly=False):
    world = world.resolve(strict=True)
    if not (world / "level.dat").is_file():
        raise ValueError(f"missing level.dat: {world}")
    if output.resolve().is_relative_to(world):
        raise ValueError("output must be outside the source save")
    output.mkdir(parents=True, exist_ok=False)
    game = ROOT / "build/world-profile-runs" / uuid4().hex
    game.mkdir(parents=True)
    try:
        shutil.copytree(world, game / "saves/host", ignore=shutil.ignore_patterns("session.lock"))
        options = (ROOT / "run/options.txt").read_text(encoding="utf8")
        for key, value in {"renderDistance": "32", "pauseOnLostFocus": "false"}.items():
            options = re.sub(rf"(?m)^{key}:.*$", f"{key}:{value}", options)
        (game / "options.txt").write_text(options, encoding="utf8")
        for name in ("config", "resourcepacks"):
            source = ROOT / "run" / name
            if source.is_dir():
                shutil.copytree(source, game / name)
        (game / "config").mkdir(exist_ok=True)
        # 仅覆盖隔离副本的网格预算。Properties 以最后一次赋值为准。
        with (game / "config/prime-pt.properties").open("a", encoding="utf8") as settings:
            settings.write("\nmesh_budget=8\n")
        command = [str(ROOT / "gradlew.bat"), "--offline", "--console=plain", "runClient",
                   f"-PuploadBenchDir={game}", "-PprofileRealWorld=true"]
        if fly:
            command.append("-PprofileFly=true")
        with (output / "launch.log").open("wb") as stream:
            result = subprocess.run(command, cwd=ROOT, stdout=stream, stderr=subprocess.STDOUT)
        for name in ("world-profile.tsv", "game.jfr", "logs/latest.log"):
            if (game / name).is_file():
                shutil.copyfile(game / name, output / Path(name).name)
        result.check_returncode()
    finally:
        shutil.rmtree(game)
    report = summarize(output, world.name, fly)
    gaps = report["all"]["frame_ms"]
    print(f"{world.name}: {report['all']['frames']} frames, P95 {gaps['p95']:.2f} ms, max {gaps['max']:.2f} ms")


def summarize(output, world, fly):
    with (output / "world-profile.tsv").open() as stream:
        frames = [{k: int(v) for k, v in row.items()} for row in csv.DictReader(stream, delimiter="\t")]
    if (not frames or frames[-1]["elapsed_ns"] + frames[-1]["gap_ns"] < 60_000_000_000
            or not all(f["distance"] == 32 and f["mesh_budget"] == 8 for f in frames)
            or max(f["x"] for f in frames) - min(f["x"] for f in frames) < (100 if fly else 500)
            or not any(f["quads"] for f in frames)):
        raise RuntimeError("incomplete real-world profile")

    def statistics(rows):
        gaps = sorted(f["gap_ns"] / 1e6 for f in rows)
        cores = sum(f["cpu_ns"] for f in rows) / sum(f["gap_ns"] for f in rows)
        return {"frames": len(rows), "frame_ms": {
                    label: gaps[math.ceil(len(gaps) * q) - 1]
                    for label, q in (("p50", .5), ("p95", .95), ("p99", .99), ("max", 1))},
                "frames_over_50ms": sum(g > 50 for g in gaps),
                "frames_over_100ms": sum(g > 100 for g in gaps), "cpu_core_equivalents": cores,
                "cpu_percent": 100 * cores / os.cpu_count()}

    route = [f for f in frames if f["elapsed_ns"] >= 25_000_000_000]
    active = [f for f in frames if f["batch_ns"] > 0]
    worst = sorted(frames, key=lambda f: f["gap_ns"], reverse=True)[:20]
    summary = {"world": world, "logical_cpus": os.cpu_count(), "distance": 32, "mesh_budget": 8,
               "route": "fly" if fly else "teleport", "all": statistics(frames),
               "active_batch": statistics(active), "after_route_start": statistics(route),
               "first_position": [frames[0][k] for k in ("x", "y", "z")],
               "last_position": [frames[-1][k] for k in ("x", "y", "z")],
               "max_client_columns": max(f["columns"] for f in frames), "longest_frames": worst}
    if "received_frame" in frames[0]:
        received = [f for f in frames if f["received_frame"]]
        if not received or any(f["received_frame"] + 1 != f["frame_number"] for f in received):
            raise RuntimeError("terrain batch crossed the wrong frame boundary")
        if any(prev["issued_jobs"] and cur["received_frame"] != prev["frame_number"]
               for prev, cur in zip(frames, frames[1:])):
            raise RuntimeError("terrain batch was not received on the following frame")
        waits = sorted(f["receive_wait_ns"] / 1e6 for f in received)
        summary["pipeline"] = {"received_batches": len(received),
                               "wait_ms": {k: waits[math.ceil(q * len(waits)) - 1]
                                           for k, q in (("p50", .5), ("p95", .95), ("max", 1))}}
    (output / "summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf8")
    return summary


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--world", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--fly", action="store_true", help="使用原版旁观者移动输入持续飞行")
    args = parser.parse_args()
    run(args.world, args.output, args.fly)
