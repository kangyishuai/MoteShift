// The bounded in-memory list is independent of the editable text,
// undo and saved service selection. No automatic removal on saturation.
let cleanupView=null,cleanupRead=null;
// A pending row can disappear between the two physical clicks of a
// double-click. Leave the first stop immediate, including for the keyboard.
// Only protect the next row that moved under the same pointer.
let movedTake=null;
function shiftedTake(e,button){
    const row=button.closest('#segments article[data-job]');
    if(!row||!e.detail){movedTake=null;return false;}
    const point={x:e.clientX,y:e.clientY,job:row.dataset.job,attempt:row.dataset.attempt,
        view:activeView,when:performance.now()};
    const prior=movedTake;
    if(prior&&prior.view===point.view&&(prior.job!==point.job||prior.attempt!==point.attempt)&&
        Math.abs(prior.x-point.x)<=8&&Math.abs(prior.y-point.y)<=8&&
        (e.detail>1||point.when-prior.when<900)){
        movedTake.when=point.when;
        notify('列表刚刚移动，请核对下一段后再操作。');return true;
    }
    movedTake=['discardAudio','cancelRetake','adopt','undoTake'].includes(button.dataset.action)?point:null;
    return false;
}
document.addEventListener('pointermove',e=>{
    if(movedTake&&(Math.abs(e.clientX-movedTake.x)>8||Math.abs(e.clientY-movedTake.y)>8))movedTake=null;
});
function segmentLimit(v=voiceStatus,continuous=false){
    if(cleanupRead)return '请先重新读取片段列表。';
    const space=v.capacity;
    if(!space)return '';
    if(space.remaining===0)return v.rows?.some(t=>t.adopted)?
        '片段位置已用完。请清理已采用的片段，或移除不再需要的片段。':
        '片段位置已用完。请先核对并采用需要的文字，或移除不再需要的片段。';
    if(continuous&&v.group&&space.batchLeft===0)return '本批已开始过 32 段。已移除的片段也会计入，请先结束本批。';
    if(space.active>=space.concurrency)return '已有四段正在处理，请稍候。';
    return '';
}
function requireSegmentSpace(continuous=false){
    const reason=segmentLimit(voiceStatus,continuous);
    if(reason)throw Error(reason);
}
function segmentStatus(v){
    const c=v.capacity;
    if(!c)return '';
    const reason=segmentLimit(v,true);
    return '<div class="segment-space" role="status"><span class="small">'+
        '已用 '+h(c.limit-c.remaining)+' / '+h(c.limit)+' 段 · 剩余 '+h(c.remaining)+' 段</span>'+
        (reason?'<p class="alert">'+h(reason)+'</p>':'')+'</div>';
}
function segmentList(v=voiceStatus){
    return {editorView:state.editorView,revision:state.revision,edit:state.edit,destination:v.destination?.tag,group:v.group??null,
        rows:(v.rows||[]).map(s=>({job:s.job,attempt:s.attempt,group:s.group??null,adopted:!!s.adopted,
            rememberable:!!s.rememberable,ready:s.text!=null,failed:s.error!=null}))};
}
function sameSegments(a,b){
    if(!b||!Array.isArray(b.rows)||b.rows.length!==a.rows.length||
        !['editorView','revision','edit','destination','group'].every(k=>a[k]===b[k]))return false;
    return a.rows.every((v,i)=>Object.keys(v).every(k=>v[k]===b.rows[i]?.[k]));
}
function retiredSlots(rows){
    if(!rows.length)return '';
    const eligible=rows.some(v=>savePointButton(v)&&v.serviceId!==state.recognizerPoint?.id);
    const hint=eligible?' · 可记住识别服务':'';
    const open=$('#usedTakes')?.open?' open':'';
    return '<details class="retired-takes" id="usedTakes"'+open+'><summary>已采用 '+rows.length+' 段'+hint+'</summary>'+
        '<p class="small">这些片段曾经放入草稿。若后来修改或撤回，当前草稿可能已不同。</p>'+
        '<div class="stack">'+rows.map(takeRow).join('')+'</div></details>';
}
function mediaRows(){
    if(!hasSegments()||state.private||state.locked)return '';
    const visible=voiceStatus.rows.filter(visibleSegment),used=visible.filter(t=>t.adopted),pending=visible.filter(t=>!t.adopted);
    const disabled=voiceStatus.phase!=='idle'||voiceStatus.speech?.phase&&voiceStatus.speech.phase!=='idle';
    return '<section class="panel stack"><div class="spread"><h2>口述与整理</h2>'+
        (used.length?btn('cleanSegments','清理已采用的 '+used.length+' 段','trash','chip',disabled?'disabled':''):'')+'</div>'+
        segmentStatus(voiceStatus)+retiredSlots(used)+
        (pending.length?'<div class="spread"><h3>待核对 '+pending.length+' 段</h3><small>按开始顺序排列</small></div>'+
            pending.map(takeRow).join(''):'')+'</section>';
}
function retireCleanup(token){
    if(windowToken(token))api('segments_drop',{token}).catch(()=>{});
}
function closeCleanup(){
    const c=cleanupView;
    if(!c)return;
    cleanupView=null;clearTimeout(c.timer);retireCleanup(c.token);
    if(c.sent||c.refresh){
        cleanupRead={editorView:c.list.editorView};
        paintCleanupCheck();
    }
    $('#cleanupOffer')?.replaceChildren();
}
function updateCleanup(){
    const c=cleanupView;
    if(c&&!c.sent&&(!sameSegments(c.list,segmentList())||voiceStatus.phase!=='idle')){
        stopCleanup(c,'片段有变化，请重新选择');
    }
}
function cleanupHere(c){
    return c===cleanupView&&draftVisible()&&dom.dialog.open&&$('#cleanupOffer')&&
        c.view===activeView&&c.context===contextVersion&&c.generation===inventoryVersion&&
        c.until>performance.now()&&sameSegments(c.list,segmentList())&&voiceStatus.phase==='idle'&&!reconciliation&&!queuedDraft;
}
function stopCleanup(c,message){
    if(cleanupView!==c)return;
    const own=dom.dialog.open&&$('#cleanupOffer');
    closeCleanup();
    if(own)dismiss();
    if(draftVisible())notify(message,true);
}
function paintCleanupCheck(){
    const box=$('#segmentCheck');
    if(!box||page!=='voice'||state.private||state.locked)return;
    const pending=cleanupRead;
    if(pending)clearReading();
    box.hidden=!pending;
    box.innerHTML=pending?'<div class="alert spread"><span>'+(pending.reading?'正在读取当前片段…':'上次结果未确认。请重新读取当前片段，不会再次移除。')+'</span>'+
        (pending.reading?'':btn('reloadSegments','重新读取列表','refresh','chip'))+'</div>':'';
    $('#segments').hidden=!!pending||!hasSegments();
    if(voiceStatus.phase==='idle')$('#captureButtons').innerHTML=mediaButtons();
    $('#grouping').innerHTML=grouping();
    if($('#flowAction')?.dataset.action==='rewrite')$('#flowAction').disabled=!!segmentLimit();
    const live=$('#liveControls');
    if(live){live.innerHTML=liveControls();live.hidden=!live.firstElementChild;}
}
async function checkCleanup(){
    const t=cleanupRead;
    if(!t||t.reading||cleanupView||!draftVisible()||dom.dialog.open)return;
    if(t.editorView!==state.editorView){cleanupRead=null;paintCleanupCheck();return;}
    const view=activeView,context=contextVersion;
    t.reading=true;paintCleanupCheck();
    const fresh=await api('voice_state').catch(()=>null);
    if(t!==cleanupRead)return;
    t.reading=false;
    if(view!==activeView||context!==contextVersion||!draftVisible()||dom.dialog.open){
        paintCleanupCheck();
        if(draftVisible()&&!dom.dialog.open)queueMicrotask(checkCleanup);
        return;
    }
    if(fresh?.type!=='voice'||!Array.isArray(fresh.rows)||fresh.capacity?.remaining!==16-fresh.rows.length){
        paintCleanupCheck();return;
    }
    cleanupRead=null;voiceEvent(fresh);paintCleanupCheck();
    notify('已重新读取当前列表。请核对片段，没有重复移除。');
}
async function cleanSegments(button,only=null){
    if(cleanupView||cleanupRead||dom.dialog.open||!button.isConnected||!draftVisible())return;
    if(voiceStatus.phase!=='idle')throw Error('请先结束当前收音');
    draftReady();
    const rows=voiceStatus.rows.filter(s=>only?s.job===only:s.adopted),start=performance.now();
    if(!rows.length||rows.some(s=>!s.text&&!s.error||s.capturing||s.retaking))throw Error('片段已变化，请重新核对');
    const c={view:activeView,context:contextVersion,generation:inventoryVersion,list:segmentList(),until:start+45000};
    cleanupView=c;
    confirmDialog(only?'核对移除的片段':'核对已采用片段','<p id="cleanupOffer" role="status">正在核对当前片段…</p>',null,null,false,'cleanup');
    try{
        const offer=await api('segments_review',{list:c.list,only,review:true});
        if(c!==cleanupView){retireCleanup(offer?.token);return;}
        c.token=offer?.token;
        const jobs=rows.map(s=>s.job);
        if(!windowToken(c.token)||offer?.only!==only||!cleanupHere(c)||!sameSegments(c.list,offer.list)||
            JSON.stringify(offer.jobs)!==JSON.stringify(jobs)||new Set(jobs).size!==jobs.length||
            !Number.isSafeInteger(offer.remaining)||offer.remaining<=0||offer.remaining>45000||
            start+offer.remaining<=performance.now())throw Error('清单已变化，请重新核对');
        c.until=start+offer.remaining;
        const kept=c.list.rows.filter(s=>!jobs.includes(s.job)),keep=kept.length;
        const ends=!!c.list.group&&!kept.some(v=>v.group===c.list.group)&&rows.some(v=>v.group===c.list.group);
        const after={...c.list,rows:kept,group:ends?null:c.list.group};
        const warning=only&&!rows[0].adopted?'这段还未放入草稿。移除后不能找回原文或重新识别对应录音。':
            '采用后可能已修改或撤回。清理后无法从片段列表找回，请先核对草稿。';
        const groupNote=ends?'这是本批最后一段。移除后会结束本批。':
            only&&rows[0].group&&!rows[0].adopted?'本批合并时将跳过这段。其他段的先后顺序不变。':'';
        const body='<div id="cleanupOffer" class="stack"><p>仅从片段列表移除以下 '+jobs.length+' 段。保留其他 '+keep+' 段、当前草稿、撤回、历史和已记住的服务。请在 45 秒内核对。</p>'+
            '<p class="alert">'+warning+groupNote+'</p>'+
            (rows.some(v=>savePointButton(v)&&v.serviceId!==state.recognizerPoint?.id)?
                '<p class="small">清理后不能再用这些片段记住识别服务。需要时请先展开「已采用」并点「记住此服务」。</p>':'')+
            rows.map(v=>'<section class="panel inset"><div class="spread"><b>第 '+v.order+' 段</b><small>'+h(v.service)+
                '</small></div><p tabindex="0" class="limit">'+markedText(v.text||v.error)+'</p></section>').join('')+'</div>'+
            '<label class="peer-check"><input id="cleanupChecked" type="checkbox">我已核对，不再需要所列片段</label>';
        confirmDialog(only?'移除第 '+rows[0].order+' 段':'清理已采用的片段',body,only?'移除这段':'清理这 '+jobs.length+' 段',async()=>{
            if(c.sent)return;
            if(!cleanupHere(c)||!$('#cleanupChecked')?.checked||$('#cleanupOffer').innerHTML!==c.shown){
                stopCleanup(c,'内容或选择已变化，请重新核对');return;
            }
            c.sent=true;
            const reply=await api('segments_apply',{token:c.token,list:c.list,jobs,only,confirmed:true}).catch(()=>null);
            if(c!==cleanupView)return;
            if(!cleanupHere(c)||reply?.token!==c.token||JSON.stringify(reply.removed)!==JSON.stringify(jobs)||
                reply.state?.type!=='voice'||!sameSegments(after,segmentList(reply.state))){
                stopCleanup(c,'请核对片段列表，不会自动重复清理');return;
            }
            cleanupView=null;clearTimeout(c.timer);dismiss();
            voiceEvent(reply.state);
            notify(ends?'已移除本批最后一段，本批已结束。':'已移除 '+jobs.length+' 段，草稿和撤回均已保留。');
        },true,'cleanup');
        c.shown=$('#cleanupOffer').innerHTML;
        const accept=dom.dialog.querySelector('[data-action=accept]');
        accept.disabled=true;
        $('#cleanupChecked').addEventListener('change',e=>{accept.disabled=c.sent||!e.target.checked;});
        c.timer=setTimeout(()=>stopCleanup(c,'本次核对已过期，请查看当前列表'),Math.max(0,c.until-performance.now()));
    }catch(e){c.refresh=true;stopCleanup(c,e.message||'请重新核对片段');}
}
window.addEventListener('focus',checkCleanup);
document.addEventListener('visibilitychange',()=>{
    if(document.hidden&&cleanupView)stopCleanup(cleanupView,'已退出本次核对');
    else if(!document.hidden)void checkCleanup();
});
