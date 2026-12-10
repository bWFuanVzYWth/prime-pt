"""PBRT 3–8 通道等预算复测：配套 miss、固定场景、独立重复实验与高 spp 参考。"""
import argparse
import json
from pathlib import Path
import random
import subprocess
import time

from bench_spectral_sweep import SCENES, sha, telemetry


def main():
    """同一 GPU 串行执行，记录软预算的实际时长与 spp，不做误差乘耗时的外推。"""
    parser = argparse.ArgumentParser(__doc__)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--app', type=Path, default=Path('target/release/app.exe'))
    parser.add_argument('--cache', type=Path, default=Path('output/virtual-sections/采葛LLYSH终'))
    parser.add_argument('--width', type=int, default=1920)
    parser.add_argument('--height', type=int, default=1080)
    args = parser.parse_args()
    out, app, cache = args.out.resolve(), args.app.resolve(), args.cache.resolve()
    variants = json.loads((out/'shaders/variants.json').read_text(encoding='utf8'))
    rows = {Path(v['path']).stem: v for v in variants['variants']}
    ordinary = [f'pbrt-{n}' for n in range(3, 9)]
    signature = dict(app_sha256=sha(app), extent=[args.width, args.height],
                     shaders={k: [v['sha256'], v['miss_sha256']] for k, v in rows.items()},
                     cache={n: sha(cache/n) for n in ['catalog.bin', 'scene.bin']})
    path = out/'runs.json'
    if path.exists():
        record = json.loads(path.read_text(encoding='utf8'))
        if signature != record['signature']:
            raise RuntimeError('inputs changed: use a new output directory')
    else:
        record = dict(signature=signature, app=str(app), cache=str(cache), scenes=SCENES,
                      atmosphere_nodes_nm=variants.get('atmosphere_nodes_nm', [430,450,490,550,570,610,650,670]),
                      variants=ordinary, extent=[args.width, args.height], rr=False, view_fog=False,
                      bloom=False, timing_spp=128, timing_seeds=[201, 409, 809],
                      seeds=[101, 313, 577, 853, 1237, 1889, 2567, 4093],
                      budgets_ms=[50, 200, 1000], reference_spp=[8192],
                      reference_seeds=[991, 1999], clock_locked=False, gpu_before=telemetry(),
                      commits={str(p): subprocess.check_output(['git','-C',str(p),'rev-parse','HEAD'],text=True).strip()
                               for p in [Path.cwd(),Path.cwd().parent/'laser-engine']}, runs=[])

    def save():
        path.write_text(json.dumps(record, ensure_ascii=False, indent=2), encoding='utf8')

    def run(scene, variant, kind, counts, seeds):
        key = f'{scene}/{kind}/{variant}'
        old = next((r for r in record['runs'] if r['key'] == key), None)
        if old:
            assert all(sha(Path(i['path'])) == i['sha256'] for i in old['images']), key
            print('verified reuse', key, flush=True)
            return
        v = rows[variant]
        assert sha(Path(v['path'])) == v['sha256'] and sha(Path(v['miss_path'])) == v['miss_sha256']
        folder = out/scene/kind/variant
        command = [str(app), str(cache), '--width',str(args.width),'--height',str(args.height),
                   '--eye',SCENES[scene]['eye'],'--target',SCENES[scene]['target'],
                   '--radius','128','--fov','56','--sample-group','65536','--roulette-start','2',
                   '--no-bloom','--no-view-fog','--spectral-raygen',v['path'],'--spectral-miss',v['miss_path'],
                   '--batch-ms' if kind == 'equal-time' else '--batch-spp',','.join(map(str,counts)),
                   '--batch-seeds',','.join(map(str,seeds)),'--output',str(folder)]
        if kind in ['equal-time','timing','drift-start','drift-end']:
            command += ['--batch-warmup','128']
        before, start = telemetry(), time.monotonic()
        result = subprocess.run(command,capture_output=True,text=True,encoding='utf8',errors='replace')
        folder.mkdir(parents=True,exist_ok=True)
        (folder/'run.log').write_text(result.stdout+result.stderr,encoding='utf8')
        if result.returncode:
            raise RuntimeError(key+' failed: '+result.stderr[-5000:])
        images = []
        for line in result.stdout.splitlines():
            if line.startswith('batch_result,'):
                _,seed,frames,elapsed,image = line.split(',',4)
                budget = None
            elif line.startswith('budget_result,'):
                _,seed,budget,frames,elapsed,image = line.split(',',5)
                budget = int(budget)
            else:
                continue
            images.append(dict(seed=int(seed),frames=int(frames),spp=int(frames)*v['samples_per_dispatch'],
                               budget_ms=budget,elapsed_ms=float(elapsed),path=image,sha256=sha(Path(image))))
        assert len(images) == len(counts)*len(seeds), key
        record['runs'].append(dict(key=key,scene=scene,kind=kind,variant=variant,command=command,
                                   seconds=time.monotonic()-start,gpu_before=before,gpu_after=telemetry(),images=images))
        save()
        print(f'completed {key}: {len(images)} images, {time.monotonic()-start:.1f}s',flush=True)

    save()
    for scene in SCENES:
        run(scene,'uniform-8-reference','reference',[256],record['reference_seeds'])
        run(scene,'pbrt-8-reference','cross-reference',[64],[2999])
        run(scene,'pbrt-6','drift-start',[128],record['timing_seeds'])
        order = ordinary.copy()
        random.Random(20261207).shuffle(order)
        for variant in order:
            run(scene,variant,'equal-time',record['budgets_ms'],record['seeds'])
        for variant in reversed(order):
            run(scene,variant,'timing',[128],record['timing_seeds'])
        run(scene,'pbrt-6','drift-end',[128],record['timing_seeds'])
    assert sha(app) == signature['app_sha256']
    for key, v in rows.items():
        assert [sha(Path(v['path'])),sha(Path(v['miss_path']))] == signature['shaders'][key]
    record.update(complete=True,gpu_after=telemetry())
    save()


if __name__ == '__main__':
    main()
