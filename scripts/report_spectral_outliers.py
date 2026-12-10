"""对通道复测应用共同的高影响像素掩码；保留全图指标及阈值敏感性，不修改原 EXR。"""
import argparse
import base64
import csv
import io
import json
from pathlib import Path
import statistics

import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt
import numpy as np
from PIL import Image

from bench_spectral_sweep import sha
from report_spectral_sweep import read, lab


def main():
    """按视角跨通道/预算/种子取掩码并集，同一位置对所有候选与参考统一排除。"""
    parser=argparse.ArgumentParser(__doc__)
    parser.add_argument('--out',type=Path,required=True)
    args=parser.parse_args()
    root=args.out.resolve()
    out=root/'filtered'
    out.mkdir(exist_ok=True)
    runs=json.loads((root/'runs.json').read_text(encoding='utf8'))
    original=json.loads((root/'analysis.json').read_text(encoding='utf8'))
    assert runs['complete']
    # 每像素占某张完整图 RGB 平方误差的比例；默认 10%，另报告更严格/更宽松阈值。
    modes=[('full',None),('share25',.25),('share10',.10),('share1',.01)]
    raw,summary,scenes=[],[],{}
    validation=[]
    inputs={}
    for scene in runs['scenes']:
        reference_path=Path(original['references'][scene]['path'])
        reference=read(reference_path)
        inputs[str(reference_path)]=sha(reference_path)
        exposure=original['references'][scene]['exposure']
        ref_lab=lab(reference*exposure)[...,1:]
        height,width=reference.shape[:2]
        score=np.zeros((height,width),dtype=np.float64)
        events=[]

        def inspect(candidate,truth,label):
            energy=np.mean((candidate-truth)**2,axis=-1)
            total=float(energy.sum())
            if total==0:
                return
            share=energy/total
            np.maximum(score,share,out=score)
            for y,x in np.argwhere(share>=.01):
                events.append(dict(source=label,x=int(x),y=int(y),share=float(share[y,x]),
                                   candidate_rgb=candidate[y,x].tolist(),reference_rgb=truth[y,x].tolist()))

        groups=[r for r in runs['runs'] if r['scene']==scene and r['kind']=='equal-time']
        for run in groups:
            for capture in run['images']:
                assert sha(Path(capture['path']))==capture['sha256']
                inputs[capture['path']]=capture['sha256']
                inspect(read(capture['path']),reference,f'{run["variant"]}/{capture["budget_ms"]}ms/seed{capture["seed"]}')
        ref_run=next(r for r in runs['runs'] if r['scene']==scene and r['kind']=='reference')
        refs=[]
        for capture in ref_run['images']:
            assert sha(Path(capture['path']))==capture['sha256']
            inputs[capture['path']]=capture['sha256']
            refs.append(read(capture['path']))
        inspect(refs[0],refs[1],'independent-reference-pair')
        cross=next(r for r in runs['runs'] if r['scene']==scene and r['kind']=='cross-reference')['images'][0]
        assert sha(Path(cross['path']))==cross['sha256']
        inputs[cross['path']]=cross['sha256']
        inspect(read(cross['path']),reference,'cross-reference')
        masks={name:np.ones((height,width),dtype=bool) if cut is None else score<cut for name,cut in modes}
        descriptions={}
        for name,cut in modes:
            keep=masks[name]
            coords=[]
            for y,x in np.argwhere(~keep):
                event=max((e for e in events if e['x']==x and e['y']==y),key=lambda e:e['share'])
                coords.append(event)
            descriptions[name]=dict(threshold=cut,removed_pixels=int((~keep).sum()),
                                     removed_fraction=float((~keep).mean()),coordinates=coords,
                                     reference_rgb_noise_floor=float(np.sqrt(np.mean((refs[0][keep]-refs[1][keep])**2))/2))
            if cut is not None:
                Image.fromarray(np.uint8(~keep)*255).save(out/f'{scene}-{name}-mask.png')
        scenes[scene]=dict(exposure=exposure,width=width,height=height,masks=descriptions)
        ref_energy=np.mean((refs[0]-refs[1])**2,axis=-1)
        del refs,ref_energy
        for run in groups:
            for budget in runs['budgets_ms']:
                captures=[i for i in run['images'] if i['budget_ms']==budget]
                mean=np.zeros((height,width,2),dtype=np.float64)
                m2=np.zeros_like(mean)
                per_mode={name:[] for name,_ in modes}
                for k,capture in enumerate(captures):
                    candidate=read(capture['path'])
                    energy=np.mean((candidate-reference)**2,axis=-1)
                    ab=lab(candidate*exposure)[...,1:]
                    delta=ab-mean
                    mean+=delta/(k+1)
                    m2+=delta*(ab-mean)
                    ab_energy=np.sum((ab-ref_lab)**2,axis=-1)
                    for name,_ in modes:
                        keep=masks[name]
                        values=dict(rgb_rmse=float(np.sqrt(np.mean(energy[keep]))),
                                    ok_ab_rmse=float(np.sqrt(np.mean(ab_energy[keep]))))
                        per_mode[name].append(values)
                        raw.append(dict(scene=scene,channels=int(run['variant'].split('-')[1]),budget_ms=budget,
                                        mode=name,seed=capture['seed'],**values))
                variance=np.sum(m2,axis=-1)/(len(captures)-1)
                old=next(r for r in original['summaries'] if (r['scene'],r['variant'],r['budget_ms'])==(scene,run['variant'],budget))
                for name,cut in modes:
                    values=per_mode[name]
                    keep=masks[name]
                    row=dict(scene=scene,channels=old['channels'],budget_ms=budget,mode=name,threshold=cut,
                             removed_pixels=descriptions[name]['removed_pixels'],
                             rgb_rmse=statistics.mean(v['rgb_rmse'] for v in values),
                             rgb_rmse_min=min(v['rgb_rmse'] for v in values),rgb_rmse_max=max(v['rgb_rmse'] for v in values),
                             ok_ab_rmse=statistics.mean(v['ok_ab_rmse'] for v in values),
                             ok_ab_sigma=float(np.sqrt(np.mean(variance[keep]))),
                             ms_per_spp=old['ms_per_spp'],spp=old['spp'],elapsed_ms=old['elapsed_ms'])
                    summary.append(row)
                    if name=='full':
                        for field in ['rgb_rmse','ok_ab_rmse','ok_ab_sigma']:
                            assert abs(row[field]-old[field])<1e-10,(scene,old['channels'],budget,field,row[field],old[field])
                        validation.append(dict(scene=scene,channels=old['channels'],budget_ms=budget,unmaskedMatchesRust=True))
            print('computed',scene,run['variant'],flush=True)
        print('mask sizes',scene,{k:v['removed_pixels'] for k,v in descriptions.items()},flush=True)

    for name,rows in [('summary.csv',summary),('metrics.csv',raw)]:
        with (out/name).open('w',newline='',encoding='utf8') as f:
            writer=csv.DictWriter(f,fieldnames=list(rows[0]));writer.writeheader();writer.writerows(rows)
    result=dict(primary='share10',definition='Per-view union of pixels contributing >= threshold of total RGB squared error in any candidate, independent-reference difference, or cross-reference error. Fixed across all channels, budgets and seeds. No pixel dilation.',
                scenes=scenes,summary=summary,validation=validation,inputSha256=inputs)
    (out/'analysis.json').write_text(json.dumps(result,ensure_ascii=False,indent=2),encoding='utf8')
    figures=[]
    for field,title,scale in [('rgb_rmse','1000 ms: linear RGB RMSE',1),('ok_ab_sigma','1000 ms: Oklab chromatic noise (x100)',100)]:
        fig,axes=plt.subplots(1,2,figsize=(12,4),layout='constrained')
        for axis,scene in zip(axes,runs['scenes']):
            for mode,label in [('full','all pixels'),('share25','exclude >=25% share'),('share10','exclude >=10% share'),('share1','exclude >=1% share')]:
                rows=sorted([r for r in summary if (r['scene'],r['budget_ms'],r['mode'])==(scene,1000,mode)],key=lambda r:r['channels'])
                axis.plot([r['channels'] for r in rows],[r[field]*scale for r in rows],'-o',label=label)
            axis.set(title=scene,xlabel='channels',xticks=list(range(3,9)))
            axis.grid(alpha=.25);axis.legend(fontsize=8)
            if field=='rgb_rmse':axis.set_yscale('log')
        fig.suptitle(title)
        fig.savefig(out/f'{field}.png',dpi=150)
        buffer=io.BytesIO();fig.savefig(buffer,format='png',dpi=150);plt.close(fig)
        figures.append('<img src="data:image/png;base64,'+base64.b64encode(buffer.getvalue()).decode()+'">')
    table=''
    for scene in runs['scenes']:
        for n in range(3,9):
            a=next(r for r in summary if (r['scene'],r['budget_ms'],r['channels'],r['mode'])==(scene,1000,n,'full'))
            b=next(r for r in summary if (r['scene'],r['budget_ms'],r['channels'],r['mode'])==(scene,1000,n,'share10'))
            table+=f'<tr><td>{scene}</td><td>{n}</td><td>{a["rgb_rmse"]:.7g}</td><td>{b["rgb_rmse"]:.7g}</td><td>{100*a["ok_ab_sigma"]:.5f}</td><td>{100*b["ok_ab_sigma"]:.5f}</td><td>{b["rgb_rmse_min"]:.6g}–{b["rgb_rmse_max"]:.6g}</td></tr>'
    mask_table=''
    for scene,s in scenes.items():
        for name,cut in modes[1:]:
            d=s['masks'][name]
            xy='; '.join(f'({e["x"]},{e["y"]})' for e in d['coordinates']) or 'none'
            mask_table+=f'<tr><td>{scene}</td><td>{100*cut:g}%</td><td>{d["removed_pixels"]} / {s["width"]*s["height"]}</td><td>{100*d["removed_fraction"]:.6f}%</td><td>{d["reference_rgb_noise_floor"]:.7g}</td><td>{xy}</td></tr>'
    full_table=''
    for r in sorted(summary,key=lambda r:(r['scene'],r['budget_ms'],r['channels'],r['mode'])):
        full_table+=f'<tr><td>{r["scene"]}</td><td>{r["budget_ms"]}</td><td>{r["channels"]}</td><td>{r["mode"]}</td><td>{r["rgb_rmse"]:.7g}</td><td>{100*r["ok_ab_sigma"]:.5f}</td></tr>'
    document='''<!doctype html><html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>1080p 共同掩码：排除高亮异常像素</title><style>body{font:15px/1.7 system-ui,"Microsoft YaHei",sans-serif;background:#eef2f7;color:#18283c}main{max-width:1400px;margin:auto;padding:20px}header{background:#142d49;color:white;padding:25px;border-radius:12px}section{background:white;padding:22px;margin:20px 0;border-radius:12px}table{border-collapse:collapse;width:100%;font-variant-numeric:tabular-nums;font-size:13px}td,th{padding:8px;text-align:right;border-bottom:1px solid #dfe6ee}td:first-child{text-align:left}th{background:#edf2f8}img{max-width:100%}.scroll{overflow:auto}.note{background:#fff4e6;padding:12px;border-left:4px solid #c7812e}</style><main>
<header><h1>排除高影响像素后的 3–8 通道比较</h1><p>1920×1080 · PBRT · 同一批原始 EXR，不重渲染、不改曝光与耗时</p></header>
<section><h2>1000 ms：原始 / 共同掩码</h2><p>彩噪为 Oklab σab×100。主结果按10%平方误差占比阈值建立每视角的共同掩码。</p><div class="scroll"><table><tr><th>视角</th><th>通道</th><th>原始 RMSE</th><th>剔除后 RMSE</th><th>原始彩噪</th><th>剔除后彩噪</th><th>剔除后RMSE种子范围</th></tr>@@TABLE@@</table></div></section>
<section><h2>如何选择排除位置</h2><p>对每张图计算 e(p)=mean_RGB((candidate−reference)²)，若 e(p)/sum(e)≥阈值，标记该坐标。参考两份独立8k的差、PBRT跨策略参考误差也参与标记，避免忽略参考本身的异常。对所有通道、所有50/200/1000 ms预算、所有8个种子取并集。一个视角得到一张固定掩码，所有方法和参考统一使用相同保留位置；不按每张图单独裁剪，不扩张邻域。分母采用实际保留像素数。</p><p>主阈值预设为10%；25%更保守，1%更宽松，用来检查结论敏感性。坐标为原始EXR左上原点。参考噪声尺度仍用独立参考差RMSE/2，在同一掩码下重算。</p><div class="scroll"><table><tr><th>视角</th><th>阈值</th><th>移除像素</th><th>比例</th><th>参考RGB噪声尺度</th><th>坐标</th></tr>@@MASKS@@</table></div><p class="note">这是排除高影响尾部后的条件诊断，不是完整画面的RMSE，也不能据此认定这些高亮一定是数值错误。真实蒙特卡洛firefly同样属于算法的尾部风险；原始指标和EXR完整保留。</p></section>
<section><h2>阈值敏感性</h2>@@FIGURES@@</section><section><h2>全部预算</h2><div class="scroll"><table><tr><th>视角</th><th>预算ms</th><th>通道</th><th>掩码</th><th>RGB RMSE</th><th>彩噪×100</th></tr>@@FULL@@</table></div></section>
<section><h2>复现与验证</h2><p>使用与Rust分析工具相同的RGB/Oklab公式及K−1种子方差。所有36组未掩码指标与原Rust输出核对，RGB RMSE、OKab RMSE、σab绝对差均小于1e−10。固定原曝光，RMSE按8次单图RMSE取均值，彩噪按逐像素种子方差汇总。输入哈希、掩码坐标及敏感性数据见<a href="analysis.json">analysis.json</a>，另有<a href="summary.csv">汇总CSV</a>与<a href="metrics.csv">逐次CSV</a>。<a href="../report.html">原始全图报告</a>保持不变。</p></section></main></html>'''
    for key,value in dict(TABLE=table,MASKS=mask_table,FIGURES=''.join(figures),FULL=full_table).items():
        document=document.replace('@@'+key+'@@',value)
    assert '@@' not in document
    (out/'report.html').write_text(document,encoding='utf8')
    print('report',out/'report.html',flush=True)
    print(json.dumps([r for r in summary if r['budget_ms']==1000 and r['mode']=='share10'],indent=2),flush=True)


if __name__=='__main__':
    main()
