"""Pack the frozen Java 26.3 preset from Prime's original vanilla_pbr directory."""
import argparse
import hashlib
import io
import zipfile
import json
import struct
from pathlib import Path
from PIL import Image


def emission_means(client, name, frames, extent, sequence):
    """Mean authored G weighted by source-cycle duration, linear host luminance and coverage."""
    linear = [(v / 255 / 12.92 if v / 255 <= 0.04045 else ((v / 255 + 0.055) / 1.055) ** 2.4) for v in range(256)]
    path = "assets/minecraft/textures/" + name.split(":", 1)[1] + ".png"
    color = Image.open(io.BytesIO(client.read(path))).convert("RGBA")
    width, height = extent
    columns = color.width // width
    moments = [[0., 0.] for _ in range(3)]
    for frame, duration in sequence:
        x, y = frame % columns * width, frame // columns * height
        pixels = color.crop((x, y, x + width, y + height)).getdata()
        for i, (r, g, b, alpha) in enumerate(pixels):
            luminance = duration * (0.2126 * linear[r] + 0.7152 * linear[g] + 0.0722 * linear[b])
            emission = frames[frame][4*i+1] / 255.
            for pair, coverage in zip(moments, (1., float(alpha >= 128), alpha / 255.)):
                weight = luminance * coverage
                pair[0] += weight
                pair[1] += weight * emission
    return [masked / reference if reference else 0. for reference, masked in moments]


def pack(source, destination, client):
    manifest = json.loads((source / "manifest.json").read_text(encoding="utf8"))
    entries = {}
    for item in manifest["entries"]:
        if item["game_version"] == 263 or (item["game_version"] == 0 and item["java_id"] not in entries):
            entries[item["java_id"]] = item
    data = bytearray()
    indices = []
    records = {}
    for name, item in sorted(entries.items()):
        w, h = item["frame_extent"]
        with Image.open(source / item["mers"]) as mers:
            assert mers.mode == "RGBA" and list(mers.size) == item["extent"]
            aux = Image.open(source / item["auxiliary"]) if item["auxiliary"] else None
            if aux:
                assert aux.mode == "RGBA" and aux.size == mers.size
            frames = []
            for y in range(0, mers.height, h):
                for x in range(0, mers.width, w):
                    box = (x, y, x + w, y + h)
                    frames.append(mers.crop(box).tobytes() + (aux.crop(box).tobytes() if aux else b""))
            maximum = mers.getextrema()[1][1]
            if aux:
                aux.close()
        unique = list(dict.fromkeys(frames))
        animation = item["animation"] or {"frames": [[0, 1]], "interpolate": False}
        sequence = animation["frames"]
        ticks = bytearray()
        if len(unique) > 1:
            for i, (frame, duration) in enumerate(sequence):
                first = unique.index(frames[frame])
                following = unique.index(frames[sequence[(i + 1) % len(sequence)][0]])
                for tick in range(duration):
                    ticks.extend(struct.pack("<IIf", first, following, tick / duration if animation["interpolate"] else 0))
        record = struct.pack("<6I", w, h, len(ticks) // 12, maximum, int(bool(item["auxiliary"])), int(item["authored_normal"]))
        means = emission_means(client, name, frames, (w, h), sequence) if maximum else (0., 0., 0.)
        record += struct.pack("<3f", *means)
        record += ticks + b"".join(unique)
        if record not in records:
            records[record] = len(data) // 4
            data.extend(record)
        indices.append(f'    ("{name}", {records[record]}),')
    destination.mkdir(parents=True, exist_ok=True)
    (destination / "planes.bin").write_bytes(data)
    (destination / "index.in").write_text("&[\n" + "\n".join(indices) + "\n]\n", encoding="utf8")
    for filename in ["SOURCE-LICENSE.md", "source.lock.json"]:
        (destination / filename).write_bytes((source / filename).read_bytes())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("client", type=Path, help="original Java 26.3 minecraft-client.jar")
    args = parser.parse_args()
    lock = json.loads((args.source / "source.lock.json").read_text(encoding="utf8"))
    if hashlib.sha256(args.client.read_bytes()).hexdigest() != lock["java_clients"]["26.3"]["sha256"]:
        parser.error("client JAR does not match frozen Java 26.3 source")
    with zipfile.ZipFile(args.client) as client:
        pack(args.source, Path(__file__).resolve().parents[1] / "crates/mers/assets/vanilla_pbr", client)
