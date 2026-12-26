// Presets fill unassigned slots only. Per-key choices, including explicit
// off and legacy single taps, always win within the same scope.
const presetTitles={
    browser:'浏览器',editor:'代码编辑器',document:'文档与邮件',presentation:'演示文稿',player:'媒体播放器',
    browse:'窗口浏览',voice:'口述写作',agents:'助手待办'
};
const presetNotes={
    browser:'适合 Safari、Chrome、Edge 和 Firefox。切换窗口或整理选中的材料。',
    editor:'适合 VS Code、Cursor 和 Zed。先准备技术草稿，再核对助手待办。',
    document:'适合 Word、备忘录、Pages 和邮件。回到语音草稿或常用操作。',
    presentation:'适合 PowerPoint 和 Keynote。先选窗口，再进入指针面板。',
    player:'适合音乐、QuickTime 和 Spotify。打开媒体页后还需选择可用播放器。',
    browse:'在轻遥首页和窗口列表之间切换。',voice:'在语音草稿与助手之间切换。',
    agents:'在窗口列表与助手待办之间切换。'
};
const officeKeys=(left,right,holdLeft,holdRight)=>({
    'left:tap':left,'right:tap':right,'up:tap':'previous','down:tap':'next','ok:tap':'confirm',
    'left:hold':holdLeft,'right:hold':holdRight
});
const appLayouts={
    browser:officeKeys('windows','voice','home','players'),
    editor:officeKeys('voice','agents','windows','routines'),
    document:officeKeys('voice','routines','windows','agents'),
    presentation:officeKeys('windows','pointer','home','routines'),
    player:officeKeys('players','windows','home','voice')
};
const presetKey=scope=>'preset-v1:'+scope;
const appScope=()=>keySource?.id&&!state.private&&!state.locked?'app-'+keySource.id:null;
let lastBindings=null;
function presetHint(name){
    const normalized=(name||'').toLowerCase().replace(/\.exe$/,'');
    const groups={
        browser:['safari','chrome','google chrome','msedge','microsoft edge','firefox'],
        editor:['code','visual studio code','cursor','zed','code - insiders'],
        document:['word','winword','microsoft word','pages','notes','备忘录','邮件','mail','notepad','记事本','textedit','outlook'],
        presentation:['powerpnt','powerpoint','microsoft powerpoint','keynote'],
        player:['music','音乐','spotify','quicktime player','vlc'],
        agents:['codex','claude','opencode','antigravity','dsh']
    };
    return Object.keys(groups).find(k=>groups[k].includes(normalized));
}
function currentPreset(b,scope){
    const value=b[presetKey(scope)];
    return Object.hasOwn(presetTitles,value)?value:null;
}
function explicitKey(b,scope,k,g){
    const key=scope+':'+k;
    return b[key+':'+g]??(g==='tap'?b[key]:undefined);
}
function assignedKey(b,scope,k,g){
    const value=explicitKey(b,scope,k,g);
    if(value!=null)return {action:Object.hasOwn(scenes,value)?value:'off',fixed:true};
    const linked=currentPreset(b,scope),suffix=k+':'+g;
    const plugged=linked&&presets[linked]?.[suffix];
    const fallback=scope.startsWith('layer-')?presets[scope.slice(6)]?.[suffix]:null;
    const action=plugged||fallback;
    return action&&Object.hasOwn(scenes,action)?{action,plan:plugged?linked:null}:null;
}
function bindingContext(scope){
    const marker=state.revision,signal=keySource?.activation,ctx=contextVersion,view=activeView;
    return ()=>page==='remote'&&!state.locked&&!state.private&&marker===state.revision&&
        $('#keyScope')?.dataset.source===(keySource?.activation||'')&&
        $('#keyScope')?.value===scope&&$('#keyScope').dataset.keyChoice===chosen&&$('#keyScope').dataset.rev===String(marker)&&
        scope===keyScope&&Object.hasOwn(scopes(),scope)&&ctx===contextVersion&&view===activeView&&
        signal===keySource?.activation&&document.hasFocus()&&!document.hidden;
}
function matchingUndo(scope){
    const old=lastBindings;
    return old&&old.scope===scope&&old.revision===state.revision&&old.activation===keySource?.activation&&
        old.changes.every(row=>state.preferences.bindings[row.key]===row.after)?old:null;
}
async function saveKeys(scope,next,undo=false){
    return saveKeyPart('binding',()=>storeBindings(scope,next,undo));
}
async function storeBindings(scope,next,undo){
    if(!bindingContext(scope)())throw Error('键位范围已变化，请重新选择');
    const b=state.preferences.bindings,revision=state.revision,activation=keySource?.activation;
    const view=activeView,ctx=contextVersion,choice=chosen,editor=state.editorView;
    const changes=[...new Set([...Object.keys(b),...Object.keys(next)])].filter(k=>b[k]!==next[k])
        .map(key=>({key,before:b[key],after:next[key]}));
    if(!changes.length)throw Error('本次没有键位变化');
    cancelGestures();
    if(await update({bindings:next})!==true||state.revision!==revision+1||activation!==keySource?.activation||
        state.locked||state.private||page!=='remote'||view!==activeView||ctx!==contextVersion||
        choice!==chosen||scope!==keyScope||editor!==state.editorView||
        !equalPreferenceData(next,state.preferences.bindings))return false;
    lastBindings=undo?null:{scope,revision:state.revision,activation,changes};
    render();
    return true;
}
function keyTools(scope){
    const b=state.preferences.bindings,linked=currentPreset(b,scope),source=appScope(),undo=matchingUndo(scope);
    const missing=!linked&&b[presetKey(scope)];
    const label=linked?'已选「'+presetTitles[linked]+'」预设':missing?'此版本不认识已保存的预设，未启用':'未套用预设';
    return '<div class="key-plan"><div class="spread"><span>'+h(label)+'</span>'+
        btn('preset','选择预设','star','chip',state.private?'disabled':'')+'</div>'+
        (source?'<div class="spread"><small>来源 · '+h(keySource.name)+' · '+h(keySource.id.slice(-6))+'</small>'+
            (scope===source?badge('本机专属'):btn('useSource','调整此应用','','quiet chip'))+'</div>':
            '<small>要为某款应用单独设置，请在该应用中用已启用的快捷键唤起轻遥。</small>')+
        (undo?btn('undoBindings','撤回刚才的键位修改','back','quiet chip'):'')+'</div>';
}
function previewPlan(scope,id,b=state.preferences.bindings){
    const next={...b};
    if(id==='none')delete next[presetKey(scope)];
    else if(Object.hasOwn(presetTitles,id))next[presetKey(scope)]=id;
    else throw Error('请选择已有预设');
    const rows=[];
    for(const k of Object.keys(positionNames))for(const g of Object.keys(gestures)){
        if(k==='power')continue;
        const from=assignedKey(b,scope,k,g),to=assignedKey(next,scope,k,g);
        const covered=presets[currentPreset(b,scope)]?.[k+':'+g]||presets[id]?.[k+':'+g]||(scope.startsWith('layer-')&&presets[scope.slice(6)]?.[k+':'+g]);
        if(!covered)continue;
        rows.push({k,g,before:from?.action,after:to?.action,keep:!!to?.fixed});
    }
    return {rows,next};
}
function planRows(scope,id){
    const {rows}=previewPlan(scope,id);
    const preserved=rows.filter(r=>r.keep).length;
    return '<p class="small">'+h(presetNotes[id]||'移除预设。手动设置继续生效，空缺位置按原优先级继承。')+'</p>'+
        '<div class="plan-head spread"><b>本范围 · '+rows.length+' 项</b><small>保留手动设置 '+preserved+' 项</small></div>'+
        rows.map(r=>'<div class="plan-row"><span>'+h(positionNames[r.k]+' · '+gestures[r.g])+'</span>'+
            (r.keep?'<span class="small">保留自定义</span>':'<span class="small">'+h(scenes[r.before]||'继承')+' →</span>')+
            '<b>'+h(scenes[r.after]||'继承')+'</b></div>').join('')+
        '<p class="small">不会覆盖手动设置。要恢复预设中的某个动作，请把该位置改为「继承」。更高优先级的设置仍然生效。</p>';
}
function keyPreset(){
    const scope=keyScope,valid=bindingContext(scope);
    if(!valid())throw Error('请先核对键位范围与隐私设置');
    const b=state.preferences.bindings,linked=currentPreset(b,scope);
    const hint=scope===appScope()?presetHint(keySource.name):null;
    const start=linked||hint||'browse';
    const choices={...presetTitles,...(b[presetKey(scope)]?{none:'移除本范围预设'}:{})};
    confirmDialog('选择键位预设','<section id="chooseLayout"><p>仅修改「'+h(scopes()[scope])+'」'+
        (scope===appScope()?' · '+h(keySource.id.slice(-6)):'')+'</p>'+
        ([...keyChanges.values()].some(v=>v.scope===scope)?'<p class="alert">预设按已保存的键位核对。本范围还有未保存的选择，将继续暂存。</p>':'')+
        field('使用场景',select('presetId',choices,start))+pagingControls()+'<div id="reviewVersions"><div id="previewKeys"></div></div>'+
        '<p class="tip small">仅控制轻遥前台，不代替应用快捷键。电源、音量和语音键可能有系统原动作，预设不改这些键。</p></section>',
        '应用到此范围',async()=>{
            if(!valid())throw Error('来源或键位范围已变化，请重新选择');
            const id=$('#presetId').value;
            if(!Object.hasOwn(choices,id)||id!==shown)throw Error('请先查看选中的预设');
            await saveKeys(scope,previewPlan(scope,id).next);
        });
    const picker=$('#presetId'),apply=dom.dialog.querySelector('[data-action=accept]');
    let shown=null;
    const show=()=>{
        shown=picker.value;$('#previewKeys').innerHTML=planRows(scope,shown);
        $('#reviewVersions').scrollTop=0;apply.disabled=shown===linked;requestAnimationFrame(()=>reviewPage());
    };
    picker.addEventListener('change',show);show();bindPaging();
}
function undoBindings(){
    const scope=keyScope,old=matchingUndo(scope),valid=bindingContext(scope);
    if(!old||!valid())throw Error('这次修改已过期');
    confirmDialog('撤回键位修改','<p id="bindingUndo">只恢复「'+h(scopes()[scope])+'」上一次改动的 '+old.changes.length+' 项。不会改动其他设置。</p>',
        '撤回修改',async()=>{
            if(!valid()||matchingUndo(scope)!==old)throw Error('键位已变化');
            const next={...state.preferences.bindings};
            for(const row of old.changes){
                if(row.before===undefined)delete next[row.key];else next[row.key]=row.before;
            }
            await saveKeys(scope,next,true);
        });
}
