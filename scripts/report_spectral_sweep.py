"""比较共享XYZ、AP0整组与混合结构；等spp及直接等预算重复实验，生成自包含HTML。"""
import argparse
import base64
import csv
import hashlib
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

COLORS={'uniform':'#2878ba','pbrt':'#df7a25','xyz':'#944fc2','ap0mix':'#199878','triplet':'#d44865'}
LABELS={'uniform':'Uniform','pbrt':'PBRT','xyz':'XYZ-norm','ap0mix':'AP0-Mix XYZ','triplet':'AP0 triplets'}


def read(path):
    """读取未裁剪浮点RGB，并拒绝非有限结果。"""
    with OpenEXR.File(str(path)) as f:
        a=f.channels()['RGB'].pixels.astype(np.float64)
    if not np.isfinite(a).all():
        raise ValueError('non-finite pixels: '+str(path))
    return a


def png(a):
    """嵌入PNG，不依赖外部资源。"""
    b=io.BytesIO()
    Image.fromarray(a.astype(np.uint8)).save(b,format='PNG')
    return 'data:image/png;base64,'+base64.b64encode(b.getvalue()).decode()


def preview(a,exposure):
    """显示预览才裁剪，正式指标始终使用原EXR。"""
    a=np.clip(a*exposure,0,1)
    return png(np.round(255*np.where(a<=.0031308,12.92*a,1.055*a**(1/2.4)-.055)))


def lab(a):
    """热图用相同Oklab矩阵；正式统计调用Rust工具。"""
    A=np.array([[.4122214708,.5363325363,.0514459929],[.2119034982,.6806995451,.1073969566],[.0883024619,.2817188376,.6299787005]])
    B=np.array([[.2104542553,.7936177850,-.0040720468],[1.9779984951,-2.4285922050,.4505937099],[.0259040371,.7827717662,-.8086757660]])
    return np.cbrt(a@A.T)@B.T


def flat_xyz_variance(folder):
    """独立1nm表与32点/nm中点积分验证平坦光谱目标，不混入路径或Oklab。"""
    path=Path(__file__).resolve().parents[2]/'laser-engine/crates/color/data/cie1931_d65.f64le'
    d=np.fromfile(path,dtype='<f8').reshape(471,4);nm=np.arange(360.,831.)
    c=d[:,:3]/np.trapezoid(d[:,1],nm)
    white=np.trapezoid(d[:,:3]*d[:,3,None],nm,axis=0);white/=white[1]
    P=np.array([[.7347/.2653,0,.0001/-.077],[1,1,1],[(1-.7347-.2653)/.2653,0,(1-.0001+.077)/-.077]])
    M=P@np.diag(np.linalg.solve(P,white));r=np.maximum(d[:,:3]@np.linalg.inv(M).T,0)
    q=r/np.trapezoid(r,nm,axis=0)
    norm=np.linalg.norm(c,axis=1)
    pdfs={'uniform':np.ones(471)/470,'pbrt':.0039398042/np.cosh(.0072*(nm-538))**2,
          'xyz':norm/np.trapezoid(norm,nm),'ap0mix':q.mean(axis=1)}
    x=360+(np.arange(470*32)+.5)/32
    ci=np.column_stack([np.interp(x,nm,c[:,k]) for k in range(3)]);C=np.trapezoid(c,nm,axis=0)
    rows=[]
    for name,pdf in pdfs.items():
        density=np.interp(x,nm,pdf) if name!='pbrt' else .0039398042/np.cosh(.0072*(x-538))**2
        rows.append({'strategy':name,'sum_xyz_variance':float(np.mean(np.sum(ci*ci,axis=1)/density)*470-np.dot(C,C))})
    assert min(rows,key=lambda r:r['sum_xyz_variance'])['strategy']=='xyz'
    result={'assumptions':'flat L=1; independent single wavelength; XYZ normalized by CIE Y integral; 32 midpoint samples/nm; no path, stratification or Oklab','rows':rows}
    (folder/'flat-xyz-variance.json').write_text(json.dumps(result,indent=2),encoding='utf-8')
    return ''.join(f"<tr><td>{LABELS[r['strategy']]}</td><td>{r['sum_xyz_variance']:.7f}</td></tr>" for r in rows)


