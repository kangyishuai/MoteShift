// A local explanation of a normal focused page button. This module does
// not synthesize events, call native commands, perform actions or count HID.
let rehearsal=null;
const trialPositions=['up','down','left','right','ok','back','home','menu','voice','volumeUp','volumeDown','tv','power'];
function trialEffect(plan,g,threshold,interval){
    const key=plan.key;
    if(key==='power')return {name:'系统保留',source:'不开放绑定'};
    const release=classifyRelease(plan,g==='hold'?threshold:1,g==='double',threshold);
    const fallback=release==='wait'?'tap':release;
    const resolved=plan.sources[fallback];
    const factory=fallback==='tap'&&plan.factoryTap;
    const action=factory?normalKeys[key]:scenes[resolved.action];
    const off=!factory&&resolved.action==='off';
    const source=factory?'出厂导航':resolved.scope;
    if(g==='double'&&plan.intent.double==='off'){
        return {name:off?'不分配':'分别按轻按处理',source:off?source:source+' · 首次为「'+action+'」'};
    }
    let detail=source;
    if(g==='hold'&&fallback==='tap'&&!off)detail+=' · 沿用轻按';
    if(release==='wait'&&!off)detail+=' · 等待 '+interval+' 毫秒';
    if(g==='double'&&release==='double')detail+=' · 两次合为一次';
    return {name:action,source:detail};
}

