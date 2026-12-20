// Only the selected groups are sent back. Neither file data nor a writable
// configuration is accepted from the page during a restore.
let restoreView=null,restoreAttempt=0,restorePending=null,restoreReload=false;
const restoreNames={appearance:'外观和语言',gestures:'按键时间',bindings:'可迁移键位',dictionary:'项目词表',prompts:'提示词',workflow:'听写工作流'};
const restoreFields={theme:'主题',language:'语言',scale:'界面缩放',reduce_motion:'减少动效',hold_ms:'长按',double_ms:'双击间隔',dictionary:'启用的词表',workflow:'默认工作流',custom_prompt:'自定义整理要求'};
const restoreKeep='本机服务和密钥、设备、私密清单、历史与助手待办保持不变。';
const restoreToken=k=>typeof k==='string'&&/^[a-f0-9]{32}$/.test(k);
const restoreBase=c=>({source:c.source,revision:c.revision,token:c.token});
const restoreHere=()=>!!state&&!state.private&&!state.locked&&!locking&&page==='settings'&&tab==='data'&&document.hasFocus()&&!document.hidden;
function restoreLive(c){
    return c&&restoreView===c&&restoreHere()&&c.ctx===contextVersion&&c.view===activeView&&c.revision===state.revision&&
        dom.dialog.open&&!!$('#restoreSheet')&&performance.now()<c.until;
}
function retireBackup(token){
    if(restoreToken(token))api('restore_drop',{token}).catch(()=>{});
}
function dropRestore(){
    const c=restoreView;
    if(!c)return;
    restoreView=null;
    clearTimeout(c.timer);
    retireBackup(c.token);
}
function validRestoreSummary(summary){
    const names=Object.keys(restoreNames),valid=n=>Number.isSafeInteger(n)&&n>=0;
    let prev=-1;
    return summary?.size===6&&valid(summary.ignored)&&valid(summary.skipped)&&Array.isArray(summary.groups)&&
        summary.groups.length<=names.length&&summary.groups.every(g=>{
            const now=names.indexOf(g?.id);
            if(now<=prev)return false;
            prev=now;
            return valid(g.added)&&valid(g.changed)&&valid(g.removed)&&valid(g.total)&&
                g.total>0&&g.total<=33000&&g.total===g.added+g.changed+g.removed;
        });
}
function backupExport(){
    if(!restoreHere()||dom.dialog.open)return;
    const revision=state.revision,view=activeView,ctx=contextVersion;
    confirmDialog('导出配置','<p>保存外观、按键时间、可迁移键位、词表、提示词和工作流。自定义文字也会原样保存，请先核对其中是否有私密内容。</p>'+
        '<p class="small">不含设备、服务配置、系统凭据、历史、私密清单和待办。请在 3 分钟内选好可信位置并保存。</p>'+
        peerGrant('exportOK','我已核对备份包含的内容'),'选择保存位置',async()=>{
        if(!restoreHere()||revision!==state.revision||view!==activeView||ctx!==contextVersion||!$('#exportOK')?.checked)
            throw Error('请先核对当前配置');
        const box=$('#exportOK');
        let reply;
        try{reply=await api('backup_export',{confirmed:true,revision});}
        catch{
            if(view===activeView&&!state.private&&!state.locked&&(!dom.dialog.open||box.isConnected))
                notify('导出结果未确认，请先核对目标文件。不会自动重试。',true);
            return;
        }
        if(view===activeView&&!state.private&&!state.locked&&(!dom.dialog.open||box.isConnected)&&!reply.cancelled){
            if(reply.ok!==true)throw Error('没有确认保存成功，请核对文件');
            notify('配置已导出');
        }
    });
    restoreCheckbox('exportOK');
}
function restoreCheckbox(id){
    const box=$('#'+id),accept=dom.dialog.querySelector('[data-action=accept]');
    accept.disabled=true;
    box.addEventListener('change',()=>{if(box.isConnected)accept.disabled=!box.checked;});
}
async function openRestore(source){
    if(!restoreHere()||dom.dialog.open)return;
    if(restorePending)throw Error('正在核对上次的恢复结果');
    if(restoreReload)throw Error('请先读取最新设置');
    const attempt=++restoreAttempt,view=activeView,revision=state.revision;
    const current=()=>attempt===restoreAttempt&&view===activeView&&revision===state.revision&&restoreHere()&&!dom.dialog.open;
    let selection;
    if(source==='file'){
        const picked=await api('restore_choose',{choose:true,revision});
        if(picked.cancelled)return;
        if(!restoreToken(picked.selection))throw Error('文件选择未确认，请重新选择');
        selection=picked.selection;
        for(let n=0;n<40&&!document.hasFocus();n++)await new Promise(done=>setTimeout(done,50));
        if(!current()){retireBackup(selection);return;}
    }
    const ctx=contextVersion,cycle=focusCycle,began=performance.now();
    const fresh=()=>current()&&ctx===contextVersion&&cycle===focusCycle;
    let p;
    try{p=await api('restore_preview',{source,selection,revision});}
    catch(e){retireBackup(selection);if(fresh())throw e;return;}
    if(!fresh()){retireBackup(p?.token);return;}
    if(!restoreToken(p?.token)||p.source!==source||p.revision!==revision||!validRestoreSummary(p.summary)||
        !Number.isSafeInteger(p.remaining)||p.remaining>180000||p.remaining<=performance.now()-began){
        retireBackup(p?.token);throw Error('预览结果已变化，请重新检查');
    }
    const c={source,token:p.token,revision,ctx,view,summary:p.summary,until:began+p.remaining,picks:new Set(),request:0};
    restoreView=c;
    c.timer=setTimeout(()=>{
        if(restoreView!==c)return;
        dismiss();
        if(!state.locked&&!state.private)notify(c.writing?'未确认恢复结果，请重新检查本机设置':'预览到期，未继续恢复',true);
    },Math.max(0,c.until-performance.now()));
    restoreOptions(c);
}
function restoreCount(g){
    return [[g.added,'新增'],[g.changed,'修改'],[g.removed,'移除']].filter(x=>x[0]).map(x=>x[1]+' '+x[0]).join(' · ')+' 行';
}
function restoreOptions(c){
    const {groups,ignored,skipped}=c.summary;
    const headline=c.source==='file'?'导入配置':'恢复上一版';
    const tip=ignored||skipped?'<p class="small">已跳过 '+ignored+' 个本机专用字段和 '+skipped+' 项不可迁移的键位。</p>':'';
    if(!groups.length){
        confirmDialog(headline,'<div id="restoreSheet"><p>可迁移内容与当前设置相同，无需恢复。</p>'+tip+'</div>',null,null,false,'restore');
        return;
    }
    const choices=groups.map(g=>'<div class="restore-line"><label class="peer-check"><input type="checkbox" data-restore="'+g.id+'" '+(c.picks.has(g.id)?'checked':'')+'><span><b>'+restoreNames[g.id]+'</b><small>'+restoreCount(g)+'</small></span></label>'+
        btn('restoreDetails','查看','right','quiet chip','data-group="'+g.id+'" aria-label="查看'+restoreNames[g.id]+'差异"')+'</div>').join('');
    const body='<div class="stack" id="restoreSheet"><p>有 '+groups.length+' 组差异。可先查看原值和新值，只勾选想恢复的组。</p>'+
        '<div id="restoreChoices">'+choices+'</div><div class="spread"><small id="restoreNumber" role="status"></small>'+
        btn('restoreToggle','全选','','quiet chip','id="restoreToggle"')+'</div>'+tip+'<p class="small">'+restoreKeep+'</p></div>';
    confirmDialog(headline,body,'核对所选',()=>reviewRestore(c),false,'restore');
    c.step='select';c.request++;
    for(const box of $$('[data-restore]'))box.addEventListener('change',()=>{
        if(!restoreLive(c)||!box.isConnected||c.step!=='select')return;
        if(box.checked)c.picks.add(box.dataset.restore);else c.picks.delete(box.dataset.restore);
        c.request++;restoreTotals(c);
    });
    restoreTotals(c);
}
function restoreTotals(c){
    // A newer selection owns the commit button. Completion of the old
    // promise cannot dismiss a newer dialog or re-enable its controls.
    dialogCommit=()=>reviewRestore(c);
    $('#restoreNumber').textContent='已选 '+c.picks.size+' / '+c.summary.groups.length+' 组';
    $('#restoreToggle').textContent=c.picks.size===c.summary.groups.length?'取消全选':'全选';
    dom.dialog.querySelector('[data-action=accept]').disabled=!c.picks.size;
}
function compareLabel(v){
    if(v.field==='project')return '词表 · '+markedText(v.key);
    if(v.field==='term')return markedText(v.key)+' · 第 '+v.position+' 项';
    if(v.field==='prompt')return '提示词 · 第 '+v.position+' 项';
    if(v.field==='binding')return '键位 · '+markedText(v.key);
    return h(restoreFields[v.field]);
}
function compareValue(field,v){
    if(v===null)return '<span class="small">无此项</span>';
    const visible=value=>'<bdi>'+markedText(value)+'</bdi>';
    if(field==='prompt')return '<b>'+visible(v.name)+'</b>'+visible(v.text);
    if(field==='term')return visible(v.source)+(v.replacement?'<small>替换为</small>'+visible(v.replacement):'<small>仅作热词</small>');
    if(field==='project')return h(v)+' 项';
    if(field==='theme')return h(({system:'跟随系统',dark:'深色',light:'浅色'})[v]);
    if(field==='language')return v==='zh'?'中文':'English';
    if(field==='workflow')return h(v)+' · '+h(workflowOptions[v]);
    if(field==='reduce_motion')return v?'开启':'关闭';
    if(field==='scale')return h(v)+'%';
    if(['double_ms','hold_ms'].includes(field))return h(v)+' 毫秒';
    if(field==='binding'&&Object.hasOwn(scenes,v))return h(scenes[v])+' · '+h(v);
    return v===''?'<span class="small">空白</span>':visible(v);
}
function restoreDiff(row){
    const tag=row.before===null?'新增':row.after===null?'移除':'修改';
    const cell=(title,value)=>'<div class="restore-cell"><small>'+title+'</small>'+compareValue(row.field,value)+'</div>';
    return '<article class="restore-change"><h3>'+tag+' · '+compareLabel(row)+'</h3><div class="restore-pair">'+cell('当前',row.before)+cell('恢复后',row.after)+'</div></article>';
}
async function restorePage(c,group,page,query=''){
    const item=c.summary.groups.find(v=>v.id===group),size=c.summary.size;
    if(!item||page<0||page*size>=item.total||!restoreLive(c)||c.writing)return;
    if(c.step==='select')restoreTotals(c);
    const request=++c.request;
    let result;
    try{result=await api('restore_page',{...restoreBase(c),group,page,query});}
    catch(e){if(request===c.request&&restoreLive(c))throw e;return;}
    if(!restoreLive(c)||request!==c.request)return;
    const d=result?.data;
    if(result?.token!==c.token||d?.id!==group||d.page!==page||d.query!==query||!Number.isSafeInteger(d.total)||
        d.total<0||d.total>item.total||!query.trim()&&d.total!==item.total||!Array.isArray(d.rows)||
        d.rows.length!==Math.min(size,d.total-page*size))throw Error('差异已变化，请重新预览');
    c.step='details';c.group=group;c.page=page;c.query=query;
    const controls='<div class="actions">'+btn('restorePrev','','left','chip quiet','aria-label="上一页" '+(page?'':'disabled'))+
        '<small>'+(page+1)+' / '+Math.ceil(d.total/size)+'</small>'+btn('restoreNext','','right','chip quiet','aria-label="下一页" '+((page+1)*size>=d.total?'disabled':''))+'</div>';
    const pages=d.total>size?controls:'';
    const filter=item.total>size?'<div class="restore-find">'+
        input('restoreSearch',query,'筛选原值或新值','autocomplete="off" spellcheck="false" aria-label="筛选差异" maxlength="120"')+
        btn('restoreFind','筛选','','chip')+(query?btn('restoreReset','清除','','chip quiet'):'')+'</div>':'';
    const count=query?'匹配 '+d.total+' / '+item.total+' 行 · 仍按整组恢复':restoreCount(item);
    const body='<div class="stack" id="restoreSheet">'+filter+'<div class="spread"><small role="status">'+count+'</small>'+pages+'</div>'+
        '<div class="stack" id="restoreDiff">'+(d.rows.map(restoreDiff).join('')||'<p>没有匹配的差异。</p>')+'</div>'+pages+'</div>';
    confirmDialog(restoreNames[group]+'差异',body,'返回选择',()=>restoreOptions(c),false,'restore');
    const inputBox=$('#restoreSearch');
    if(inputBox){
        inputBox.addEventListener('input',()=>{
            if(!inputBox.isConnected||!restoreLive(c))return;
            c.request++;
            for(const b of $$('[data-action=restorePrev],[data-action=restoreNext]')){
                b.disabled=inputBox.value!==query||(b.dataset.action==='restorePrev'?!page:(page+1)*size>=d.total);
            }
        });
        inputBox.addEventListener('keydown',e=>{
            if(e.key==='Enter'&&!e.isComposing&&e.keyCode!==229&&!e.repeat){
                e.preventDefault();e.stopPropagation();$('[data-action=restoreFind]')?.click();
            }
        });
    }
}
async function reviewRestore(c){
    if(!restoreLive(c)||!c.picks.size||c.step!=='select'||c.writing)throw Error('请重新选择恢复范围');
    const chosen=c.summary.groups.filter(v=>c.picks.has(v.id));
    const groups=chosen.map(v=>v.id),request=++c.request;
    let proof;
    try{proof=await api('restore_review',{...restoreBase(c),groups});}
    catch(e){
        if(restoreLive(c)&&request===c.request)throw e;
        return;
    }
    if(!restoreLive(c)||request!==c.request)return;
    if(proof?.token!==c.token||proof.source!==c.source||proof.revision!==c.revision||!restoreToken(proof.receipt)||
        JSON.stringify(proof.summary)!==JSON.stringify(c.summary)||JSON.stringify(groups)!==JSON.stringify(proof.groups))
        throw Error('恢复范围无法确认，请返回重新核对');
    const body='<div class="stack" id="restoreSheet"><div class="stack" id="restoreProof"><p>将从'+(c.source==='file'?'所选文件':'上一版快照')+'恢复以下 '+groups.length+' 组。</p>'+
        chosen.map(g=>'<div class="restore-line"><b>'+restoreNames[g.id]+'</b><small>'+restoreCount(g)+'</small></div>').join('')+
        '<p class="small">只替换所选组。未选组不变。当前的可迁移设置会成为新的上一版，先前的快照将被替换。</p><p class="small">'+restoreKeep+'</p></div>'+
        btn('restoreBack','返回调整','left','quiet chip')+peerGrant('restoreOK','已核对选中的组，确认替换本机设置')+'</div>';
    c.step='confirm';
    confirmDialog('确认恢复范围',body,'恢复所选',()=>commitRestore(c,proof),true,'restore');
    c.shown=$('#restoreProof').innerHTML;restoreCheckbox('restoreOK');
}
function restoreRecoveryPanel(){
    return restoreReload?'<section class="panel"><p role="status" class="alert">先前的恢复结果需要核对。请保留未保存的输入，再读取最新设置。</p>'+
        btn('restoreReload','读取最新设置','refresh')+'</section>':'';
}
function offerRestoreReload(){
    restoreReload=true;
    const region=$('#restoreRecovery');
    if(!region||page!=='settings'||tab!=='data')return;
    region.hidden=false;region.innerHTML=restoreRecoveryPanel();
}
async function reloadRestore(b){
    if(!restoreHere()||dom.dialog.open||!b.isConnected||!restoreReload||b.disabled)return;
    const ctx=contextVersion,view=activeView,attempt=++restoreAttempt,cycle=focusCycle,revision=state.revision;
    const fresh=()=>restoreHere()&&restoreReload&&!dom.dialog.open&&b.isConnected&&view===activeView&&attempt===restoreAttempt&&
        ctx===contextVersion&&cycle===focusCycle&&revision===state.revision;
    b.disabled=true;
    try{
        const next=await api('snapshot');
        if(!fresh())return;
        if(next?.locked||next?.private||!next?.preferences||!Number.isSafeInteger(next.revision)||next.revision<revision||
           next.edit!==state.edit||next.draft!==state.draft)throw Error('本机状态已变化，请回主页重新检查');
        restoreReload=false;applySource(null);wordBrowser=null;refreshCycle++;state=next;render();notify('已读取最新设置');
    }catch(e){if(fresh())notify(e.message||'读取失败，请重试',true);}
    finally{if(b.isConnected)b.disabled=false;}
}
function readRestored(next,c){
    if(!restoreHere()||activeView!==c.view||contextVersion!==c.ctx||dom.dialog.open)return false;
    if(state.locked||state.private||!next||next.locked||next.private||next.revision!==c.revision+1||
        state.revision!==c.revision||next.edit!==state.edit||next.draft!==state.draft||!next.preferences)return false;
    for(const k of ['services','selected','microphone','history_minutes','private_apps','boundary']){
        if(JSON.stringify(next.preferences[k])!==JSON.stringify(state.preferences[k]))return false;
    }
    leaveLayer();applySource(null);keyScope='global';lastBindings=null;wordBrowser=null;refreshCycle++;
    restoreReload=false;state=next;render();return true;
}
async function syncRestore(c){
    if(restorePending!==c||!c.finished||!document.hasFocus()||document.hidden||state.private||state.locked)return;
    const ctx=contextVersion;
    const next=await api('snapshot').catch(()=>null);
    if(restorePending!==c||ctx!==contextVersion||state.private||state.locked||!document.hasFocus())return;
    restorePending=null;
    if((!restoreHere()||activeView!==c.view||c.ctx!==ctx||dom.dialog.open)&&(!next||next.revision!==state.revision)){
        offerRestoreReload();
        notify('恢复结果待核对。请保留当前输入，再到「设置 → 数据」读取最新设置。',true);
        return;
    }
    if(c.committed){
        if(!readRestored(next,c))offerRestoreReload();
        notify('所选配置已写入，首次回读未确认。请核对当前设置。',true);
    }
    else if(next?.revision===state.revision&&state.revision===c.revision)notify('未发现本次配置变化，请重新核对。',true);
    else{
        if(!readRestored(next,c))offerRestoreReload();
        notify('恢复回执未确认，请核对当前设置。不会自动重试。',true);
    }
}
async function commitRestore(c,proof){
    if(!restoreLive(c)||restorePending||c.writing||c.step!=='confirm'||!$('#restoreOK')?.checked||
        $('#restoreProof')?.innerHTML!==c.shown)throw Error('本次确认已变化，请重新核对');
    c.writing=true;restorePending=c;
    try{
        const next=await api('restore_apply',{...restoreBase(c),confirmed:true,proof});
        c.finished=true;c.committed=next?.committed===true&&next.reload===true;
        const valid=restoreLive(c);
        if(restoreView===c)dismiss();
        if(valid&&readRestored(next,c)){restorePending=null;notify('已恢复所选设置，可在「恢复上一版」撤回');}
        else await syncRestore(c);
    }catch{
        c.finished=true;
        if(restoreView===c)dismiss();
        await syncRestore(c);
    }
}
window.addEventListener('focus',()=>{if(restorePending)syncRestore(restorePending);});
document.addEventListener('visibilitychange',()=>{
    if(document.hidden&&restoreView)dismiss();
    if(!document.hidden&&restorePending)syncRestore(restorePending);
});
function backupActions(){
    const act=(b,f)=>{const c=restoreView;if(b.isConnected&&restoreLive(c)&&!c.writing)return f(c);};
    return {
        restoreReload:reloadRestore,backup:backupExport,import:()=>openRestore('file'),rollback:()=>openRestore('previous'),
        restoreDetails:b=>act(b,c=>restorePage(c,b.dataset.group,0)),
        restoreFind:b=>act(b,c=>restorePage(c,c.group,0,$('#restoreSearch').value)),
        restoreReset:b=>act(b,c=>restorePage(c,c.group,0)),
        restorePrev:b=>act(b,c=>restorePage(c,c.group,c.page-1,c.query)),
        restoreNext:b=>act(b,c=>restorePage(c,c.group,c.page+1,c.query)),
        restoreBack:b=>act(b,restoreOptions),
        restoreToggle:b=>act(b,c=>{
            c.request++;c.picks.clear();
            const all=$$('[data-restore]'),pick=all.some(v=>!v.checked);
            for(const v of all){v.checked=pick;if(pick)c.picks.add(v.dataset.restore);}
            restoreTotals(c);
        })
    };
}