def main():
    """完整性、原始数据与测量口径先于排名，预算实验按实际完成样本记录。"""
    p=argparse.ArgumentParser(__doc__)
    p.add_argument('--out',type=Path,required=True)
    p.add_argument('--tool',type=Path,default=Path('../laser-engine/target/release/render_analysis.exe'))
    args=p.parse_args()
    folder=args.out.resolve(); tool=args.tool.resolve()
    runs=json.loads((folder/'runs.json').read_text(encoding='utf-8'))
    if not runs.get('complete'):
        raise RuntimeError('benchmark incomplete')
    variants=runs['variants']
    cache_path=folder/'metric-cache.json'
    cache=json.loads(cache_path.read_text()) if cache_path.exists() else {}
    tool_hash=hashlib.sha256(tool.read_bytes()).hexdigest()

    def measure(command):
        key=hashlib.sha256(json.dumps([tool_hash,*command]).encode()).hexdigest()
        if key not in cache:
            result=subprocess.run([str(tool),*command],capture_output=True,text=True,check=True)
            cache[key]={k:float(v) if v else None for k,v in next(csv.DictReader(io.StringIO(result.stdout))).items()}
        return cache[key]

    def metric(ref,path,exposure):
        return measure(['oklab',str(ref),str(path),'--exposure',str(exposure)])

    def noise(ref,paths,exposure):
        return measure(['oklab-noise',str(ref),*map(str,paths),'--exposure',str(exposure)])

    raw=[]; summaries=[]; references={}; images={}
    timing={(r['scene'],r['variant']):r for r in runs['runs'] if r['kind']=='timing'}
    for scene in runs['scenes']:
        source=next(r for r in runs['runs'] if r['scene']==scene and r['kind']=='reference')
        high=[r for r in source['images'] if r['spp']==16384]
        low=[r for r in source['images'] if r['spp']==8192]
        ref=np.mean([read(r['path']) for r in high],axis=0)
        prefix=np.mean([read(r['path']) for r in low],axis=0)
        refpath=folder/scene/'reference-mean.exr'
        lowpath=folder/scene/'reference-prefix-mean.exr'
        for path,a in [(refpath,ref),(lowpath,prefix)]:
            OpenEXR.File({'compression':OpenEXR.ZIP_COMPRESSION},{'RGB':a.astype(np.float32)}).write(str(path))
        y=ref@np.array([.2126,.7152,.0722]); exposure=.8/float(np.percentile(y[y>0],95))
        references[scene]={'exposure':exposure,'path':str(refpath),'prefix':metric(refpath,lowpath,exposure),
                           'seed_difference':metric(high[0]['path'],high[1]['path'],exposure),
                           'cross_strategy':{r['variant']:metric(refpath,r['images'][0]['path'],exposure)
                             for r in runs['runs'] if r['scene']==scene and r['kind']=='cross-reference'}}
        images[(scene,'reference')]=preview(ref,exposure)
        for run in [r for r in runs['runs'] if r['scene']==scene and r['kind'] in ['quality','equal-time']]:
            strategy,n=run['variant'].split('-')
            counts=runs['quality_spp'] if run['kind']=='quality' else runs['time_budgets_ms']
            for count in counts:
                captures=[r for r in run['images'] if (r['spp'] if run['kind']=='quality' else r['budget_ms'])==count]
                assert len(captures)==len(runs['quality_seeds'])
                measured=[]
                for capture in captures:
                    m=metric(refpath,capture['path'],exposure)
                    a=read(capture['path']); energy=np.mean((a-ref)**2,axis=2)
                    py,px=np.unravel_index(energy.argmax(),energy.shape)
                    row={'scene':scene,'kind':run['kind'],'strategy':strategy,'channels':int(n),'count':count,
                         'seed':capture['seed'],'spp':capture['spp'],'elapsed_ms':capture['elapsed_ms'],**m,
                         'rgb_peak_energy_fraction':float(energy.max()/energy.sum()) if energy.sum() else 0.,
                         'peak_x':int(px),'peak_y':int(py),'path':capture['path']}
                    measured.append(row); raw.append(row)
                r={'scene':scene,'kind':run['kind'],'strategy':strategy,'channels':int(n),'count':count,
                   'variant':run['variant'],**noise(refpath,[c['path'] for c in captures],exposure)}
                for key in ['rgb_rmse','ok_ab_rmse','ok_l_rmse','ok_ab_p95','ok_ab_p99','dark_ok_ab_rmse','spp','elapsed_ms']:
                    vals=[v[key] for v in measured if v[key] is not None]
                    r[key]=statistics.mean(vals) if vals else None
                    r[key+'_min']=min(vals) if vals else None
                    r[key+'_max']=max(vals) if vals else None
                    r[key+'_sd']=statistics.stdev(vals) if len(vals)>1 else None
                times=[i['elapsed_ms']/i['spp'] for i in timing[(scene,run['variant'])]['images']]
                r.update(ms_per_spp=statistics.median(times),timing_min=min(times),timing_max=max(times),ms_per_spp_min=min(times),ms_per_spp_max=max(times))
                summaries.append(r)
                if run['kind']=='quality' and count==1:
                    capture=next(c for c in captures if c['seed']==101)
                    a=read(capture['path']); images[(scene,run['variant'])]=preview(a,exposure)
                    images[(scene,run['variant'],'error')]=np.linalg.norm((lab(a*exposure)-lab(ref*exposure))[...,1:],axis=2)
            cache_path.write_text(json.dumps(cache),encoding='utf-8')
        errors=[a for k,a in images.items() if k[0]==scene and len(k)==3]
        vmax=max(float(np.percentile(np.stack(errors),99)),1e-12)
        references[scene]['heatmap_max']=vmax
        for k in list(images):
            if k[0]==scene and len(k)==3:
                images[k]=png(np.round(255*matplotlib.colormaps['magma'](np.clip(images[k]/vmax,0,1))[...,:3]))
        print('analyzed',scene,flush=True)

    for scene in runs['scenes']:
        for kind,counts in [('quality',runs['quality_spp']),('equal-time',runs['time_budgets_ms'])]:
            for count in counts:
                actual=[r for r in summaries if (r['scene'],r['kind'],r['count'])==(scene,kind,count)]
                assert len(actual)==len(variants) and {r['variant'] for r in actual}==set(variants)
    result={'protocol':runs,'references':references,'summary':summaries,'tool_sha256':tool_hash}
    (folder/'analysis.json').write_text(json.dumps(result,ensure_ascii=False,indent=2),encoding='utf-8')
    for name,rows in [('metrics',raw),('summary',summaries)]:
        with (folder/f'{name}.csv').open('w',encoding='utf-8-sig',newline='') as f:
            w=csv.DictWriter(f,fieldnames=list(rows[0]));w.writeheader();w.writerows(rows)

    figures=[]
    plt.rcParams.update({'font.size':9,'axes.spines.top':False,'axes.spines.right':False})
    for kind,measure,title in [('quality','ok_ab_sigma','Equal spp: Oklab chromatic noise'),('equal-time','ok_ab_sigma','Direct equal-budget: Oklab chromatic noise'),('quality','ok_ab_rmse','Equal spp: Oklab chromatic RMSE'),('quality','rgb_rmse','Equal spp: linear RGB RMSE')]:
        counts=runs['quality_spp'] if kind=='quality' else runs['time_budgets_ms']
        fig,axes=plt.subplots(2,3,figsize=(14,7),constrained_layout=True)
        for row,scene in enumerate(runs['scenes']):
            for col,count in enumerate(counts):
                ax=axes[row,col]
                for strategy,color in COLORS.items():
                    points=sorted([r for r in summaries if (r['scene'],r['kind'],r['count'],r['strategy'])==(scene,kind,count,strategy)],key=lambda r:r['channels'])
                    x=[r['channels'] for r in points];scale=1 if measure=='rgb_rmse' else 100
                    ax.plot(x,[r[measure]*scale for r in points],'-o' if strategy!='triplet' else '--s',label=LABELS[strategy],color=color)
                    if measure+'_min' in points[0]:
                        ax.fill_between(x,[r[measure+'_min']*scale for r in points],[r[measure+'_max']*scale for r in points],color=color,alpha=.1)
                ax.set(title=f'{scene} / {count} '+('spp' if kind=='quality' else 'ms budget'),xlabel='Spectral channels',yscale='log',xticks=range(3,10))
                ax.grid(alpha=.2)
                if row==0 and col==0:ax.legend(fontsize=8)
        fig.suptitle(title+'; 384 x 216; raw EXR'+('; Oklab x100' if measure!='rgb_rmse' else '; linear RGB units'))
        b=io.BytesIO();fig.savefig(b,format='png',dpi=125);plt.close(fig)
        figures.append((title,'data:image/png;base64,'+base64.b64encode(b.getvalue()).decode()))
    fig,axes=plt.subplots(1,2,figsize=(12,4),constrained_layout=True)
    for ax,scene in zip(axes,runs['scenes']):
        for strategy,color in COLORS.items():
            points=sorted([r for r in summaries if (r['scene'],r['kind'],r['count'],r['strategy'])==(scene,'quality',1,strategy)],key=lambda r:r['channels'])
            ax.plot([r['channels'] for r in points],[r['ms_per_spp'] for r in points],'-o',color=color,label=LABELS[strategy])
        ax.set(title=scene,xlabel='Spectral channels',ylabel='1280 x 720 ms/spp',xticks=range(3,10));ax.grid(alpha=.2);ax.legend(fontsize=8)
    b=io.BytesIO();fig.savefig(b,format='png',dpi=125);plt.close(fig)
    figures.append(('1280 x 720 timing','data:image/png;base64,'+base64.b64encode(b.getvalue()).decode()))

    winners=''
    for scene in runs['scenes']:
        for count in runs['time_budgets_ms']:
            r=min((r for r in summaries if (r['scene'],r['kind'],r['count'])==(scene,'equal-time',count)),key=lambda r:r['ok_ab_sigma'])
            winners+=f"<li>{scene} · {count} ms：本次彩噪最低 <b>{LABELS[r['strategy']]} / {r['channels']}通道</b>，σab×100={100*r['ok_ab_sigma']:.4f}，实际均值{r['elapsed_ms']:.2f} ms / {r['spp']:.1f} spp。</li>"
    def find(scene,kind,count,variant):
        return next(r for r in summaries if (r['scene'],r['kind'],r['count'],r['variant'])==(scene,kind,count,variant))
    comparison=''
    for scene in runs['scenes']:
        for variant in ['xyz-4','ap0mix-4','triplet-6']:
            base='pbrt-'+variant.split('-')[1]
            changes=[]
            for kind,count in [('quality',1),('quality',64),('equal-time',50),('equal-time',200),('equal-time',1000)]:
                a,b=find(scene,kind,count,variant),find(scene,kind,count,base)
                changes.append(100*(a['ok_ab_sigma']/b['ok_ab_sigma']-1))
            a,b=find(scene,'quality',1,variant),find(scene,'quality',1,base)
            comparison+=f'<tr><td>{scene}/{variant} vs {base}</td>'+''.join(f'<td>{v:+.2f}%</td>' for v in changes)+f"<td>{100*(a['ms_per_spp']/b['ms_per_spp']-1):+.2f}%</td></tr>"
    drift=''
    for scene in runs['scenes']:
        checkpoints=[r for r in runs['runs'] if r['scene']==scene and r['kind'].startswith('drift')]
        times=[statistics.median(i['elapsed_ms']/i['spp'] for i in r['images']) for r in checkpoints]
        drift+=f'<p>{scene}：PBRT4基线时间范围 {min(times):.4f}–{max(times):.4f} ms/spp，最大/最小相差{100*(max(times)/min(times)-1):.2f}%。</p>'
    refrows=''
    for scene,r in references.items():
        checks={'8k→16k前缀均值':r['prefix'],'两份16k参考之差':r['seed_difference'],**r['cross_strategy']}
        for label,m in checks.items():refrows+=f"<tr><td>{scene}</td><td>{label}</td><td>{m['rgb_rmse']:.7g}</td><td>{100*m['ok_ab_rmse']:.5f}</td></tr>"
    outliers=sorted([r for r in raw if r['rgb_peak_energy_fraction']>.99],key=lambda r:r['rgb_rmse'],reverse=True)
    outlierrows=''.join(f"<tr><td>{r['scene']}/{r['strategy']}-{r['channels']}</td><td>{r['kind']}/{r['count']}</td><td>{r['seed']}</td><td>{r['rgb_rmse']:.6g}</td><td>{100*r['rgb_peak_energy_fraction']:.5f}%</td><td>({r['peak_x']},{r['peak_y']})</td></tr>" for r in outliers)
    gallery=''
    for scene in runs['scenes']:
        gallery+=f'<div class="gallery-scene" data-scene="{scene}"><h3>{scene} / 参考</h3><img width="384" src="{images[(scene,"reference")]}"><div class="gallery">'
        for key in variants:
            gallery+=f'<figure><img src="{images[(scene,key)]}"><img src="{images[(scene,key,"error")]}"><figcaption>{key} · 1 spp / seed101 · 下图为色度误差</figcaption></figure>'
        gallery+='</div></div>'
    document='''<!doctype html><html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>光谱采样结构修正与等时长彩噪</title>
<style>body{font:15px/1.7 system-ui,"Microsoft YaHei",sans-serif;background:#f3f6fa;color:#182536;margin:0}main{max-width:1450px;padding:28px;margin:auto}header{background:#12253b;color:white;border-radius:16px;padding:30px}h1{margin:0;font-size:30px}section{background:white;padding:24px;border-radius:12px;margin:20px 0;box-shadow:0 2px 8px #1231}h2{margin-top:0}img{max-width:100%;display:block}figure{margin:12px 0}figcaption,.small{font-size:13px;color:#586779}table{border-collapse:collapse;width:100%;font-variant-numeric:tabular-nums;font-size:13px}th,td{padding:8px;border-bottom:1px solid #dde5ef;text-align:right;white-space:nowrap}th{background:#eaf0f6;cursor:pointer}td:first-child,th:first-child{text-align:left}.scroll{overflow:auto}.note{background:#fff5e9;border-left:4px solid #df7a25;padding:12px}.gallery{display:grid;grid-template-columns:repeat(3,1fr);gap:16px}.gallery figure{padding:8px;border:1px solid #dde5ef}.gallery img{width:100%}select{padding:8px;margin:5px 12px 5px 0}code{background:#eaf0f6;padding:2px 5px}@media(max-width:800px){main{padding:10px}section{padding:12px}.gallery{grid-template-columns:1fr}h1{font-size:24px}}</style>
<main><header><p>2026-12-05 · RTX 4090 · 原目录开发</p><h1>五种采样结构：修正扩展与直接等时长彩噪</h1><p>31个有效组合 · 两个视角 · 等spp / 等预算 · 原始EXR，无DLSS RR</p></header>
<section><h2>等时长结果</h2><ul>@@WINNERS@@</ul><p class="note">这是四次独立重复实验的样本方差点估计，不是统计显著性结论。计时包含CPU提交与GPU围栏等待，排除建场、预热、读回和编码；完整spp不可拆分，所以记录每次实际耗时与spp。按固定50/200/1000 ms预算直接渲染，没有用异分辨率误差乘耗时推算。</p>@@DRIFT@@</section>
<section><h2>新方案相对同通道PBRT</h2><p>前五列为彩噪σab变化，负数表示更少；最后一列为720p耗时变化。整组AP0采用6通道对照PBRT6，另两种采用4通道对照PBRT4。小幅差异须结合实际耗时、种子波动和基线漂移阅读。</p><div class="scroll"><table><tr><th>组合/对照</th><th>1 spp彩噪</th><th>64 spp彩噪</th><th>50 ms彩噪</th><th>200 ms彩噪</th><th>1000 ms彩噪</th><th>720p耗时</th></tr>@@COMPARISON@@</table></div><p class="note">XYZ-norm没有成为等时长统一赢家：平坦光谱、独立单波长XYZ目标，不等于完整路径与Oklab彩噪目标。整组修正解决了不均衡分配和相位不一致，但逐分量结构仍有场景取舍；不能把结构修正解释为所有场景都更优。</p></section>
<section><h2>五种结构与适用范围</h2><div class="scroll"><table><tr><th>结构</th><th>分布及估计</th><th>实测通道</th></tr><tr><td>Uniform</td><td>360–830 nm均匀PDF，所有波长估计完整XYZ</td><td>3–9</td></tr><tr><td>PBRT</td><td>SampleVisible()的cosh⁻² PDF，完整XYZ</td><td>3–9</td></tr><tr><td>XYZ-norm</td><td>p ∝ √(x̄²+ȳ²+z̄²)，共同CDF分层，完整XYZ</td><td>3–9</td></tr><tr><td>AP0-Mix XYZ</td><td>p=(qR+qG+qB)/3，对混合CDF整体分层，完整XYZ</td><td>3–9</td></tr><tr><td>AP0 triplets</td><td>每组R/G/B共享u，组间等距分层，每分量等数量累积</td><td>3/6/9</td></tr></table></div><p>XYZ-norm最小化的是平坦参考光谱、独立单波长估计的XYZ三分量方差之和；实际采用1nm分段线性PDF，不声称对完整路径、分层波长包或Oklab最优。AP0-Mix沿用RoboCute的三条归一响应分布，但直接采样等权混合CDF，每个波长都用于完整XYZ；这改变了波长耦合与最终估计器，应视为独立方案。</p><p>AP0整组仅接受3的倍数：3/6/9，不再制造2/1/1、3/2/2这样的不均衡分配。每组内部复用一次四分量逆CDF引导，组间使用u+g/G；从N个提案均匀选择hero，通过组相位和组内轮换实现，传感器恢复分量归属。最终按每分量组数平均，只需三次常量权重读取。折线上的4/5/7/8没有整组数据，不能视为测量点。</p></section>
<section><h2>XYZ方差目标的独立数值核对</h2><p>固定L(λ)=1，独立单波长估计，计算∫||c(λ)||²/p(λ)dλ−||∫c(λ)dλ||²。CIE按Y积分归一，每nm使用32个中点积分，采用与实现相同的1nm分段PDF。这里不包含分层包、路径或Oklab；数值结果确认XYZ-norm确实降低了设定目标，不能外推为最终彩噪同样降低。</p><table><tr><th>共享CDF</th><th>XYZ三分量方差之和</th></tr>@@FLAT@@</table><p>XYZ-norm相对PBRT该目标低约54%。路径中的有色光谱、波长相关方向权重、包内协方差，以及XYZ到Oklab的非线性变换，都会改变最终目标。</p></section>
<section><h2>硬件与正确性</h2><p>绑定24为256 KiB的2048×8 RGBA32F纹理：行0为CIE/D65，行1/2为逆CDF定位引导，行3–7为五种分布的1nm区间；每个区间texel打包CDF端点与PDF端点。CIE/D65和逆CDF引导使用硬件线性插值；PDF一次纹理Load加FMA完成，避免两次buffer读取及硬件权重量化造成PDF失配。</p><p>逆CDF纹理只给初始区间；邻区检查后按同一分段PDF解析求逆，罕见尾部用至多9步二分兜底。CDF上半区存负右侧尾积分（含−0），避免接近1时的f32消减。没有直接把近似分位表采样配上另一条理论PDF。路径只保留原有波长包，不额外保留N个逆PDF或3N个传感器权重，避免扩大跨追踪活跃状态。3/4通道使用原生向量，5–9通道显式展开。</p><p>所有方法共用同样的硬件观察者表、材质、命中阶段、Slang -O3/-g0、SER与完整原生大气谱。64跳安全兜底保留。新表在会话创建时生成和上传，不提前烘焙。GPU验证覆盖31个组合的等能、D65、太阳白点及三种有色光谱，并与独立1nm积分对照；资源测试检查轴顺序、硬件插值、在途替换和失败保留旧资源。</p></section>
<section><h2>测量口径与指标</h2><p>固定同一地形捕获，dark/open为两个不同相机；不能把差异只归因于亮度。等spp：384×216、1/8/64 spp；等预算：同为384×216、50/200/1000 ms。均使用种子101/313/577/853。耗时曲线另以1280×720、128 spp、种子201/409/809测量；计时/等预算批次先做128帧独立预热。顺序固定随机打乱，GPU负载串行，未锁频。</p><p>参考为均匀8通道两份独立16,384 spp结果的均值，有效32,768 spp；另保留8,192 spp前缀，其他四结构各8,192 spp作为跨策略检查。参考每dispatch批量32个独立样本，候选每dispatch一个样本。每个视角正参考亮度P95映射至0.8，所有候选共用该曝光；跨视角不直接比较分数。</p><ul><li>彩噪σab = sqrt(mean_pixel(Var_seed(a)+Var_seed(b)))，逐像素K−1样本方差；去掉共同图案，不包含固定色偏。固定预算重复实验的实际spp可以不同。</li><li>色度误差OKab = sqrt(mean(Δa²+Δb²))，包含偏差和噪声；L误差分列。Oklab不裁负值，使用有符号立方根；显示预览才裁剪。</li><li>RGB RMSE使用原始未曝光的线性BT.709。暗部由参考曝光后Y∈[0.001,0.1)选取。</li><li>表中Oklab均×100，误差是四次指标的平均，括号为种子最小–最大；σab为四次图像的合并方差估计，没有伪造其置信区间。</li></ul></section>
<section><h2>完整指标表</h2><label>视角 <select id="scene"><option value="dark">dark</option><option value="open">open</option><option value="all">全部</option></select></label><label>模式 <select id="kind"><option value="equal-time">等预算</option><option value="quality">等spp</option><option value="all">全部</option></select></label><label>预算/spp <select id="count"><option value="all">全部</option><option>1</option><option>8</option><option>64</option><option>50</option><option selected>200</option><option>1000</option></select></label><p class="small">点击表头排序；实际耗时与spp给出跨种子范围。720p ms/spp是独立测量列，等时长彩噪直接来自左侧预算实验。</p><div class="scroll"><table id="results"><thead><tr></tr></thead><tbody></tbody></table></div></section>
<section><h2>趋势</h2>@@FIGURES@@</section>
<section><h2>参考残差</h2><p>独立16k参考之差的RGB RMSE/2可作均值参考噪声的尺标，Oklab下仅为局部近似。跨策略高spp残差包含候选自身噪声；彩噪σab不依赖参考像素，只借参考选暗部。</p><div class="scroll"><table><tr><th>视角</th><th>检查</th><th>RGB RMSE</th><th>OKab×100</th></tr>@@REFERENCES@@</table></div></section>
<section><h2>极端样本</h2><p>以下为单像素贡献超过99%平方误差的样本，全部保留，不裁剪、不剔除。未出现在四个种子中也不能证明不存在罕见亮点。</p><div class="scroll"><table><tr><th>组合</th><th>模式/预算</th><th>种子</th><th>RGB RMSE</th><th>单像素占比</th><th>坐标</th></tr>@@OUTLIERS@@</table></div></section>
<section><h2>1 spp原始图像与色度热图</h2><p>种子101；各视角热图使用全体组合共同P99上限。固定曝光/sRGB预览，原始EXR保留负值与高亮。</p>@@GALLERY@@</section>
<section><h2>复现记录</h2><p>脚本为compile_spectral_sweep.py、bench_spectral_sweep.py、report_spectral_sweep.py。完整CLI、GPU状态、二进制与图像哈希见runs.json、shaders/variants.json；metrics.csv为逐次实验，summary.csv与analysis.json为汇总。validation.json保存检查记录与源码快照哈希，旧报告独立保留。</p><p><a href="https://bottosson.github.io/posts/oklab/">Oklab定义</a>；<a href="https://pbr-book.org/4ed/Radiometry,_Spectra,_and_Color/Representing_Spectral_Distributions">PBRT波长包</a>；RoboCute AP0-D65实现对应本地0d982c7及引入提交386eaf1b，整组与混合CDF是这里明确标注的推广。</p><p>GPU：@@GPU@@</p></section></main>
<script>const data=@@DATA@@;const columns=[['scene','视角'],['kind','模式'],['strategy','策略'],['channels','通道'],['count','预算/spp'],['spp','实际spp'],['elapsed_ms','实际ms'],['ok_ab_sigma','彩噪σab'],['dark_ok_ab_sigma','暗部彩噪'],['ok_ab_rmse','色度误差'],['rgb_rmse','RGB RMSE'],['ok_l_rmse','明度误差'],['ms_per_spp','720p ms/spp']];const color=new Set(['ok_ab_sigma','dark_ok_ab_sigma','ok_ab_rmse','ok_l_rmse']);let key='ok_ab_sigma',direction=1;function fmt(v){return v==null?'—':Math.abs(v)<.0001&&v!==0?v.toExponential(3):v.toFixed(5)}function render(){const scene=document.getElementById('scene').value,kind=document.getElementById('kind').value,count=document.getElementById('count').value;const selected=data.filter(r=>(scene==='all'||r.scene===scene)&&(kind==='all'||r.kind===kind)&&(count==='all'||r.count==+count)).sort((a,b)=>direction*(typeof a[key]==='number'?a[key]-b[key]:String(a[key]).localeCompare(String(b[key]))));document.querySelector('#results tbody').innerHTML=selected.map(r=>'<tr>'+columns.map(([k])=>{const v=r[k];if(typeof v==='number'&&!['channels','count'].includes(k)){const s=color.has(k)?100:1;let text=fmt(v*s);if(k+'_min'in r)text+='<br><small>('+fmt(r[k+'_min']*s)+'–'+fmt(r[k+'_max']*s)+')</small>';return '<td>'+text+'</td>'}return '<td>'+(v??'—')+'</td>'}).join('')+'</tr>').join('');document.querySelectorAll('.gallery-scene').forEach(e=>e.style.display=scene==='all'||e.dataset.scene===scene?'':'none')}document.querySelector('#results thead tr').innerHTML=columns.map(([k,label])=>'<th data-key="'+k+'">'+label+'</th>').join('');document.querySelectorAll('th[data-key]').forEach(e=>e.onclick=()=>{direction=key===e.dataset.key?-direction:1;key=e.dataset.key;render()});for(const id of ['scene','kind','count'])document.getElementById(id).onchange=render;render();</script></html>'''
    fragments={'FLAT':flat_xyz_variance(folder),'COMPARISON':comparison,'WINNERS':winners,'DRIFT':drift,'FIGURES':''.join(f'<figure><img src="{src}"><figcaption>{title}</figcaption></figure>' for title,src in figures),
               'REFERENCES':refrows,'OUTLIERS':outlierrows,'GALLERY':gallery,'GPU':html.escape(runs['gpu_before']),'DATA':json.dumps(summaries,ensure_ascii=False)}
    for key,value in fragments.items():document=document.replace('@@'+key+'@@',value)
    assert '@@' not in document
    (folder/'report.html').write_text(document,encoding='utf-8')
    print('HTML report:',folder/'report.html',flush=True)


if __name__=='__main__':
    main()
