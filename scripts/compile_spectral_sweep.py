"""在原目录按同一配置编译五种结构的raygen，不复制仓库、不重编18次应用。"""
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
    args = parser.parse_args()
    prime = Path(__file__).resolve().parents[1]
    engine = prime.parent / 'laser-engine'
    args.out.mkdir(parents=True, exist_ok=True)
    aliases = args.out / 'shader-imports'
    aliases.mkdir(exist_ok=True)
    for name in ['sampling', 'parameters', 'spectrum']:
        (aliases / f'atmosphere_{name}.slang').write_bytes(
            (engine / f'crates/atmosphere/shaders/{name}.slang').read_bytes())
    nodes = json.loads((engine/'crates/atmosphere/data/spectral8-provenance.json').read_text())['wavelengths_nm']
    (aliases/'atmosphere_spectrum_nodes.slang').write_text(
        'module atmosphere_spectrum_nodes;\npublic static const float SPECTRAL_NODES_NM[8] = {'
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
    record = {'compiler': (version.stdout + version.stderr).strip(),
              'sources': {}, 'variants': []}
    for repo in [engine, prime]:
        for path in (repo/'crates').glob('*/shaders/*'):
            if path.is_file() and path.suffix in ['.slang', '.slangh']:
                record['sources'][str(path)] = hashlib.sha256(path.read_bytes()).hexdigest()
    jobs = [(s, identifier, n, 1) for s, identifier in [('uniform',0),('pbrt',1),('xyz',3),('ap0mix',4)] for n in range(3,10)]
    jobs += [('triplet',2,n,1) for n in [3,6,9]]
    jobs += [(s,i,n,32) for s,i,n in [('uniform',0,8),('pbrt',1,8),('xyz',3,8),('ap0mix',4,8),('triplet',2,3)]]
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
        row = {'strategy': strategy, 'channels': channels, 'samples_per_dispatch': samples, 'path': str(output),
               'sha256': hashlib.sha256(output.read_bytes()).hexdigest(), 'command': command}
        record['variants'].append(row)
        (args.out/'variants.json').write_text(json.dumps(record, indent=2), encoding='utf-8')
        print(f'compiled {name}: {output.stat().st_size} bytes', flush=True)


if __name__ == '__main__':
    main()
