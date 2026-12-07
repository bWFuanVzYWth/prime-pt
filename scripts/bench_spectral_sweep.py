"""原始EXR的五种结构组合比较：GPU任务串行、固定场景、独立种子，保存完整复现记录。"""
import argparse
import hashlib
import json
from pathlib import Path
import random
import subprocess
import time

SCENES = {
    'dark': {'eye': '1621.678,64.95741,1899.56', 'target': '1620.845,64.78,1899.036'},
    'open': {'eye': '1508,362,501', 'target': '1542,205,426'},
}


def sha(path):
    """记录实际文件，而非只依赖分支名称。"""
    return hashlib.sha256(path.read_bytes()).hexdigest()


def telemetry():
    """未锁频测试记录频率、功耗和温度；不可将其视为锁频测量。"""
    return subprocess.run(['nvidia-smi', '--query-gpu=name,driver_version,pstate,clocks.gr,clocks.mem,temperature.gpu,power.draw', '--format=csv,noheader'], capture_output=True, text=True).stdout.strip()


def main():
    """一进程独占记录，一次只运行一个GPU负载；已完成记录须通过二进制与输出哈希核对。"""
    parser = argparse.ArgumentParser(__doc__)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--app', type=Path, default=Path('target/release/app.exe'))
    parser.add_argument('--cache', type=Path, default=Path('output/virtual-sections/采葛LLYSH终'))
    args = parser.parse_args()
    args.out = args.out.resolve()
    args.app = args.app.resolve()
    args.cache = args.cache.resolve()
    variants = json.loads((args.out/'shaders/variants.json').read_text())
    rows = {Path(v['path']).stem: v for v in variants['variants']}
    ordinary_variants=[k for k in rows if not k.endswith('-reference')]
    filename = args.out/'runs.json'
    signature = {'app_sha256': sha(args.app), 'shader_hashes': {k: v['sha256'] for k, v in rows.items()},
                 'miss_hashes': {k: v['miss_sha256'] for k, v in rows.items()}}
    if filename.exists():
        record = json.loads(filename.read_text(encoding='utf-8'))
        if record['signature'] != signature:
            raise RuntimeError('binary changed: use a new result directory')
    else:
        record = {'signature': signature, 'app': str(args.app), 'cache': str(args.cache),
                  'gpu_before': telemetry(), 'clock_locked': False, 'rr': False,
                  'quality_extent': [384, 216], 'timing_extent': [1280, 720],
                  'quality_spp': [1, 8, 64], 'quality_seeds': [101, 313, 577, 853], 'time_budgets_ms': [50,200,1000],
                  'timing_spp': 128, 'timing_seeds': [201, 409, 809],
                  'variants':ordinary_variants, 'reference_seeds': [991, 1999], 'reference_spp': [8192, 16384],
                  'scenes': SCENES, 'runs': []}

    def save():
        filename.write_text(json.dumps(record, ensure_ascii=False, indent=2), encoding='utf-8')

    def run(scene, variant, kind, counts, seeds):
        key = f'{scene}/{kind}/{variant}'
        old = next((r for r in record['runs'] if r['key'] == key), None)
        if old:
            if all(Path(r['path']).exists() and sha(Path(r['path'])) == r['sha256'] for r in old['images']):
                print('verified reuse', key, flush=True)
                return
            raise RuntimeError('recorded output missing or changed: '+key)
        v = rows[variant]
        size = record['timing_extent'] if kind in ['timing', 'drift-start', 'drift-end'] else record['quality_extent']
        folder = args.out/scene/kind/variant
        command = [str(args.app), str(args.cache), '--width', str(size[0]), '--height', str(size[1]),
                   '--eye', SCENES[scene]['eye'], '--target', SCENES[scene]['target'], '--radius', '128', '--fov', '56',
                   '--sample-group', '65536', '--roulette-start', '2', '--spectral-raygen', v['path'],
                   '--spectral-miss', v['miss_path'],
                   '--batch-ms' if kind=='equal-time' else '--batch-spp', ','.join(map(str, counts)), '--batch-seeds', ','.join(map(str, seeds)), '--output', str(folder)]
        if kind in ['timing','drift-start','drift-end','equal-time']:
            command += ['--batch-warmup','128']
        before = telemetry()
        start = time.monotonic()
        result = subprocess.run(command, capture_output=True, text=True, encoding='utf-8', errors='replace')
        folder.mkdir(parents=True, exist_ok=True)
        (folder/'run.log').write_text(result.stdout+result.stderr, encoding='utf-8')
        if result.returncode:
            raise RuntimeError(key+' failed: '+result.stderr[-5000:])
        images = []
        for line in result.stdout.splitlines():
            if line.startswith('batch_result,'):
                _,seed,frames,elapsed,path=line.split(',',4);budget=None
            elif line.startswith('budget_result,'):
                _,seed,budget,frames,elapsed,path=line.split(',',5);budget=int(budget)
            else:
                continue
            path=Path(path)
            images.append({'seed':int(seed),'frames':int(frames),'spp':int(frames)*v['samples_per_dispatch'],
                           'budget_ms':budget,'elapsed_ms':float(elapsed),'path':str(path),'sha256':sha(path)})
        if len(images) != len(counts)*len(seeds):
            raise RuntimeError('incomplete batch: '+key)
        record['runs'].append({'key': key, 'scene': scene, 'kind': kind, 'variant': variant,
                               'command': command, 'seconds': time.monotonic()-start,
                               'gpu_before': before, 'gpu_after': telemetry(), 'images': images})
        save()
        print('completed', key, f"{len(images)} images, {time.monotonic()-start:.1f}s", flush=True)

    ordinary = [k for k in rows if not k.endswith('-reference')]
    for scene in SCENES:
        # 参考每dispatch包含32个独立采样索引，仍保留每条路径64跳保护。
        run(scene, 'uniform-8-reference', 'reference', [256, 512], record['reference_seeds'])
        for variant in ['pbrt-8-reference','xyz-8-reference','ap0mix-8-reference','triplet-3-reference']:
            run(scene, variant, 'cross-reference', [256], [2999])
        order = list(ordinary)
        random.Random(20261205).shuffle(order)
        for variant in order:
            run(scene, variant, 'quality', record['quality_spp'], record['quality_seeds'])
        run(scene, 'pbrt-4', 'drift-start', [128], record['timing_seeds'])
        for variant in reversed(order):
            run(scene, variant, 'timing', [128], record['timing_seeds'])
        for variant in order:
            run(scene,variant,'equal-time',record['time_budgets_ms'],record['quality_seeds'])
        run(scene, 'pbrt-4', 'drift-end', [128], record['timing_seeds'])
    record['gpu_after'] = telemetry()
    record['complete'] = True
    save()


if __name__ == '__main__':
    main()
