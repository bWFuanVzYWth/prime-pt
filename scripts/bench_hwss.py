"""固定地形、相机和序列，串行比较RGB与四波长HWSS；HDR色差与大分辨率耗时分开。"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import time


def digest(path):
    """记录实际可执行文件和图像的SHA-256，不以源码分支名代替二进制证据。"""
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def main():
    """单一进程拥有测量记录；同一时刻只运行一个GPU负载。"""
    parser = argparse.ArgumentParser(__doc__)
    parser.add_argument('--rgb', type=Path, required=True)
    parser.add_argument('--spectral', type=Path, required=True)
    parser.add_argument('--cache', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--reuse-colour-existing', action='store_true')
    parser.add_argument('--colour-spp', default='32768,65536')
    parser.add_argument('--timing-spp', type=int, default=2048)
    parser.add_argument('--skip-timing', action='store_true')
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    exes = {'rgb': args.rgb.resolve(), 'hwss': args.spectral.resolve()}
    common = [str(args.cache.resolve()), '--radius', '128', '--eye', '1621.678,64.95741,1899.56',
              '--target', '1620.845,64.78,1899.036', '--sample-group', '65536', '--roulette-start', '2']
    record = {'executables': {k: {'path': str(p), 'sha256': digest(p)} for k, p in exes.items()},
              'clockLocked': False, 'colourExtent': [320, 180], 'timingExtent': [1280, 720], 'runs': []}
    telemetry = ['nvidia-smi', '--query-gpu=name,driver_version,pstate,clocks.gr,clocks.mem,temperature.gpu,power.draw', '--format=csv,noheader']
    record['gpuBefore'] = subprocess.run(telemetry, capture_output=True, text=True).stdout.strip()
    plan = [('colour', mode, spp, seed, 320, 180) for spp in map(int, args.colour_spp.split(','))
            for seed in [0, 1] for mode in ['rgb', 'hwss']]
    if not args.skip_timing:
        plan += [('timing', mode, args.timing_spp, trial, 1280, 720) for trial in range(3)
                 for mode in (['rgb', 'hwss'] if trial % 2 == 0 else ['hwss', 'rgb'])]
    for kind, mode, spp, seed, width, height in plan:
        name = f'{mode}-{spp}-{seed}.exr' if kind == 'colour' else f'timing-{mode}-{seed}.exr'
        target = args.out / name
        command = [str(exes[mode]), *common, '--width', str(width), '--height', str(height),
                   '--frames', str(spp), '--seed', str(seed), '--output', str(target.resolve())]
        row = {'kind': kind, 'mode': mode, 'spp': spp, 'seed': seed, 'command': command, 'output': str(target)}
        if kind == 'colour' and args.reuse_colour_existing and target.exists():
            row['reused'] = True
        else:
            start = time.monotonic()
            run = subprocess.run(command, capture_output=True, text=True)
            row.update(exitCode=run.returncode, processSeconds=time.monotonic() - start,
                       stdout=run.stdout, stderr=run.stderr)
            (args.out / f'{kind}-{mode}-{spp}-{seed}.log').write_text(run.stdout + run.stderr, encoding='utf-8')
            if run.returncode:
                record['runs'].append(row)
                (args.out / 'runs.json').write_text(json.dumps(record, indent=2), encoding='utf-8')
                raise RuntimeError(f'{mode} failed: {run.stderr}')
            match = re.search(r'([\d.]+) ms accumulation', run.stdout)
            row['accumulationMs'] = float(match[1])
            row['msPerSpp'] = float(match[1]) / spp
        row['sha256'] = digest(target)
        record['runs'].append(row)
        (args.out / 'runs.json').write_text(json.dumps(record, indent=2), encoding='utf-8')
        print(json.dumps({k: row[k] for k in ['kind', 'mode', 'spp', 'seed', 'accumulationMs', 'reused'] if k in row}), flush=True)
    record['gpuAfter'] = subprocess.run(telemetry, capture_output=True, text=True).stdout.strip()
    (args.out / 'runs.json').write_text(json.dumps(record, indent=2), encoding='utf-8')


if __name__ == '__main__':
    main()
