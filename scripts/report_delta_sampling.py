"""汇总 delta T/R 提案的原始 HDR、RR 对比和独立墙钟测量。"""
import argparse
import csv
import json
from pathlib import Path

import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt
import numpy as np
import OpenEXR


def read(path):
    return OpenEXR.File(str(path)).channels()['RGB'].pixels.astype(np.float64)


def luminance(x):
    return x @ np.array([.212639, .715169, .072192])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    root = args.out.resolve()
    runs = {label: list(csv.DictReader((root / label / 'runs.csv').open()))
            for label in ['fresnel', 'sqrt', 'fresnel-time', 'sqrt-time']}
    scenes = list(dict.fromkeys(r['scene'] for r in runs['fresnel']))
    records = []
    for scene in scenes:
        reference = read(root / 'fresnel' / scene / 'reference.exr')
        reference_y = luminance(reference)
        low = reference_y < np.quantile(reference_y, .25)
        high = reference_y > np.quantile(reference_y, .75)
        reference_contrast = reference_y[high].mean() - reference_y[low].mean()
        sqrt_reference = read(root / 'sqrt' / scene / 'reference.exr')
        for mode in ['pt', 'rr']:
            for label in ['fresnel', 'sqrt']:
                cases = [r for r in runs[label] if r['scene'] == scene and r['mode'] == mode]
                x = np.stack([read(r['file']) for r in cases])
                assert np.isfinite(x).all()
                y = luminance(x).mean(axis=0)
                timing = [float(r['elapsed_ms']) / int(r['spp'])
                          for r in runs[label+'-time'] if r['scene'] == scene and r['mode'] == mode]
                records.append(dict(
                    scene=scene, mode=mode, strategy=label, spp=int(cases[0]['spp']), seeds=len(cases),
                    rmse=float(np.sqrt(np.mean((x-reference)**2))),
                    noise_rms=float(np.sqrt(np.mean(np.var(x, axis=0, ddof=1)))),
                    contrast_recovery=float((y[high].mean()-y[low].mean())/reference_contrast),
                    mean=float(x.mean()), reference_mean=float(reference.mean()),
                    high_spp_mean_drift=float(sqrt_reference.mean()/reference.mean()-1),
                    frame_ms_median=float(np.median(timing)), frame_ms_min=float(min(timing)),
                    frame_ms_max=float(max(timing))))
    (root/'analysis.json').write_text(json.dumps(records, indent=2), encoding='utf-8')
    with (root/'metrics.csv').open('w', newline='', encoding='utf-8') as stream:
        writer = csv.DictWriter(stream, fieldnames=records[0].keys())
        writer.writeheader()
        writer.writerows(records)
    for component in ['reflection', 'transmission']:
        fig, axes = plt.subplots(3, 5, figsize=(15, 6), constrained_layout=True)
        for row, material in enumerate(['water', 'glass', 'three-glass']):
            scene = f'{material}-{component}'
            reference = luminance(read(root/'fresnel'/scene/'reference.exr'))
            white = max(float(np.quantile(reference, .995)), 1e-12)
            images = [reference]
            for mode in ['pt', 'rr']:
                images.extend(luminance(read(root/label/scene/f'{mode}-101.exr'))
                              for label in ['fresnel', 'sqrt'])
            for col, (title, x) in enumerate(zip(
                    ['4096 spp reference', 'PT Fresnel 32 spp', 'PT sqrt 32 spp',
                     'RR Fresnel 32 frames', 'RR sqrt 32 frames'], images)):
                axes[row,col].imshow(np.clip(x/white, 0, 1)**(1/2.2), cmap='gray', vmin=0, vmax=1)
                axes[row,col].set_axis_off()
                axes[row,col].set_title(f'{material}: {title}', fontsize=8)
        fig.suptitle(f'{component}: fixed exposure per row; seed 101; luminance preview', fontsize=11)
        fig.savefig(root/f'{component}.png', dpi=140)
        plt.close(fig)
    table = []
    for scene in scenes:
        cells = []
        for mode in ['pt', 'rr']:
            a,b = [next(r for r in records if r['scene']==scene and r['mode']==mode and r['strategy']==label)
                   for label in ['fresnel','sqrt']]
            cells.append(f'<td>{(b["rmse"]/a["rmse"]-1)*100:+.1f}%</td>'
                         f'<td>{a["contrast_recovery"]*100:.1f}% → {b["contrast_recovery"]*100:.1f}%</td>'
                         f'<td>{a["frame_ms_median"]:.3f} → {b["frame_ms_median"]:.3f}</td>')
        drift=next(r['high_spp_mean_drift'] for r in records if r['scene']==scene)
        table.append(f'<tr><td>{scene}</td>{"".join(cells)}<td>{drift*100:+.3f}%</td></tr>')
    html = '''<!doctype html><html lang="zh"><meta charset="utf-8"><title>Delta 平方根采样对照</title>
<style>body{font:15px/1.7 system-ui;max-width:1400px;margin:36px auto;padding:0 20px;color:#243140}
table{border-collapse:collapse;width:100%;font-size:13px}th,td{padding:9px;border:1px solid #d5dce5;text-align:right}td:first-child{text-align:left}
th{background:#edf2f8}img{width:100%;margin:16px 0}code{background:#edf2f8;padding:2px 5px}a{color:#2368b2}</style>
<h1>所有深度 delta T/R：Fresnel 与平方根提案</h1>
<p>策略为 qR=√(r/(r+t))，qT=(t/(r+t))/(1+qR)。物理响应、eta 修正、吸收和介质切换保持不变，逐样本补偿 response/pdf。
薄片使用完整吸收及内反射级数的条件能量。单一分支、IOR 匹配、全反射保留确定概率。保留原有轮盘赌与 64 跳安全兜底。</p>
<p>RTX 4090；192×128；同场景、相机、材质、PBRT 六波长、四个种子 101/313/577/853。
质量使用 32 spp／32 RR 帧；两策略分别生成 4096 spp 的 PT 参考，RMSE 统一对照旧策略参考。
耗时独立串行测量，每个种子 256 帧，表中为四次的每帧墙钟中位数，含等待及 RR，排除会话初始化。
未锁 GPU 时钟，小分辨率容易受调度与 CPU 提交开销影响，不据此推算游戏帧率。</p>
<p>RMSE 变化为正表示变差。对比度恢复用参考图亮／暗四分位区域的平均亮度差归一化，100% 为参考值。
各夹具仅开放对应反射或透射光源，图案包含多次镜面及漫反射路径；连续三层玻璃共有六个介电界面。
全深度重分配能改善弱反射的 RR 重建，也会让连续透射的权重积累、增加原始 PT 方差。</p>
<table><tr><th rowspan="2">夹具</th><th colspan="3">PT</th><th colspan="3">RR</th><th rowspan="2">4096 spp 均值漂移</th></tr>
<tr><th>RMSE 变化</th><th>对比度恢复</th><th>ms/帧</th><th>RMSE 变化</th><th>对比度恢复</th><th>ms/帧</th></tr>'''
    html += ''.join(table) + '''</table><h2>反射</h2><img src="reflection.png"><h2>透射</h2><img src="transmission.png">
<p>预览采用每行相同曝光与灰度显示映射，不是游戏 DRT 输出。原始 HDR 文件保存在 fresnel/ 与 sqrt/ 目录，
完整统计见 <a href="metrics.csv">metrics.csv</a> 与 <a href="analysis.json">analysis.json</a>；运行记录为各目录的 runs.csv。</p></html>'''
    (root/'report.html').write_text(html, encoding='utf-8')
    print(root/'report.html')
    for scene in scenes:
        pair=[r for r in records if r['scene']==scene and r['mode']=='rr']
        print(scene, 'RR RMSE change', f'{100*(pair[1]["rmse"]/pair[0]["rmse"]-1):+.1f}%')


if __name__ == '__main__':
    main()