function keyTimings(){
    const times={};
    for(const key of ['hold','double']){
        const el=$('#'+key);
        if(!el||!el.value||!el.validity.valid||!Number.isInteger(el.valueAsNumber))
            throw Error('请先核对双击间隔和长按时长');
        times[key]=el.valueAsNumber;
    }
    return times;
}
function trialSettings(){
    const p=state.preferences;
    const stored={bindings:p.bindings,hold:p.hold_ms,double:p.double_ms};
    const pending={...stored};
    if(chosen!=='power'){
        const edited=Object.keys(gestures).some(g=>{
            const value=explicitKey(p.bindings,keyScope,chosen,g);
            return $('#bind-'+g)?.value!==(Object.hasOwn(scenes,value)?value:'inherit');
        });
        if(edited)pending.bindings=editedKey();
    }
    const preview=pendingBindingPreview(pending.bindings);
    pending.bindings=preview.next;
    Object.assign(pending,keyTimings());
    const changed=pending.bindings!==stored.bindings||pending.double!==stored.double||pending.hold!==stored.hold;
    return {stored,pending,changed,positions:preview.positions};
}
function cancelTrialPress(c){
    if(!c)return;
    clearTimeout(c.pair?.timer);c.pair=null;c.down=null;c.hit=null;
}
function endRehearsal(){
    cancelTrialPress(rehearsal);
    rehearsal=null;
}
function trialValid(){
    const c=rehearsal;
    return !!c&&page==='remote'&&activeView===c.view&&contextVersion===c.context&&
        state.revision===c.revision&&sourceChange===c.source&&layer===c.originalLayer&&
        !state.private&&!state.locked&&!!$('#layoutTrial')&&dom.dialog.open;
}
function paintTrial(){
    if(!trialValid())return;
    const c=rehearsal,p=c.draft?c.pending:c.stored;
    const plan=pressPlan(c.key,p.bindings,c.layer);
    for(const b of $$('#layoutTrial [data-action=trialKey]')){
        b.classList.toggle('chosen',b.dataset.key===c.key);
        b.setAttribute('aria-pressed',String(b.dataset.key===c.key));
    }
    for(const b of $$('#layoutTrial [data-action=trialLayer]'))b.setAttribute('aria-pressed',String(b.dataset.layer===c.layer));
    for(const b of $$('#layoutTrial [data-action=trialVersion]'))b.setAttribute('aria-pressed',String(b.dataset.draft===String(c.draft)));
    const shown=c.seen[c.layer+(c.draft?'Draft':'Saved')]??=new Set();
    shown.add(c.key);
    $('#trialCount').textContent='已查看 '+shown.size+' / '+trialPositions.length;
    $('#trialPosition').textContent=positionNames[c.key];
    $('#trialEffects').innerHTML=Object.entries(gestures).map(([g,label])=>{
        const effect=trialEffect(plan,g,p.hold,p.double);
        const timing=g==='tap'?'短按松开':g==='hold'?'至少 '+p.hold+' 毫秒':'间隔不超过 '+p.double+' 毫秒';
        return '<div class="trial-row" data-gesture="'+g+'"><div><b>'+label+'</b><small>'+timing+'</small></div>'+
            '<div><strong>'+h(effect.name)+'</strong><small>'+h(effect.source)+'</small></div></div>';
    }).join('');
    const note=c.key==='power'?'请只点屏幕上的电源图标。不要按实体电源键。':
        c.key==='voice'?'这是空闲页面收到 F5 时的键位。听写和转接期间，语音键由当前收音流程处理。':
        ['volumeUp','volumeDown'].includes(c.key)?'系统可能直接改变音量。演练不会发出音量指令。':
        plan.intent.double==='off'?'没有独立双击动作。真实连按时，第一次可能已切换页面或焦点。':
            '第二次需在间隔内按下。切页、失焦或换设备后，原按键不再有效。';
    $('#trialNote').textContent=note;
    const hit=c.hit,usage=$('#trialInput');
    if(hit){
        const row=$('#trialEffects [data-gesture="'+hit.g+'"]');
        row?.classList.add('simulated');
        const measured=hit.ms?hit.ms+' 毫秒':'不足 1 毫秒';
        usage.textContent='模拟'+gestures[hit.g]+' · '+(hit.g==='double'?'间隔 ':'按住 ')+measured+' · '+trialEffect(plan,hit.g,p.hold,p.double).name;
    }else usage.textContent=c.down?'正在模拟按下…':c.pair?'等待第二次点按…':'在图上单击、双击或长按';
    $('#trialMini').textContent=positionNames[c.key]+' · '+(hit?usage.textContent:
        Object.keys(gestures).map(g=>gestures[g]+' '+trialEffect(plan,g,p.hold,p.double).name).join(' · '));
    const target=c.draft&&c.pending.bindings!==c.stored.bindings?
        ' · 含「'+c.positions.map(k=>positionNames[k]).join('、')+'」在'+scopes()[c.scope]+'的未保存选择':'';
    $('#trialContext').textContent=(keySource?'来自 '+keySource.name:'当前平台和通用键位')+target;
}
function rehearse(){
    if(page!=='remote'||state.locked||state.private||dom.dialog.open||checkRun||savingKeyForm)return;
    const choices=trialSettings(),chosenLayer=choices.changed&&choices.pending.bindings!==choices.stored.bindings&&keyScope.startsWith('layer-')?keyScope.slice(6):layer;
    const c={...choices,layer:chosenLayer,draft:choices.changed,view:activeView,context:contextVersion,revision:state.revision,
        source:sourceChange,originalLayer:layer,key:chosen,scope:keyScope,seen:{}};
    rehearsal=c;
    const versions=c.changed?'<div class="pillbar" role="group" aria-label="演练版本">'+
        btn('trialVersion','已保存','','','data-draft="false"')+btn('trialVersion','含未保存修改','','','data-draft="true"')+'</div>':'';
    const previewLayers=Object.entries(layers).map(([value,name])=>btn('trialLayer',name,'','','data-layer="'+value+'"')).join('');
    confirmDialog('屏幕演练','<section id="layoutTrial"><p class="tip">仅演练普通页面按钮获得焦点时的行为。不会执行动作、保存设置或计入验键。</p>'+
        '<div class="trial-layout"><div class="trial-pad">'+handset(true,c.key)+
        '<div class="trial-short"><small id="trialMini" role="status"></small>'+btn('trialJump','查看详情','right','chip')+'</div></div><div class="stack trial-content">'+
        versions+'<div class="pillbar" role="group" aria-label="只在演练里切层">'+previewLayers+'</div><small id="trialContext"></small>'+
        '<div role="status"><div class="spread"><h2 id="trialPosition" tabindex="-1"></h2><small id="trialCount"></small></div>'+
        '<small class="trial-caption" id="trialInput"></small><div id="trialEffects"></div><p id="trialNote" class="small"></p></div>'+
        '<div class="actions">'+btn('trialPrevious','上一个键','back','chip')+btn('trialNext','下一个键','right','chip')+'</div></div></div></section>',null,null,false,'rehearsal');
    const pad=$('#layoutTrial .handset');
    pad.addEventListener('contextmenu',e=>e.preventDefault());
    pad.addEventListener('pointerdown',trialDown);
    pad.addEventListener('pointerup',trialUp);
    pad.addEventListener('pointercancel',trialCancel);
    pad.addEventListener('lostpointercapture',trialCancel);
    paintTrial();
}
function trialDown(e){
    const b=e.target.closest('[data-action=trialKey]');
    if(!b||!trialValid()||!e.isPrimary||e.button!==0||!document.hasFocus())return;
    const c=rehearsal,time=performance.now(),key=b.dataset.key;
    if(!trialPositions.includes(key))return;
    const second=c.pair?.key===key&&time<=c.pair.until;
    const gap=second?Math.floor(time-c.pair.release):0;
    cancelTrialPress(c);
    c.key=key;c.down={key,time,pointer:e.pointerId,second,gap,element:b};
    try{b.setPointerCapture(e.pointerId);}catch{cancelTrialPress(c);}
    paintTrial();
}
function trialCancel(e){
    if(!trialValid()||rehearsal.down?.pointer!==e.pointerId)return;
    cancelTrialPress(rehearsal);paintTrial();
}
function trialUp(e){
    const c=rehearsal,down=c?.down;
    if(!down||!trialValid()||down.pointer!==e.pointerId)return;
    if(!document.hasFocus()||!down.element.contains(document.elementFromPoint(e.clientX,e.clientY))){
        trialCancel(e);return;
    }
    const p=c.draft?c.pending:c.stored,time=performance.now();
    const plan=pressPlan(down.key,p.bindings,c.layer);
    const elapsed=Math.max(0,time-down.time),ms=Math.floor(elapsed);
    const result=classifyRelease(plan,elapsed,down.second,p.hold);
    c.down=null;
    if(result==='wait'){
        const pending={key:c.key,release:time,until:time+p.double};
        c.pair=pending;
        pending.timer=setTimeout(()=>{
            if(!trialValid()||c!==rehearsal||pending!==c.pair)return;
            c.pair=null;c.hit={g:elapsed>=p.hold?'hold':'tap',ms};paintTrial();
        },p.double);
    }else c.hit={g:result==='tap'&&elapsed>=p.hold?'hold':result,ms:result==='double'?down.gap:ms};
    paintTrial();
}
function trialPick(change){
    if(!trialValid())return;
    cancelTrialPress(rehearsal);
    change(rehearsal);
    paintTrial();
}
function trialMove(step){
    trialPick(c=>{const keys=trialPositions;c.key=keys[(keys.indexOf(c.key)+step+keys.length)%keys.length];});
}
function rehearsalActions(){return {
    rehearse,
    trialJump:()=>{if(trialValid()){$('#trialPosition').focus({preventScroll:true});$('#trialPosition').scrollIntoView({block:'start'});}},
    trialKey:b=>{if(b.isConnected&&rehearsal?.key!==b.dataset.key&&trialPositions.includes(b.dataset.key))trialPick(c=>{c.key=b.dataset.key;});},
    trialLayer:b=>{if(b.isConnected&&Object.hasOwn(layers,b.dataset.layer))trialPick(c=>{c.layer=b.dataset.layer;});},
    trialVersion:b=>{if(b.isConnected)trialPick(c=>{c.draft=c.changed&&b.dataset.draft==='true';});},
    trialNext:()=>trialMove(1),trialPrevious:()=>trialMove(-1)
};}
