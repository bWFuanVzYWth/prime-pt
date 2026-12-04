"""从线性EXR计算HWSS相对RGB的色差、独立种子噪声及串行配对耗时。"""
import argparse
import json
from pathlib import Path

import colour
import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt
import numpy as np
import OpenEXR


def read(path):
    """读取真实f32胶片；拒绝缺失、非有限值或不同形状的数据。"""
    with OpenEXR.File(str(path)) as image:
        value = image.channels()['RGB'].pixels.astype(np.float64)
    if not np.isfinite(value).all():
        raise ValueError(f'non-finite image: {path}')
    return value


def lab(image, exposure):
    """统一曝光后夹取到显示RGB范围，再以D65转换Lab，不独立白平衡。"""
    xyz = colour.sRGB_to_XYZ(np.clip(image * exposure, 0, 1), apply_cctf_decoding=False)
    return colour.XYZ_to_Lab(xyz)


def stats(value):
    """输出同一像素集合的均值和分位点，空集合显式为null。"""
    if value.size == 0:
        return None
    return dict(mean=float(np.mean(value)), median=float(np.median(value)),
                p95=float(np.percentile(value, 95)), p99=float(np.percentile(value, 99)))


def compare(a, b, exposure):
    """色差是两种渲染结果的差异，不将RGB当作物理光谱真值。"""
    if a.shape != b.shape:
        raise ValueError('image extent mismatch')
    delta = colour.delta_E(lab(a, exposure), lab(b, exposure), method='CIE 2000')
    mask = np.all((a * exposure >= 0) & (a * exposure <= 1) &
                  (b * exposure >= 0) & (b * exposure <= 1), axis=-1)
    y = np.array([0.2126, 0.7152, 0.0722])
    return dict(deltaE00=stats(delta), unclippedDeltaE00=stats(delta[mask]),
                unclippedFraction=float(mask.mean()), hdrRelativeRmse=float(
                    np.sqrt(np.mean((b - a) ** 2) / np.mean(a ** 2))),
                hdrMeanAbsolute=float(np.mean(np.abs(b - a))),
                meanLuminanceRatio=float(np.mean(b @ y) / np.mean(a @ y)),
                meanRgbA=a.mean(axis=(0, 1)).tolist(), meanRgbB=b.mean(axis=(0, 1)).tolist())


