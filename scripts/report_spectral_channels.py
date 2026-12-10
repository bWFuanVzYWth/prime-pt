"""汇总 PBRT 3–8 通道的实际等预算 RMSE、Oklab 彩噪及耗时，输出自包含 HTML。"""
import argparse
import csv
import html
import io
import json
from pathlib import Path
import statistics
import subprocess

import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt
import numpy as np
import OpenEXR
from PIL import Image

from bench_spectral_sweep import sha
from report_spectral_sweep import png, read


def main():
    """正式指标复用 Rust 工具；保留极端像素，曝光仅由每个视角的参考图确定。"""
    parser = argparse.ArgumentParser(__doc__)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--tool',type=Path,default=Path('../laser-engine/target/release/render_analysis.exe'))
    args = parser.parse_args()
    out, tool = args.out.resolve(), args.tool.resolve()
    runs = json.loads((out/'runs.json').read_text(encoding='utf8'))
    atmosphere_nodes=runs.get('atmosphere_nodes_nm', [430,450,490,550,570,610,650,670])
    if not runs.get('complete'):
        raise RuntimeError('benchmark incomplete')
    cache_path = out/'metric-cache.json'
    cache = json.loads(cache_path.read_text()) if cache_path.exists() else {}
    tool_hash = sha(tool)

    def metric(command, inputs):
        key = json.dumps([tool_hash,list(map(str,command)),[sha(Path(p)) for p in inputs]])
        if key not in cache:
            result = subprocess.run([str(tool),*map(str,command)],capture_output=True,text=True,check=True)
            cache[key] = {k: float(v) if v else None for k,v in next(csv.DictReader(io.StringIO(result.stdout))).items()}
        return cache[key]

    def compare(reference,candidate,exposure):
        return metric(['oklab',reference,candidate,'--exposure',exposure],[reference,candidate])

    def display(a,exposure):
        a = np.clip(a*exposure,0,1)
        a = np.round(255*np.where(a <= .0031308,12.92*a,1.055*a**(1/2.4)-.055)).astype(np.uint8)
        image = Image.fromarray(a)
        image.thumbnail((640,360))
        return png(np.asarray(image))

    raw, summaries, references, galleries = [], [], {}, {}
    for scene in runs['scenes']:
        source = next(r for r in runs['runs'] if r['scene']==scene and r['kind']=='reference')
        high = [i for i in source['images'] if i['spp']==8192]
        assert len(high)==2
        for image in source['images']:
            assert sha(Path(image['path']))==image['sha256']
        reference = np.mean([read(i['path']) for i in high],axis=0)
        ref_path = out/scene/'reference-mean.exr'
        OpenEXR.File({'compression':OpenEXR.ZIP_COMPRESSION},{'RGB':reference.astype(np.float32)}).write(str(ref_path))
        y = reference @ np.array([.2126,.7152,.0722])
        exposure = .8/float(np.percentile(y[y>0],95))
        cross = next(r for r in runs['runs'] if r['scene']==scene and r['kind']=='cross-reference')['images'][0]
        assert sha(Path(cross['path']))==cross['sha256']
        references[scene] = dict(path=str(ref_path),sha256=sha(ref_path),exposure=exposure,
                                 seed_difference=compare(high[0]['path'],high[1]['path'],exposure),
                                 cross=compare(ref_path,cross['path'],exposure))
        galleries[(scene,'reference')] = display(reference,exposure)
        for run in [r for r in runs['runs'] if r['scene']==scene and r['kind']=='equal-time']:
            for budget in runs['budgets_ms']:
                captures = [i for i in run['images'] if i['budget_ms']==budget]
                assert len(captures)==len(runs['seeds'])
                measured = []
                for image in captures:
                    assert sha(Path(image['path']))==image['sha256']
                    m = compare(ref_path,image['path'],exposure)
                    candidate = read(image['path'])
                    energy = np.mean((candidate-reference)**2,axis=2)
                    py,px = np.unravel_index(energy.argmax(),energy.shape)
                    row = dict(scene=scene,variant=run['variant'],channels=int(run['variant'].split('-')[1]),
                               **image,**m,peak_energy_fraction=float(energy.max()/energy.sum()) if energy.sum() else 0.,
                               peak_x=int(px),peak_y=int(py))
                    raw.append(row)
                    measured.append(row)
                    if budget==max(runs['budgets_ms']) and image['seed']==runs['seeds'][0]:
                        galleries[(scene,run['variant'])] = display(candidate,exposure)
                noise = metric(['oklab-noise',ref_path,*[i['path'] for i in captures],'--exposure',exposure],
                               [ref_path,*[i['path'] for i in captures]])
                row = dict(scene=scene,variant=run['variant'],channels=int(run['variant'].split('-')[1]),budget_ms=budget,**noise)
                for k in ['rgb_rmse','ok_ab_rmse','ok_l_rmse','dark_rgb_rmse','dark_ok_ab_rmse','spp','elapsed_ms']:
                    values = [m[k] for m in measured if m[k] is not None]
                    row[k] = statistics.mean(values) if values else None
                    row[k+'_min'] = min(values) if values else None
                    row[k+'_max'] = max(values) if values else None
                    row[k+'_sd'] = statistics.stdev(values) if len(values)>1 else None
                timing = next(r for r in runs['runs'] if r['scene']==scene and r['variant']==run['variant'] and r['kind']=='timing')
                times = [i['elapsed_ms']/i['spp'] for i in timing['images']]
                row.update(ms_per_spp=statistics.median(times),ms_per_spp_min=min(times),ms_per_spp_max=max(times))
                summaries.append(row)
                cache_path.write_text(json.dumps(cache),encoding='utf8')
            print('analyzed',scene,run['variant'],flush=True)

    def find(scene,budget,n):
        return next(r for r in summaries if (r['scene'],r['budget_ms'],r['channels'])==(scene,budget,n))

    rankings=[]
    for scene in runs['scenes']:
        for budget in runs['budgets_ms']:
            group=[r for r in summaries if (r['scene'],r['budget_ms'])==(scene,budget)]
            rankings.append(dict(scene=scene,budget_ms=budget,
                                  rmse_winner=min(group,key=lambda r:r['rgb_rmse'])['channels'],
                                  chroma_noise_winner=min(group,key=lambda r:r['ok_ab_sigma'])['channels']))
    drift={}
    for scene in runs['scenes']:
        rows=[r for r in runs['runs'] if r['scene']==scene and r['kind'] in ['drift-start','drift-end']]
        times={r['kind']:statistics.median(i['elapsed_ms']/i['spp'] for i in r['images']) for r in rows}
        drift[scene]={**times,'change_pct':100*(times['drift-end']/times['drift-start']-1)}
        floor=references[scene]['seed_difference']['rgb_rmse']/2
        references[scene]['estimated_rgb_noise_floor']=floor
        references[scene]['noise_floor_fraction_of_best_1000ms_rmse']=floor/min(
            r['rgb_rmse'] for r in summaries if r['scene']==scene and r['budget_ms']==1000)
    for name,rows in [('metrics.csv',raw),('summary.csv',summaries)]:
        with (out/name).open('w',newline='',encoding='utf8') as f:
            writer=csv.DictWriter(f,fieldnames=list(rows[0]));writer.writeheader();writer.writerows(rows)
    analysis=dict(references=references,rankings=rankings,drift=drift,summaries=summaries,
                   measurement='Direct equal wall-clock budgets, raw linear BT.709 EXR, no RR/fog/bloom; setup/warmup/readback excluded; complete samples and fence waits included',
                   commits=runs['commits'],extent=runs['extent'])
    (out/'analysis.json').write_text(json.dumps(analysis,ensure_ascii=False,indent=2),encoding='utf8')
    figures=[]
    for key,title,scale in [('rgb_rmse','Equal-time linear RGB RMSE',1),('ok_ab_sigma','Equal-time Oklab chromatic noise',100),
                            ('dark_ok_ab_sigma','Equal-time dark chromatic noise',100),('ms_per_spp','Measured time per spp',1)]:
        fig,axes=plt.subplots(1,2,figsize=(12,4.2),layout='constrained')
        for axis,scene in zip(axes,runs['scenes']):
            budgets = runs['budgets_ms'] if key!='ms_per_spp' else [runs['budgets_ms'][0]]
            for budget in budgets:
                rows=sorted([r for r in summaries if (r['scene'],r['budget_ms'])==(scene,budget)],key=lambda r:r['channels'])
                axis.plot([r['channels'] for r in rows],[(r[key] or np.nan)*scale for r in rows],'-o',label=f'{budget} ms' if key!='ms_per_spp' else 'median of 3 x 128 spp')
            axis.set(title=scene,xlabel='spectral channels',xticks=list(range(3,9)))
            axis.grid(alpha=.25);axis.legend()
            if key not in ['ms_per_spp']:
                axis.set_yscale('log')
        fig.suptitle(title+(' (x100)' if scale==100 else ''))
        filename=out/f'{key}.png';fig.savefig(filename,dpi=150)
        buffer=io.BytesIO();fig.savefig(buffer,format='png',dpi=150);plt.close(fig)
        import base64
        figures.append('<figure><img src="data:image/png;base64,'+base64.b64encode(buffer.getvalue()).decode()+'"><figcaption>'+title+'</figcaption></figure>')

    main_rows=''
    budget=max(runs['budgets_ms'])
    for scene in runs['scenes']:
        base=find(scene,budget,6)
        for n in range(3,9):
            r=find(scene,budget,n)
            main_rows+=f'<tr><td>{scene}</td><td>{n}</td><td>{r["rgb_rmse"]:.7g}</td><td>{100*r["ok_ab_sigma"]:.5f}</td><td>{100*(r["rgb_rmse"]/base["rgb_rmse"]-1):+.1f}%</td><td>{100*(r["ok_ab_sigma"]/base["ok_ab_sigma"]-1):+.1f}%</td><td>{r["spp"]:.1f}</td><td>{r["ms_per_spp"]:.3f}</td></tr>'
    winners=''.join(f'<li>{r["scene"]} / {r["budget_ms"]} ms：RMSE 最低 {r["rmse_winner"]} 通道，彩噪最低 {r["chroma_noise_winner"]} 通道。</li>' for r in rankings)
    ref_rows=''
    for scene,r in references.items():
        for label,m in [('两份独立8k之差',r['seed_difference']),('PBRT8/2048 spp 跨策略检查',r['cross'])]:
            ref_rows+=f'<tr><td>{scene}</td><td>{label}</td><td>{m["rgb_rmse"]:.7g}</td><td>{100*m["ok_ab_rmse"]:.5f}</td></tr>'
    gallery=''
    for scene in runs['scenes']:
        gallery+=f'<h3>{scene}</h3><div class="gallery"><figure><img src="{galleries[(scene,"reference")]}"><figcaption>参考：独立两份8k均值</figcaption></figure>'
        for n in range(3,9):
            image=next(i for r in runs['runs'] if (r['scene'],r['kind'],r['variant'])==(scene,'equal-time',f'pbrt-{n}') for i in r['images'] if i['budget_ms']==budget and i['seed']==runs['seeds'][0])
            relative=Path(image['path']).relative_to(out).as_posix()
            gallery+=f'<figure><img src="{galleries[(scene,f"pbrt-{n}")]}"><figcaption>{n} 通道 / {budget} ms / {image["spp"]} spp / seed{image["seed"]} · <a href="{html.escape(relative)}">原始 EXR</a></figcaption></figure>'
        gallery+='</div>'
    outliers=sorted([r for r in raw if r['peak_energy_fraction']>.25],key=lambda r:r['rgb_rmse'],reverse=True)
    outlier_rows=''.join(f'<tr><td>{r["scene"]}/{r["channels"]}</td><td>{r["budget_ms"]}</td><td>{r["seed"]}</td><td>{r["rgb_rmse"]:.6g}</td><td>{100*r["peak_energy_fraction"]:.2f}%</td><td>{r["peak_x"]},{r["peak_y"]}</td></tr>' for r in outliers)
    width,height=runs['extent']
    document='''<!doctype html><html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>PBRT 3–8 通道：1080p 等时长复测</title>
<style>body{font:15px/1.7 system-ui,"Microsoft YaHei",sans-serif;background:#eef2f7;color:#18283c;margin:0}main{max-width:1400px;margin:auto;padding:24px}header{background:#142d49;color:white;padding:30px;border-radius:16px}section{background:white;padding:24px;border-radius:12px;margin-top:20px}h1{margin:0;font-size:30px}h2{margin-top:0}table{width:100%;border-collapse:collapse;font-size:13px;font-variant-numeric:tabular-nums}th,td{padding:8px;border-bottom:1px solid #dfe6ee;text-align:right;white-space:nowrap}th{background:#e8eff7;cursor:pointer}td:first-child{text-align:left}.scroll{overflow:auto}.note{border-left:4px solid #c7812e;background:#fff4e6;padding:12px}.gallery{display:grid;grid-template-columns:repeat(2,1fr);gap:16px}figure{margin:12px 0}img{display:block;max-width:100%;height:auto}figcaption,small{color:#607188;font-size:12px}select{padding:7px;margin:8px}code{background:#edf2f6;padding:2px 5px}@media(max-width:800px){main{padding:10px}section{padding:14px}.gallery{grid-template-columns:1fr}h1{font-size:24px}}</style>
<main><header><p>光谱分支 · RTX 4090 · 原始 EXR</p><h1>PBRT 3–8 通道：1080p 等时长复测</h1><p>@@EXTENT@@ · dark/open 两视角 · 50 / 200 / 1000 ms · 每组 8 个独立种子</p></header>
<section><h2>1000 ms 对比</h2><p>RMSE 为未曝光线性 RGB 误差；σab 为 Oklab 彩噪，表内乘 100。百分比相对同视角六通道，负数更低。</p><div class="scroll"><table><tr><th>视角</th><th>通道</th><th>RGB RMSE</th><th>σab×100</th><th>RMSE vs6</th><th>彩噪 vs6</th><th>完成 spp 均值</th><th>ms/spp</th></tr>@@MAIN@@</table></div><ul>@@WINNERS@@</ul><p class="note">排名为有限种子的点估计，小幅差异不等于统计显著。不同预算实际完成的整样本数不同，表中另列实际时长。没有剔除高亮异常样本或用耗时比例推算图像误差。</p></section>
<section><h2>趋势</h2>@@FIGURES@@</section>
<section><h2>完整指标</h2><label>视角<select id="scene"><option value="all">全部</option><option>dark</option><option>open</option></select></label><label>预算<select id="budget"><option value="all">全部</option><option>50</option><option>200</option><option selected>1000</option></select></label><p>点击表头排序。括号为 8 次独立实验的最小–最大；σab 是逐像素 K−1 方差汇总，不能解释为同一张图对参考的色差。</p><div class="scroll"><table id="results"><thead><tr></tr></thead><tbody></tbody></table></div></section>
<section><h2>方法与边界</h2><p>统一 PBRT SampleVisible()，3–8 通道；raygen 与环境 miss 按同一通道/策略成对编译。原生大气保持完整八节点及多重散射，太阳和 RGB 灯共用 D65，FP32，64 跳安全兜底，所有深度 sqrt T/R。离屏原始 PT 不含 DLSS RR、Guide、视距雾与显示泛光；这组结果衡量 PT 波长数，不外推为整帧或降噪后画质。</p><p>参考图全部在本次代码上重渲染：Uniform8 两份独立8,192 spp 均值，有效16,384 spp；PBRT8另做2,048 spp跨策略检查。参考每dispatch批量32个独立样本，候选每dispatch一个样本。dark/open是同一捕获的不同相机，沿用旧测试视角，但本次分辨率与渲染实现已变化，不能把旧数字当严格性能消融。</p><p>等时长直接调用50/200/1000 ms软预算；包含CPU提交与GPU围栏等待，排除建场、独立128帧预热、读回、EXR编码。每个序列另有3帧未计时预热。完整样本不可拆分，渲染器根据估计帧时提前完成最后一帧，实际时长可能低于预算。ms/spp另取三次128 spp的中位数。固定随机顺序，GPU负载串行，未锁频，记录频率/功耗/温度及前后PBRT6漂移。</p><p>σab = sqrt(mean_pixel(Var_seed(a)+Var_seed(b)))，8次独立重复实验采用K−1分母，去掉共同纹理和固定偏色；暗部由参考曝光后的Y∈[0.001,0.1)选择。曝光固定为参考正Y的P95映射至0.8，各通道共用；Oklab使用有符号立方根，不裁负值。RGB RMSE直接用未曝光线性BT.709；色度误差OKab另列，包含噪声与偏差。不同视角曝光不同，不直接比较其绝对彩噪分数。</p><p>@@DRIFT@@</p><p>提交：@@COMMITS@@。正式指标由引擎Rust <code>render_analysis oklab / oklab-noise</code> 计算。<a href="runs.json">完整命令与原始图路径</a> · <a href="summary.csv">汇总CSV</a> · <a href="metrics.csv">逐次CSV</a> · <a href="analysis.json">分析JSON</a> · <a href="shaders/variants.json">着色器与源码哈希</a>。旧720p中止批次未纳入。</p></section>
<section><h2>参考残差</h2><p>两份独立8k图像差的RMSE/2，可作为均值参考残余噪声的尺度；跨策略残差仍含候选自身噪声，不是纯偏差。</p><div class="scroll"><table><tr><th>视角</th><th>检查</th><th>RGB RMSE</th><th>OKab×100</th></tr>@@REF@@</table></div></section>
<section><h2>高亮样本</h2><p>单像素占整图平方误差超过25%的实验均保留，列在下方。空表表示这批种子没有触发该阈值，不证明不存在罕见亮点。</p><div class="scroll"><table><tr><th>视角/通道</th><th>预算ms</th><th>种子</th><th>RGB RMSE</th><th>单像素误差占比</th><th>像素坐标</th></tr>@@OUTLIERS@@</table></div></section>
<section><h2>1000 ms 原始图预览</h2><p>统一种子101、每视角固定曝光；只在预览时裁剪并转sRGB、缩至640×360，原始1920×1080浮点EXR保留在各图链接中。</p>@@GALLERY@@</section></main>
<script>const data=@@DATA@@,columns=[['scene','视角'],['budget_ms','预算ms'],['channels','通道'],['elapsed_ms','实际ms'],['spp','实际spp'],['rgb_rmse','RGB RMSE'],['ok_ab_sigma','彩噪σab×100'],['dark_ok_ab_sigma','暗部彩噪×100'],['ok_ab_rmse','OKab误差×100'],['ms_per_spp','ms/spp']];let key='channels',direction=1;function fmt(v){return v==null?'—':v!==0&&Math.abs(v)<.0001?v.toExponential(3):v.toFixed(5)}function render(){let rows=data.filter(r=>(scene.value==='all'||r.scene===scene.value)&&(budget.value==='all'||r.budget_ms===+budget.value)).sort((a,b)=>direction*(typeof a[key]==='number'?a[key]-b[key]:String(a[key]).localeCompare(String(b[key]))));document.querySelector('#results tbody').innerHTML=rows.map(r=>'<tr>'+columns.map(([k])=>{if(typeof r[k]!=='number')return '<td>'+(r[k]??'—')+'</td>';let s=k.includes('ok_')?100:1,t=fmt(r[k]*s);if(k+'_min'in r)t+='<br><small>('+fmt(r[k+'_min']*s)+'–'+fmt(r[k+'_max']*s)+')</small>';return '<td>'+t+'</td>'}).join('')+'</tr>').join('')}const scene=document.getElementById('scene'),budget=document.getElementById('budget');document.querySelector('#results thead tr').innerHTML=columns.map(([k,t])=>'<th data-key="'+k+'">'+t+'</th>').join('');document.querySelectorAll('th[data-key]').forEach(t=>t.onclick=()=>{direction=key===t.dataset.key?-direction:1;key=t.dataset.key;render()});scene.onchange=budget.onchange=render;render();</script></html>'''
    caveats='<p class="note">dark 的 RMSE 存在单像素贡献超过99%平方误差的高亮样本，所有样本均保留；不能把有限种子的最低 RMSE 直接解释为稳定画质排名。'
    caveats+='；'.join(f'{s} 的均值参考 RGB 噪声尺度估计约 {r["estimated_rgb_noise_floor"]:.6g}' for s,r in references.items())
    caveats+='。彩噪σab由候选种子间方差直接计算，不减参考图；参考残噪不直接进入其方差。</p>'
    document=document.replace('<section><h2>1000 ms 对比</h2>','<section><h2>1000 ms 对比</h2>'+caveats)
    fragments=dict(EXTENT=f'{width}×{height}',MAIN=main_rows,WINNERS=winners,FIGURES=''.join(figures),DATA=json.dumps(summaries),
                   DRIFT='；'.join(f'{s} 的 PBRT6 前后 ms/spp：{d["drift-start"]:.4f}→{d["drift-end"]:.4f}（{d["change_pct"]:+.2f}%）' for s,d in drift.items()),
                   COMMITS=html.escape(str(runs['commits'])),REF=ref_rows,OUTLIERS=outlier_rows,GALLERY=gallery)
    document=document.replace('原生大气保持完整八节点及多重散射',f'原生大气保持完整{len(atmosphere_nodes)}节点（'+ '/'.join(map(str,atmosphere_nodes))+' nm）及多重散射')
    for key,value in fragments.items():
        document=document.replace('@@'+key+'@@',value)
    assert '@@' not in document
    (out/'report.html').write_text(document,encoding='utf8')
    print('HTML report:',out/'report.html',flush=True)


if __name__=='__main__':
    main()
