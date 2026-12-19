// Only dispatch named, foreground MoteShift actions. Imported keys have no
// authority to launch arbitrary programs, approve, send text or start capture.
let keySource=null,keyScope='global',layer='base',layerTimer,sourceChange=0;
const layers={base:'基础',browse:'窗口',voice:'写作',agents:'待办'};
const presets={...appLayouts,
    browse:{'left:tap':'home','right:tap':'windows','up:tap':'previous','down:tap':'next','ok:tap':'confirm','menu:hold':'baseLayer'},
    voice:{'left:tap':'voice','right:tap':'agents','up:tap':'previous','down:tap':'next','ok:tap':'confirm','menu:hold':'baseLayer'},
    agents:{'left:tap':'windows','right:tap':'agents','up:tap':'previous','down:tap':'next','ok:tap':'confirm','menu:hold':'baseLayer'}
};
function targetOS(){return state.platform==='macos'?'mac':'windows';}
function scopes(){
    const out={global:'通用键位',[targetOS()]:hostName()};
    if(keySource?.id&&!state.private)out['app-'+keySource.id]='从 '+keySource.name+' 唤起时';
    for(const [key,label] of Object.entries(layers))if(key!=='base')out['layer-'+key]=label+'层';
    return out;
}
function applySource(data){
    sourceChange++;
    if($('#chooseLayout')||$('#bindingUndo'))dismiss();
    lastBindings=null;
    keySource=data?.id&&state&&!state.private&&!state.locked?data:null;
    keyScope='global';leaveLayer();cancelGestures();
    if(page==='remote'&&state&&!state.locked)render();
}
function leaveLayer(){
    layer='base';clearTimeout(layerTimer);
    $('#layerMark')?.remove();
}
function changeLayer(next){
    if(!Object.hasOwn(layers,next)||state.locked||state.private)return;
    cancelGestures();leaveLayer();layer=next;
    if(layer!=='base')layerTimer=setTimeout(()=>{
        cancelGestures();leaveLayer();if(page==='remote'&&!dom.dialog.open)render();notify('临时层已结束，回到基础键位');
    },90000);
    if(page==='remote')render();
    else{
        $('#layerMark')?.remove();
        dom.page.querySelector('.wrap')?.insertAdjacentHTML('afterbegin',layerMark());
        notify('当前为'+layers[layer]+'层');
    }
}
function layerMark(){
    if(layer==='base'||state.locked||state.private)return '';
    return '<div class="route-banner spread" id="layerMark"><b>'+h(layers[layer])+'层 · 临时</b>'+btn('basicLayer','返回基础键位','back','textbtn')+'</div>';
}
function resolveKey(k,g){
    if(k==='power')return {action:'off',scope:'系统保留'};
    const b=state.preferences.bindings;
    for(const prefix of [layer!=='base'&&!state.private?'layer-'+layer:null,appScope(),targetOS(),'global']){
        if(!prefix)continue;
        const match=assignedKey(b,prefix,k,g);
        if(match)return {action:match.action,scope:scopes()[prefix]+(match.plan?' · '+presetTitles[match.plan]:'')};
    }
    const normal=g==='tap'?({up:'previous',down:'next',ok:'confirm',back:'back'})[k]:null;
    return {action:normal||'off',scope:'出厂'};
}
function binding(k,g){return resolveKey(k,g).action;}
function mapped(k){
    return !!k&&k!=='power'&&Object.keys(gestures).some(g=>resolveKey(k,g).scope!=='出厂');
}
function keyEditor(){
    const all=scopes();
    if(!Object.hasOwn(all,keyScope))keyScope='global';
    const reserved=chosen==='power';
    const menu=Object.entries(layers).map(([id,name])=>btn('useLayer',name,'','',
        'data-id="'+id+'" aria-pressed="'+(layer===id)+'"'+(state.private?' disabled':''))).join('');
    const fieldset=Object.entries(gestures).map(([g,name])=>{
        const entry=keyScope+':'+chosen+':'+g,legacy=keyScope+':'+chosen;
        const live=resolveKey(chosen,g);
        let stored=state.preferences.bindings[entry]??(g==='tap'?state.preferences.bindings[legacy]:null);
        if(!Object.hasOwn(scenes,stored))stored='inherit';
        const linked=currentPreset(state.preferences.bindings,keyScope);
        const scope=linked&&presets[linked][chosen+':'+g]?'预设 · '+scenes[presets[linked][chosen+':'+g]]:
            keyScope.startsWith('layer-')?'本层默认':keyScope==='global'?'出厂键位':keyScope.startsWith('app-')?'平台和通用设置':'通用设置';
        const label=live.scope+' · '+scenes[live.action];
        return field(name+'　当前 '+label,select('bind-'+g,{inherit:'继承'+scope,...scenes},stored));
    }).join('');
    return '<div><div class="pillbar" role="group" aria-label="临时键位层">'+menu+'</div><p class="small">90 秒后或失焦回到基础层。仅在轻遥前台处理。</p></div>'+
        (reserved?'<div class="alert">电源键可能触发系统动作，不开放绑定。</div>':
        field('要修改的范围',select('keyScope',all,keyScope,'data-source="'+h(keySource?.activation)+'" data-key-choice="'+h(chosen)+'" data-rev="'+h(state.revision)+'"'))+
        keyTools(keyScope)+fieldset+'<div class="actions end">'+btn('bind','保存当前键位','check','primary',state.private?'disabled':'')+'</div>');
}
function layerActions(){return {
    preset:keyPreset,undoBindings,
    useSource:()=>{
        const id=appScope();if(!id)throw Error('请从原应用重新唤起');
        keyScope=id;render();
        $('#keyScope')?.focus();
    },
    useLayer:b=>changeLayer(b.dataset.id),basicLayer:()=>changeLayer('base'),
    bind:async()=>{
        if(chosen==='power'||!Object.hasOwn(scopes(),keyScope))throw Error('请重新选择键位范围');
        const bindings={...state.preferences.bindings};
        delete bindings[keyScope+':'+chosen];
        for(const g of Object.keys(gestures)){
            const v=$('#bind-'+g).value;
            const key=keyScope+':'+chosen+':'+g;
            if(v==='inherit')delete bindings[key];else bindings[key]=v;
        }
        await saveKeys(keyScope,bindings);
    }
};}
