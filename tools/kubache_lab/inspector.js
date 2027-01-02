"use strict";
const $ = id => document.getElementById(id);
function node(tag, text, cls) {
  const e = document.createElement(tag);
  if (text != null) e.textContent = text;
  if (cls) e.className = cls;
  return e;
}
const fmt = n => Number(n).toLocaleString("ru-RU", {maximumFractionDigits:3});
const json = value => JSON.stringify(value, null, 2);
const label = id => (id || "").split(":").pop().split("[")[0].replaceAll("_", " ");
const names = {barrel:"Бочка", hopper:"Воронка", encased_fan:"Вентилятор", creative_motor:"Мотор",
  fluid_tank:"Резервуар", basin:"Чаша", air:"Воздух", iron_ingot:"Железный слиток", crude_oil:"Нефть", water:"Вода"};
function nameOf(id) {
  if(id==="create:wheat_flour")return "Пшеничная мука";
  if(id==="create:dough")return "Тесто";
  const k = (id || "").split(":").pop().split("[")[0];
  return Object.hasOwn(names, k) ? names[k] : label(k);
}
const key = pos => pos.join(",");
const relative = t => "+" + (t - model.start);
const validPos = p => Array.isArray(p) && p.length === 3 && p.every(Number.isFinite);
function normalize(data) {
  let steps, failure = data.failure, passed = data.passed;
  const timeline = (r, id) => ({id, op:"timeline", result:r, start_tick:r.tick-r.ticks, end_tick:r.tick});
  if (Array.isArray(data.steps)) {
    steps = data.steps.map((s,i) => ({...s, command:data.scenario?.steps?.[i]}));
  } else if (data.timeline) {
    steps = [{...timeline(data, "timeline"), command:data.spec}];
    const detail = data.timeline.failure;
    if (detail) failure = {step:"timeline", tick:detail.tick, detail};
  } else if (data.resumed?.timeline) {
    steps = ["initial_failure","first_transfer","resumed"].map(id => timeline(data[id],id));
  } else if (Array.isArray(data.blocks)) {
    steps = (Array.isArray(data.watch) ? data.watch : data.watch ? [data.watch] : []).map((r,i) =>
      ({id:"watch " + (i+1), op:"wait_until", result:r, start_tick:r.tick-r.ticks, end_tick:r.tick}));
    if (data.watch?.matched === false) failure = {step:"watch 1",tick:data.tick,detail:{reason:"Таймаут"}};
    steps.push({id:"inspect", op:"inspect", result:data.blocks, start_tick:data.tick, end_tick:data.tick});
  } else throw Error("Нужен отчёт Scenario Runner, Timeline или World Inspector");
  const start = data.start_tick ?? steps[0]?.start_tick ?? 0;
  const end = data.end_tick ?? steps.at(-1)?.end_tick ?? start;
  if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || end < start) throw Error("Некорректное время");
  if (data.error && !failure) failure = {error:data.error, last_known_tick:end};
  const points = new Map(), ticks = new Set([start,end]);
  function put(row,tick,index,until,source) {
    if (!validPos(row.pos)) throw Error("Нет координат блока");
    const k = key(row.pos);
    if (!points.has(k)) points.set(k, {pos:row.pos, history:[]});
    points.get(k).history.push({row,tick,index,until,source});
    ticks.add(tick);
  }
  steps.forEach((s,i) => {
    const r = s.result, c = s.command, t = s.end_tick;
    if (!Number.isSafeInteger(t) || !Number.isSafeInteger(s.start_tick) || t < s.start_tick ||
        s.start_tick < (steps[i-1]?.end_tick ?? start) || t > end) throw Error("Неверные границы шага");
    ticks.add(t); ticks.add(s.start_tick);
    if (s.op === "timeline" && r?.timeline) {
      let previous = s.start_tick - 1;
      for (const e of r.timeline.events) {
        if (!Number.isSafeInteger(e.tick) || e.tick <= previous || e.tick > t) throw Error("Неверный тик события");
        previous = e.tick;
        const until = r.timeline.failure?.reason === "timeline exceeds 4 MiB" ? t-1 : t;
        e.rows.forEach(row => put(row,e.tick,i,until,"Timeline"));
      }
    } else if (s.op === "inspect" && r) r.forEach(row => put(row,t,i,t,"Inspector"));
    else if (s.op === "wait_until" && r) put(r.row,t,i,t,"Условие");
    else if (s.op === "blocks" && r) r.forEach((block,j) =>
      put({pos:c.positions[j],block,loaded:block!==null},t,i,t,"Тип блока"));
    else if (s.op === "timing" && r) put(r,t,i,t,"Таймер");
    else if (s.op === "set_block" && r === null && c) put({pos:c.pos,block:c.block},t,i,t,"Команда");
  });
  const issue = failure?.detail || {};
  const failed = steps.findIndex(s => s.id === failure?.step);
  const rule = steps[failed]?.command?.assertions?.[issue.assertion] ?? data.spec?.assertions?.[issue.assertion];
  const bad = (issue.pos ? [issue.pos] : rule?.positions || []).filter(validPos).map(key);
  if (failed >= 0 && !bad.length && steps[failed].op === "inspect") {
    const pos = steps[failed].result?.[issue.path?.split("/")[1]]?.pos;
    if (validPos(pos)) bad.push(key(pos));
  }
  return {steps,start,end,points,events:[...ticks].sort((a,b)=>a-b),bad,failed,failure,passed,build:data.build};
}
function latest(point, tick, index) {
  const a = point.history;
  let lo = 0, hi = a.length;
  while (lo < hi) {
    const m = (lo + hi) >> 1;
    if (a[m].tick <= tick && a[m].index <= index) lo = m+1;
    else hi = m;
  }
  return a[lo-1];
}
const reports = [];
let model, tick, index, selected, timer, tiles;
function stop() {
  clearInterval(timer); timer = null;
  $("play").textContent = "▶";
}
function seek(t, step) {
  const oldIndex=index, oldTick=tick;
  tick = Math.max(model.start, Math.min(model.end,t));
  // At a shared boundary prefer the last completed operation, before the next step runs.
  index = step ?? model.steps.findLastIndex(s => s.end_tick <= tick);
  if (step == null && index+1 < model.steps.length && (index < 0 || model.steps[index].end_tick < tick)) index++;
  if (step == null && index+1 < model.steps.length && model.steps[index+1].result?.timeline?.events[0]?.tick === tick) index++;
  $("slider").value = tick - model.start;
  $("tick").textContent = relative(tick);
  $("absolute").textContent = "Тик " + fmt(tick);
  $("back").disabled = $("prev").disabled = tick <= model.start;
  $("next").disabled = $("skip").disabled = tick >= model.end;
  const s = model.steps[index];
  $("cursor").textContent = s?.id || "—";
  // Between recorded events the map is unchanged. Avoid rebuilding it on long runs.
  if (oldIndex===index && step==null && s && oldTick>s.start_tick && tick>s.start_tick &&
      oldTick<s.end_tick && tick<s.end_tick &&
      !model.events.some(e=>e>Math.min(oldTick,tick) && e<=Math.max(oldTick,tick))) return;
  Array.from($("steps").children).forEach((e,i) => e.classList.toggle("selected",i===index));
  if (s && $("raw").dataset.step !== String(index)) {
    $("raw").dataset.step = String(index);
    $("raw").textContent = json(s);
  }
  if (index===model.failed && tick===model.end && model.bad.length && !model.bad.includes(selected))
    selected = model.bad[0];
  const active=$("steps").children[index];
  if(active) {
    const list=$("steps");
    if(list.scrollWidth>list.clientWidth) list.scrollLeft=active.offsetLeft-list.firstElementChild.offsetLeft;
    if(list.scrollHeight>list.clientHeight) list.scrollTop=active.offsetTop-list.firstElementChild.offsetTop-list.clientHeight/2;
  }
  draw();
}
function selectStep(i) {
  stop();
  const s = model.steps[i];
  const p = s.command?.pos || s.result?.row?.pos || s.result?.[0]?.pos;
  if (validPos(p) && model.points.has(key(p))) selected = key(p);
  seek(s.end_tick,i);
}
function show(n) {
  stop();
  for(const button of $("comparison").querySelectorAll("button")) {
    const active=Number(button.dataset.report)===Number(n);
    button.classList.toggle("current",active);
    button.setAttribute("aria-pressed",String(active));
  }
  for(const row of $("comparison").querySelectorAll(".case"))
    row.classList.toggle("current",!!row.querySelector("button.current"));
  model = reports[n].model;
  index = -1;
  $("reports").value = n;
  const {start,end,steps,points,failure,failed,events} = model;
  $("title").textContent = reports[n].name;
  $("meta").textContent = (model.build ? "Сборка " + model.build.toUpperCase() + "   ·   " : "") +
    (end-start) + " тик.   ·   " + points.size + " поз.";
  $("status").textContent = failure ? "Сбой" : model.passed ? "Пройдено" : "Запись";
  $("status").className = "tag" + (failure ? " bad" : "");
  $("error").hidden = !failure;
  if (failure) {
    const f = failure.detail || {};
    const reasons = {"balance cell unloaded":"Чанк не загружен",
      "unexpected item":"Посторонний предмет · "+f.actual, "inventory unavailable":"Инвентарь недоступен"};
    const info = (Object.hasOwn(reasons,f.reason) ? reasons[f.reason] : f.reason) || failure.error || ((f.path || f.item || "Проверка") + "   ·   ожидалось " +
      JSON.stringify(f.expected) + ", получено " + (f.missing ? "нет поля" : JSON.stringify(f.actual)));
    $("error").textContent = (failure.step || "Сервер") + "   ·   " +
      (failure.tick != null ? "тик " + failure.tick : "последний тик " + failure.last_known_tick) + "   ·   " + info;
    $("error").onclick = () => { selected = model.bad[0]; if (failed>=0) selectStep(failed); else seek(end); };
  }
  $("raw").textContent = ""; delete $("raw").dataset.step;
  $("steps").replaceChildren();
  $("count").textContent = steps.length;
  steps.forEach((s,i) => {
    const b = node("button",null,"step" + (failed===i?" failed":""));
    b.append(node("small",String(i+1).padStart(2,"0") + "   /   " + s.op,"mono"),
      node("strong",s.id),node("small",relative(s.start_tick) + " → " + relative(s.end_tick),"mono"));
    b.onclick = () => selectStep(i);
    $("steps").append(b);
  });
  $("slider").min = 0; $("slider").max = end-start;
  $("play").disabled = $("slider").disabled = start===end;
  $("start").textContent = "+0"; $("end").textContent = relative(end);
  $("marks").replaceChildren();
  const buckets = new Set();
  for (const t of events) {
    const x = (t-start)/Math.max(1,end-start);
    const bin = Math.round(x*600);
    if (buckets.has(bin) && t!==end) continue;
    buckets.add(bin);
    const mark = node("i",null,"mark" + (failure && t===end?" fail":""));
    mark.style.left = x*100+"%"; $("marks").append(mark);
  }
  const planes = ["XY","XZ","ZY"];
  const score = plane => new Set([...points.values()].map(p => project(p.pos,plane).join())).size;
  $("plane").value = planes.sort((a,b) => score(b)-score(a))[0];
  selected = model.bad[0] || [...points].find(([,p])=>p.history.at(-1).index===steps.length-1)?.[0] || points.keys().next().value;
  layout();
  seek(end);
  centerBlock();
}
function project(pos,plane) {
  return [...plane].map(c => pos["XYZ".indexOf(c)]);
}
function layout() {
  const map = $("map"), plane = $("plane").value;
  tiles = new Map();
  map.replaceChildren();
  const axes = [0,1].map(i => [...new Set([...model.points.values()].map(p=>project(p.pos,plane)[i]))].sort((a,b)=>a-b));
  const [xs,ys] = axes;
  if (plane[1]==="Y") ys.reverse();
  for (const [k,p] of model.points) {
    const [x,y] = project(p.pos,plane);
    const slot = [x,y].join();
    if (!tiles.has(slot)) tiles.set(slot,{x,y,keys:[]});
    tiles.get(slot).keys.push(k);
  }
  const height = Math.max(1,...[...tiles.values()].map(s=>s.keys.length))*99+15;
  map.style.minWidth = (xs.length*172+72)+"px";
  map.style.minHeight = (ys.length*height+52)+"px";
  function place(el,x,y) {
    el.style.left = x; el.style.top = y; map.append(el);
  }
  const column = i => "calc(48px + (100% - 60px) * "+((i+.5)/xs.length)+")";
  const line = i => "calc(32px + (100% - 44px) * "+((i+.5)/ys.length)+")";
  xs.forEach((x,i)=>place(node("span",plane[0]+" "+x,"axis"),column(i),"21px"));
  ys.forEach((y,i)=>place(node("span",plane[1]+" "+y,"axis"),"30px",line(i)));
  const xi = new Map(xs.map((x,i)=>[x,i])), yi = new Map(ys.map((y,i)=>[y,i]));
  for (const group of tiles.values()) {
    group.nodes = group.keys.map((k,i)=>{
      const b=node("button",null,"tile");
      b.onclick = () => {selected=k;draw();};
      place(b,column(xi.get(group.x)),"calc("+line(yi.get(group.y))+" + "+(i-(group.keys.length-1)/2)*99+"px)");
      return b;
    });
  }
  if (!tiles.size) {
    const e=node("p","Нет снимков блоков. Выберите шаг и раскройте его результат.","small");
    e.id="empty";map.append(e);
  }
}
function icon(row) {
  const ns="http://www.w3.org/2000/svg";
  const svg=document.createElementNS(ns,"svg");
  svg.setAttribute("viewBox","0 0 32 32");
  function path(d,fill) {
    const part=document.createElementNS(ns,"path");
    part.setAttribute("d",d); part.setAttribute("fill",fill); svg.append(part);
  }
  const id=row.block||"";
  if (row.drops?.[0]?.item==="create:dough") {
    path("M2 19L7 10L19 6L27 10L31 19L24 26H9Z","#b77b37");
    path("M3 17L9 9L20 6L27 11L29 17L23 22H10Z","#f1c87b");
    path("M8 15L12 10L20 9L15 12L12 16Z","#ffedc5");
  } else if (row.drops?.[0]?.item==="create:wheat_flour") {
    path("M2 24L7 17L15 9L20 11L26 20L31 24L25 28H8Z","#afa38d");
    path("M3 23L8 16L15 8L20 11L26 19L29 23L23 25H9Z","#ede4cc");
    path("M8 19L15 9L20 12L16 12Z","#fff");
  } else if (id.includes("hopper")) {
    path("M2 4H30V12H26V17H21V21H19V30H12V21H10V17H6V12H2Z","#536776");
    path("M4 6H28V9H4Z M8 12H23V15H8Z","#a2bac2");
  } else if (id.includes("barrel")) {
    path("M4 2H28V30H4Z","#a05c2e");path("M6 3H12V29H6Z M14 3H19V29H14Z M21 3H26V29H21Z","#daa15a");
    path("M3 7H29V11H3Z M3 21H29V25H3Z","#43545a");
  } else if (row.mod?.tank || id.includes("tank")) {
    path("M5 2H27V30H5Z","#a86540");path("M8 6H24V26H8Z","#d2e8ec");
    const tank=row.mod?.tank;
    if(tank?.capacity_mb)path("M8 26H24V"+(26-20*tank.amount_mb/tank.capacity_mb)+"H8Z","#257d99");
  } else if (id.includes("fan")) {
    path("M1 1H31V31H1Z","#324d52");
    path("M16 16L10 6L18 4Z M16 16L26 10L28 18Z M16 16L22 26L14 28Z M16 16L6 22L4 14Z","#abe3d7");
    path("M13 13H19V19H13Z","#ecad52");
  } else {
    path("M2 9L16 2L30 9L16 16Z","#9ecbc1");path("M2 10L15 17V31L2 24Z","#487e75");
    path("M30 10L17 17V31L30 24Z","#244d4b");
  }
  return svg;
}
function summary(r) {
  if (r.loaded===false) return "Не загружен";
  if (r.drops?.length) return r.drops.reduce((n,s)=>n+s.count,0)+" шт.";
  if (r.inventory) return r.inventory.stacks.reduce((n,s)=>n+s.count,0)+" шт.";
  if (r.mod?.kinetics) return fmt(r.mod.kinetics.rpm)+" об/мин";
  if (r.mod?.tank) return fmt(r.mod.tank.amount_mb)+" mB";
  if (r.hopper_cooldown!=null) return "Пауза "+r.hopper_cooldown;
  return "—";
}
function draw() {
  const visible = new Map();
  let firstVisible;
  for(const group of tiles.values()) {
    group.keys.forEach((k,i)=>{
      const btn=group.nodes[i], point=model.points.get(k);
      const snap=latest(point,tick,index);
      btn.hidden=!snap;
      if (!snap) return;
      const fresh=snap.until>=tick && snap.index===index;
      firstVisible ??= k;
      visible.set(k,{...snap,fresh});
      const r=snap.row;
      const bad=model.bad.includes(k) && index===model.failed && tick===model.end;
      const title=r.drops?.length===1 ? nameOf(r.drops[0].item) : nameOf(r.block)||snap.source;
      btn.title=title+" · "+k;
      btn.className="tile"+(k===selected?" selected":"")+(bad?" failed":"")+(!fresh?" old":"");
      btn.replaceChildren(icon(r),node("strong",title),node("span",summary(r),"number"),
        node("small",point.pos.join("  ·  "),"mono"), node("small",fresh?snap.source:"Запись "+relative(snap.tick)));
    });
  }
  if (!visible.has(selected)) {
    selected=firstVisible;
    $("map").querySelector(".tile:not([hidden])")?.classList.add("selected");
  }
  const d=$("detail");d.replaceChildren();
  if (!visible.size) {
    d.append(node("p","На этом тике нет данных о блоках.","small"));
  } else {
    const pick=node("select");pick.id="points";pick.setAttribute("aria-label","Блок");
    for(const [k,snap] of visible) pick.add(new Option((nameOf(snap.row.block)||snap.source)+" · "+k,k));
    pick.value=selected;pick.onchange=()=>{
      selected=pick.value;draw();
      centerBlock();
    };
    d.append(pick);
    describe(d,visible.get(selected));
  }
  const step=model.steps[index];
  $("balance").replaceChildren();
  for(const rule of step?.command?.assertions||[]) {
    if(rule.kind!=="item_balance") continue;
    const records=rule.positions.map(pos=>visible.get(key(pos)));
    const bar=node("div");
    if(records.every(r=>r?.fresh && r.row.loaded && Array.isArray(r.row.drops))) {
      const outside=records.flatMap(r=>r.row.drops);
      const slots=records.flatMap(r=>r.row.inventory?.stacks||[]);
      const sum=stacks=>stacks.reduce((n,s)=>n+s.count,0);
      const total=sum(outside)+sum(slots);
      const valid=total===rule.count && [...outside,...slots].every(s=>rule.items.includes(s.item));
      bar.append(node("span","Баланс "+total+" / "+rule.count,valid?"tag":"tag bad"),
        node("span","Вне слотов "+sum(outside)+"  ·  В слотах "+sum(slots),"mono"));
    } else bar.append(node("span","Баланс недоступен","tag bad"));
    $("balance").append(bar);
  }
  if (step?.op==="items" && step.result && tick===step.end_tick) {
    d.append(node("h3","Выпавшие предметы"));
    if (!step.result.length) d.append(node("p","Область пуста"));
    for (const s of step.result) pair(d,nameOf(s.item)+" · "+s.pos.map(fmt).join(", "),s.count+" шт.");
  }
}
function centerBlock() {
  const tile=$("map").querySelector(".selected:not([hidden])");
  if(!tile) return;
  const vp=$("viewport");
  vp.scrollLeft=tile.offsetLeft-vp.clientWidth/2;
  vp.scrollTop=tile.offsetTop-vp.clientHeight/2;
}
function metric(r) {
  if(r.inventory) return [r.inventory.stacks.reduce((n,s)=>n+s.count,0),"шт."];
  if(r.drops) return [r.drops.reduce((n,s)=>n+s.count,0),"шт."];
  if(r.mod?.kinetics) return [r.mod.kinetics.rpm,"об/мин"];
  if(r.mod?.tank) return [r.mod.tank.amount_mb,"mB"];
  return [];
}
function historyPanel(d, current) {
  const unit=metric(current.row)[1];
  if(!unit) return;
  const point=model.points.get(selected);
  const changes=[];
  let peak=1, active;
  for(const snap of point.history) {
    const [value,u]=metric(snap.row);
    const item=snap.row.drops?.length===1 && !snap.row.inventory ? snap.row.drops[0].item : null;
    if(u!==unit || !Number.isFinite(value) ||
        (value===changes.at(-1)?.value && item===changes.at(-1)?.item)) continue;
    const change={snap,value,item};
    changes.push(change);
    if(snap.tick<=tick && snap.index<=index) active=change;
    peak=Math.max(peak,Math.abs(value));
  }
  if(changes.length<2) return;
  d.append(node("h3","Изменения за весь прогон"));
  const list=node("div",null,"changes");
  d.append(list);
  for(const change of changes) {
    const {snap,value}=change;
    const b=node("button",null,"change"+(change===active?" current":""));
    const track=node("i"),fill=node("b");
    fill.style.width=(100*Math.abs(value)/peak)+"%";
    track.append(fill);
    b.append(node("span",relative(snap.tick)),track,
      node("em",fmt(value)+" "+(change.item ? nameOf(change.item) : unit)));
    b.onclick=()=>{stop();seek(snap.tick,snap.index);};
    list.append(b);
  }
}
function pair(parent,title,value) {
  const line=node("div",null,"pair");
  line.append(node("span",title),node("b",value,"mono"));parent.append(line);
}
function describe(d,snap) {
  const r=snap.row, mod=r.mod||{};
  d.append(node("h2",nameOf(r.block)||snap.source),node("p",r.block,"small mono"));
  pair(d,"Координаты",r.pos.join(" · "));
  pair(d,snap.fresh?"Источник":"Последняя запись",snap.source+" "+relative(snap.tick));
  if (snap.source==="Команда") d.append(node("p","Показана команда установки. Содержимое ещё не считано.","small"));
  if (r.loaded===false) d.append(node("p","Чанк не загружен"));
  if (r.drops && r.loaded) {
    d.append(node("h3","Предметы вне слотов"));
    if (!r.drops.length) d.append(node("p","Нет предметов"));
    for (const s of r.drops) pair(d,nameOf(s.item),s.count+" шт.");
  }
  if (r.inventory) {
    d.append(node("h3","Инвентарь · "+r.inventory.stacks.length+" / "+r.inventory.size+" слотов"));
    if (!r.inventory.stacks.length) d.append(node("p","Пусто"));
    for (const s of r.inventory.stacks) pair(d,"#"+s.slot+"  "+nameOf(s.item),s.count+" шт.");
  }
  if (mod.kinetics) {
    const k=mod.kinetics;
    d.append(node("h3","Кинетика"));
    pair(d,"Скорость",summary(r));
    pair(d,"Нагрузка",fmt(k.stress)+" / "+fmt(k.capacity)+" SU");
    pair(d,"Перегрузка",k.overstressed?"Да":"Нет");
    if(k.network) pair(d,"Узлов сети",k.network.members);
  }
  if(mod.fan) {
    pair(d,"Поток",mod.fan.pushing?"От себя":"К себе");
    pair(d,"Дальность",fmt(mod.fan.distance));
  }
  function liquid(t, title) {
    d.append(node("h3",title));
    pair(d,nameOf(t.fluid)||"Пусто",fmt(t.amount_mb)+" / "+fmt(t.capacity_mb)+" mB");
    const g=node("div",null,"gauge"), v=node("div");
    v.style.width=(t.capacity_mb?100*t.amount_mb/t.capacity_mb:0)+"%";
    g.append(v);d.append(g);
  }
  if(mod.tank) liquid(mod.tank,"Резервуар");
  for(const side of ["input","output"])
    for (const t of mod.basin?.[side]||[]) liquid(t,side==="input"?"Вход":"Выход");
  if(r.block_ticking!=null) pair(d,"Тики механизмов",r.block_ticking?"Да":"Нет");
  if(r.hopper_cooldown!=null) pair(d,"Пауза воронки",r.hopper_cooldown);
  historyPanel(d,snap);
  const details=node("details");
  details.append(node("summary","Данные блока"),node("pre",json(r)));d.append(details);
}
function move(t) {stop();seek(t);}
function eventJump(direction) {
  const events=model.events;
  const t=direction>0 ? events.find(t=>t>tick) : events.findLast(t=>t<tick);
  if(t!=null) move(t);
}
function play() {
  if(timer) return stop();
  if(tick===model.end) seek(model.start);
  $("play").textContent="Ⅱ";
  timer=setInterval(()=>{
    seek(tick+1);
    if(tick>=model.end) stop();
  },1000/Number($("speed").value));
}
$("back").onclick=()=>move(tick-1);
$("next").onclick=()=>move(tick+1);
$("prev").onclick=()=>eventJump(-1);
$("skip").onclick=()=>eventJump(1);
$("play").onclick=play;
$("speed").onchange=()=>{if(timer){stop();play();}};
$("slider").oninput=()=>move(model.start+Number($("slider").value));
$("plane").onchange=()=>{layout();draw();centerBlock();};
$("reports").onchange=e=>show(Number(e.target.value));
document.addEventListener("keydown",e=>{
  if(!model || e.altKey || e.ctrlKey || e.metaKey || e.target.matches("input,select,summary"))return;
  if(e.key==="ArrowLeft") move(tick-1);
  else if(e.key==="ArrowRight") move(tick+1);
  else if(e.key===" " && !e.target.matches("button") && model.end>model.start) play();
  else return;
  e.preventDefault();
});
function compareView(suite) {
  const panel=$("comparison");
  panel.hidden=false;
  const heading=node("div",null,"bar");
  const passed=suite.cases.filter(c=>c.status==="passed").length;
  const hash=k=>suite.builds[k].sha256.slice(0,10);
  heading.append(node("h2","Регрессионные проверки"),
    node("span","A · "+hash("a")+"   /   B · "+hash("b"),"small mono"),
    node("span","Совпало "+passed+" из "+suite.total,"tag"+(suite.passed?"":" bad")));
  panel.append(heading);
  const labels={passed:"Совпало",different:"Расхождение",error:"Ошибка запуска или шага",
    candidate_failed:"Сбой B",baseline_failed:"Сбой эталона A"};
  let firstIssue;
  suite.cases.forEach((c,i)=>{
    const row=node("div",null,"case");
    const title=node("div"), info=node("div"), links=node("div",null,"row");
    title.append(node("strong",c.name),node("small",c.source==="checkpoint"?"Из снимка":"Свежая копия"));
    const step=c.step??c.failure?.step, at=c.tick??c.failure?.tick;
    info.append(node("span",labels[c.status],"tag"+(c.status==="passed"?"":" bad")));
    if(step)info.append(node("small",step+(at!=null?" · тик "+fmt(at):"")));
    if(c.diff) {
      const val=k=>c.diff.missing===k?"нет поля":JSON.stringify(c.diff[k]).slice(0,120);
      info.append(node("div",c.diff.path+" · A "+val("a")+" / B "+val("b"),"reason"));
    }
    for(const [k,message] of Object.entries(c.errors||{}))
      info.append(node("div",k.toUpperCase()+" · "+message,"reason"));
    for(const [j,key] of ["A","B"].entries()) {
      const id=i*2+j;
      const button=node("button",key);
      button.dataset.report=id;
      button.setAttribute("aria-label",c.name+" · "+key);
      button.onclick=()=>{
        show(id);
        const idx=model.steps.findIndex(s=>s.id===step);
        if(idx<0)return;
        const s=model.steps[idx];
        const t=Math.min(s.end_tick,Math.max(s.start_tick,at??s.end_tick));
        const match=c.diff?.path.match(/^\/timeline\/events\/(\d+)\/rows\/(\d+)/);
        const pos=match?s.result?.timeline?.events[match[1]]?.rows[match[2]]?.pos:s.command?.pos;
        if(validPos(pos))selected=pos.join(",");
        seek(t,idx);
        centerBlock();
      };
      if(c.status!=="passed" && !firstIssue &&
          (c.status==="baseline_failed" || c.errors?.a ? j===0 : j===1)) firstIssue=button;
      links.append(button);
    }
    row.append(title,info,links);
    panel.append(row);
  });
  if(firstIssue)firstIssue.click();else show(0);
}
function register(name,data) {
  const parsed=normalize(data);
  reports.push({name,model:parsed});
  $("reports").add(new Option(name,reports.length-1));
}
function problem(e) {
  stop();
  $("error").hidden=false;
  $("error").textContent="Ошибка открытия · "+e.message;
  $("error").onclick=null;
}
async function loadFiles(files) {
  try {
    for(const file of files) register(file.name,JSON.parse(await file.text()));
    if(files.length)show(reports.length-1);
  } catch(e) {problem(e);}
}
$("open").onclick=()=>$("files").click();
$("files").onchange=async e=>{await loadFiles([...e.target.files]);e.target.value="";};
document.addEventListener("dragover",e=>e.preventDefault());
document.addEventListener("drop",e=>{e.preventDefault();loadFiles([...e.dataTransfer.files]);});
try {
  for(const r of JSON.parse($("data").textContent)) register(r.name,r.data);
  if($("suite"))compareView(JSON.parse($("suite").textContent));
  else show(0);
} catch(e) {problem(e);}
