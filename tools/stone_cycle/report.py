"""Render both offline traces as a self-contained local HTML report."""
import argparse
import csv
import json
from pathlib import Path

from compare import simulate


def trace(exe, control):
    root = Path(__file__).parent
    with (root / ("control.csv" if control else "alpha.csv")).open() as f:
        rows = [list(map(int, r)) for r in list(csv.reader(f))[1:]]
    model, _, _ = simulate(exe, rows, control)
    return [[r[0], r[1:8] + r[-2:], model[r[0]][:7] + [model[r[0]][-1]-1]] for r in rows]


PAGE = """<!doctype html><html lang="ru"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Kubache · НПЗ-1 и каменный цех</title>
<style>
body{background:#101922;color:#e7f0f4;font:16px/1.5 system-ui;margin:4vh auto;max-width:1080px;padding:0 20px}
h1{font-size:clamp(24px,4vw,42px);margin:6px 0}p,small{color:#b4c4d2}
button,select{background:#203140;border:1px solid #405769;border-radius:7px;color:inherit;padding:9px;font:inherit;margin:4px}
button[aria-pressed=true]{color:#101922;background:#70decb}
section{background:#162430;border-radius:14px;padding:15px;margin:20px 0}
svg{width:100%;display:block}text{fill:#a4b8ca;font:14px system-ui}
input{width:100%;accent-color:#70decb}b{color:#70decb}strong{color:#ffba73}
</style><small>KUBACHE　 /　 ALPHA　 /　 НПЗ-1 → КАРЬЕР</small>
<h1>Как работает каменный цех</h1>
<p>128 булыжников · 48 об/мин · две физические партии на отдельных копиях мира</p>
<button id="ice">Со льдом</button><button id="free">Без льда</button>
<select aria-label="Показатель" id="metric"></select>
<section><div id="stats"></div><svg viewBox="0 0 1000 340" role="img" aria-label="Замеры во времени"></svg>
<input id="slider" type="range" min="0" aria-label="Контрольная точка"><div id="value"></div></section>
<p>Линия соединяет расчётные значения в контрольных точках. Точки показывают состояние мира. Голубая зона обозначает лёд с 1000-го по 2500-й тик. Выберите точку ползунком или наведите курсор на график.</p>
<p>Для обжига модель получает наблюдаемые поступления глины. Бензин рассчитан от замера на 500-м тике до 4950-го, пока поезд в отъезде. У таймера пропущены моменты, когда на депо нет активного предмета. Длительность серверного тика здесь не измеряется.</p>
<script>
const traces=TRACE_DATA, names=['Камень','Каменные кирпичи','Гравий','Песок','Андезит','Кирпичные блоки','Кирпичи в крафтере','Таймер промывки','Бензин в баке, мБ'];
const $=id=>document.getElementById(id), svg=document.querySelector('svg'), sel=$('metric'), input=$('slider');
names.forEach((n,i)=>sel.add(new Option(n,i)));sel.value='4';
let mode=0,rows,xx;
function draw(){
 const i=+sel.value, data=traces[mode], end=data.at(-1)[0], fuel=data.find(r=>r[0]==500)[1][8];
 $('ice').setAttribute('aria-pressed',mode==0);$('free').setAttribute('aria-pressed',mode==1);
 rows=data.map(([t,a,b])=>[t,a[i],i==8?(t>=500&&t<=4950?fuel-1.15*(t-500):null):b[i]]);
 const lo=i==8?56000:0, hi=i==8?64000:Math.max(1,...rows.flatMap(r=>r.slice(1)));
 xx=t=>65+910*t/end;const yy=v=>285-245*(v-lo)/(hi-lo);
 let html=mode?'':'<rect fill="#254459" x="'+xx(1000)+'" y="40" width="'+(xx(2500)-xx(1000))+'" height="245"/>';
 for(let k=0;k<=4;k++){
 const v=lo+(hi-lo)*k/4;
 html+='<path stroke="#405362" d="M65 '+yy(v)+'H975"/><text x="57" text-anchor="end" y="'+(yy(v)+5)+'">'+Number(v.toFixed(1))+'</text>';
 }
 for(let t=0;t<=end;t+=1000)html+='<text text-anchor="middle" x="'+xx(t)+'" y="312">'+t+'</text>';
 let path='',dots='',move=true,errors=[];
 for(const [t,a,b] of rows){
 if(b!=null&&b>=0){path+=(move?'M':'L')+xx(t)+' '+yy(b)+' ';move=false}else move=true;
 if(a>=0)dots+='<circle cx="'+xx(t)+'" cy="'+yy(a)+'" r="3.4" fill="#ffba73"/>';
 if(a>=0&&b!=null&&b>=0)errors.push(Math.abs(a-b));
 }
 svg.innerHTML=html+'<path d="'+path+'" stroke="#70decb" stroke-width="3" fill="none"/>'+dots+'<path id="cursor" stroke="white" stroke-dasharray="4 4"/>';
 $('stats').innerHTML='<b>━ Граф</b>　 <strong>● Мир</strong>　 Сравнений '+errors.length+'　 Максимальная разница '+Math.max(...errors).toFixed(1);
 input.max=rows.length-1;input.value=rows.findIndex(r=>r[0]>=1100);point();
}
function point(){
 const [t,a,b]=rows[+input.value], fmt=v=>v==null||v<0?'—':Number(v.toFixed(2));
 $('cursor').setAttribute('d','M'+xx(t)+' 25V285');
 $('value').innerHTML='Тик '+t+'　 <b>Граф '+fmt(b)+'</b>　 <strong>Мир '+fmt(a)+'</strong>';
}
svg.onpointermove=e=>{const r=svg.getBoundingClientRect(),x=1000*(e.clientX-r.left)/r.width;
 input.value=rows.reduce((n,v,j)=>Math.abs(xx(v[0])-x)<Math.abs(xx(rows[n][0])-x)?j:n,0);point()};
input.oninput=point;sel.onchange=draw;$('ice').onclick=()=>{mode=0;draw()};$('free').onclick=()=>{mode=1;draw()};draw();
</script></html>"""


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    traces = [trace(args.exe.resolve(), control) for control in (False, True)]
    args.output.write_text(PAGE.replace("TRACE_DATA", json.dumps(traces)), encoding="utf8")
