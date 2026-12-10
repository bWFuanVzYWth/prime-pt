"""在原目录编译匹配通道/采样策略的 raygen 与环境 miss，不重编多次应用。"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess


def main():
    """显式记录所有编译器选项、源码与产物哈希；每个变体校验SPIR-V。"""
    parser = argparse.ArgumentParser(__doc__)
    parser.add_argument('--out', type=Path, required=True)
    strategies = {'uniform': 0, 'pbrt': 1, 'triplet': 2, 'xyz': 3, 'ap0mix': 4}
    parser.add_argument('--strategies', nargs='+', choices=strategies, default=list(strategies))
    parser.add_argument('--channels', nargs='+', type=int, choices=range(3, 10), default=list(range(3, 10)))
    parser.add_argument('--reference-strategies', nargs='+', choices=strategies, default=list(strategies))
    args = parser.parse_args()
    prime = Path(__file__).resolve().parents[1]
    engine = prime.parent / 'laser-engine'
    args.out.mkdir(parents=True, exist_ok=True)
    aliases = args.out / 'shader-imports'
    aliases.mkdir(exist_ok=True)
    for name in ['sampling', 'parameters', 'spectrum']:
        (aliases / f'atmosphere_{name}.slang').write_bytes(
            (engine / f'crates/atmosphere/shaders/{name}.slang').read_bytes())
    nodes = json.loads((engine/'crates/atmosphere/data/spectral4-provenance.json').read_text())['wavelengths_nm']
    (aliases/'atmosphere_spectrum_nodes.slang').write_text(
        'module atmosphere_spectrum_nodes;\npublic static const float SPECTRAL_NODES_NM[4] = {'
        + ','.join(f'{v}.0' for v in nodes) + '};\n', encoding='utf-8')
    includes = [prime/'crates/realtime_pt/shaders', aliases, prime/'crates/mc_rt_surface/shaders']
    includes += [engine/f'crates/{name}/shaders' for name in
                 ['sampling', 'shader_math', 'pt', 'color', 'light_tree', 'openpbr', 'brdf']]
    includes += list((engine/'crates').glob('*/shaders')) + list((prime/'crates').glob('*/shaders'))
    compiler = os.environ.get('SLANGC', 'slangc')
    common = [compiler, str(prime/'crates/realtime_pt/shaders/path_trace.slang'), '-O3', '-g0',
              '-target', 'spirv', '-profile', 'spirv_1_5', '-entry', 'raygen_main',
              '-stage', 'raygeneration', '-fvk-use-entrypoint-name', '-emit-spirv-directly',
              '-DACCUMULATE=1', '-DMATERIAL_SER=1', '-capability', 'spvShaderInvocationReorderEXT']
    for path in includes:
        common += ['-I', str(path)]
    version = subprocess.run([compiler, '-version'], capture_output=True, text=True, check=True)
    record = {'compiler': (version.stdout + version.stderr).strip(), 'atmosphere_nodes_nm': nodes,
              'sources': {}, 'variants': []}
    for repo in [engine, prime]:
        for path in (repo/'crates').glob('*/shaders/*'):
            if path.is_file() and path.suffix in ['.slang', '.slangh']:
                record['sources'][str(path)] = hashlib.sha256(path.read_bytes()).hexdigest()
    jobs = [(s, strategies[s], n, 1) for s in args.strategies for n in args.channels
            if s != 'triplet' or n % 3 == 0]
    jobs += [(s, strategies[s], 3 if s == 'triplet' else 8, 32) for s in args.reference_strategies]
    for strategy, identifier, channels, samples in jobs:
        name = f'{strategy}-{channels}' + ('-reference' if samples > 1 else '')
        output = args.out / f'{name}.spv'
        command = common + [f'-DSPECTRAL_STRATEGY={identifier}',
                            f'-DSPECTRAL_CHANNELS={channels}', f'-DSPECTRAL_SAMPLES_PER_DISPATCH={samples}', '-o', str(output)]
        compiled = subprocess.run(command, capture_output=True, text=True)
        (args.out/f'{name}.log').write_text(compiled.stdout+compiled.stderr, encoding='utf-8')
        if compiled.returncode:
            raise RuntimeError(f'{name}: {compiled.stderr[-6000:]}')
        subprocess.run(['spirv-val', '--target-env', 'vulkan1.2', str(output)], check=True)
        miss = args.out / f'{name}.miss.spv'
        miss_command = command.copy()
        miss_command[miss_command.index('-entry') + 1] = 'miss_main'
        miss_command[miss_command.index('-stage') + 1] = 'miss'
        miss_command[-1] = str(miss)
        result = subprocess.run(miss_command, capture_output=True, text=True)
        (args.out/f'{name}.miss.log').write_text(result.stdout+result.stderr, encoding='utf-8')
        if result.returncode:
            raise RuntimeError(f'{name} miss: {result.stderr[-6000:]}')
        subprocess.run(['spirv-val', '--target-env', 'vulkan1.2', str(miss)], check=True)
        row = {'strategy': strategy, 'channels': channels, 'samples_per_dispatch': samples, 'path': str(output),
               'sha256': hashlib.sha256(output.read_bytes()).hexdigest(), 'command': command,
               'miss_path': str(miss), 'miss_sha256': hashlib.sha256(miss.read_bytes()).hexdigest(),
               'miss_command': miss_command}
        record['variants'].append(row)
        (args.out/'variants.json').write_text(json.dumps(record, indent=2), encoding='utf-8')
        print(f'compiled {name}: {output.stat().st_size} bytes', flush=True)


if __name__ == '__main__':
    main()