def pool4(image):
    """线性域4×4区域平均，仅用于减少噪声的辅助指标，不替代逐像素结果。"""
    h, w, _ = image.shape
    if h % 4 or w % 4:
        raise ValueError('4x4 pooling requires divisible extent')
    return image.reshape(h // 4, 4, w // 4, 4, 3).mean(axis=(1, 3))


def main():
    """完整保存分析口径和数值，图只作为相同曝光的辅助观察。"""
    parser = argparse.ArgumentParser(__doc__)
    parser.add_argument('directory', type=Path)
    args = parser.parse_args()
    folder = args.directory
    runs = json.loads((folder / 'runs.json').read_text(encoding='utf-8'))
    if 'gpuAfter' not in runs:
        parser.error('benchmark is incomplete; wait for bench_hwss.py to finish')
    spps = sorted({r['spp'] for r in runs['runs'] if r['kind'] == 'colour'})
    images = {(mode, spp, seed): read(folder / f'{mode}-{spp}-{seed}.exr')
              for spp in spps for mode in ['rgb', 'hwss'] for seed in [0, 1]}
    means = {(mode, spp): (images[mode, spp, 0] + images[mode, spp, 1]) * .5
             for mode in ['rgb', 'hwss'] for spp in spps}
    reference = means['rgb', spps[-1]]
    median_y = np.median(reference @ np.array([0.2126, 0.7152, 0.0722]))
    exposure = float(.18 / median_y)
    result = dict(exposure=exposure, metric='D65 CIEDE2000 after shared exposure and RGB clipping',
                  extent=list(reference.shape[:2][::-1]), colour={}, timing={}, convergence={})
    for spp in spps:
        row = dict(crossMode=compare(means['rgb', spp], means['hwss', spp], exposure),
                   crossModePooled4=compare(pool4(means['rgb', spp]), pool4(means['hwss', spp]), exposure))
        for mode in ['rgb', 'hwss']:
            row[f'{mode}SeedNoise'] = compare(images[mode, spp, 0], images[mode, spp, 1], exposure)
            row[f'{mode}SeedNoisePooled4'] = compare(
                pool4(images[mode, spp, 0]), pool4(images[mode, spp, 1]), exposure)
        result['colour'][str(spp)] = row
    for a, b in zip(spps, spps[1:]):
        result['convergence'][f'{a}-{b}'] = {
            mode: compare(means[mode, a], means[mode, b], exposure) for mode in ['rgb', 'hwss']}
    timing = [r for r in runs['runs'] if r['kind'] == 'timing']
    if timing:
        for mode in ['rgb', 'hwss']:
            values = [r['msPerSpp'] for r in timing if r['mode'] == mode]
            result['timing'][mode] = dict(msPerSpp=values, median=float(np.median(values)),
                                         minimum=min(values), maximum=max(values))
        result['timing']['medianChangePercent'] = 100 * (
            result['timing']['hwss']['median'] / result['timing']['rgb']['median'] - 1)
        result['timing']['pairedChangePercent'] = [100 * (
            next(r['msPerSpp'] for r in timing if r['mode'] == 'hwss' and r['seed'] == seed) /
            next(r['msPerSpp'] for r in timing if r['mode'] == 'rgb' and r['seed'] == seed) - 1)
            for seed in sorted({r['seed'] for r in timing})]
    (folder / 'analysis.json').write_text(json.dumps(result, indent=2), encoding='utf-8')
    a, b = means['rgb', spps[-1]], means['hwss', spps[-1]]
    delta = colour.delta_E(lab(a, exposure), lab(b, exposure), method='CIE 2000')
    fig, axes = plt.subplots(2, 2, figsize=(12, 7), constrained_layout=True)
    for ax, image, title in [(axes[0, 0], a, 'Rec.2020 RGB transport'),
                              (axes[0, 1], b, '4-channel HWSS transport')]:
        ax.imshow(colour.cctf_encoding(np.clip(image * exposure, 0, 1), function='sRGB'))
        ax.set_title(title)
        ax.axis('off')
    heat = axes[1, 0].imshow(delta, vmin=0, vmax=max(5, np.percentile(delta, 99)), cmap='magma')
    axes[1, 0].set_title('CIEDE2000 (shared exposure, clipped display)')
    axes[1, 0].axis('off')
    fig.colorbar(heat, ax=axes[1, 0], shrink=.85)
    series = [('RGB vs HWSS', delta)]
    for mode in ['rgb', 'hwss']:
        series.append((f'{mode.upper()} seed 0 vs seed 1', colour.delta_E(
            lab(images[mode, spps[-1], 0], exposure), lab(images[mode, spps[-1], 1], exposure),
            method='CIE 2000')))
    for label, values in series:
        values = np.sort(values.ravel())
        axes[1, 1].plot(values, np.arange(1, values.size + 1) / values.size, label=label)
    axes[1, 1].set(xlim=(0, max(5, np.percentile(delta, 99))), ylim=(0, 1),
                   xlabel='CIEDE2000', ylabel='Pixel fraction', title='Difference and sampling noise')
    axes[1, 1].grid(alpha=.2)
    axes[1, 1].legend()
    fig.suptitle(f'320 x 180; two independent {spps[-1]:,} spp renders averaged per mode; no RR')
    fig.savefig(folder / 'comparison.png', dpi=160)
    plt.close(fig)
    print(json.dumps(result, indent=2))


if __name__ == '__main__':
    main()
