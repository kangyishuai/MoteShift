// Local draft edits are single-use. Retain one pending correlation and,
// if the user keeps typing, their unsaved text until they decide which to keep.
let draftTurn=0,reconciliation=null,editorAway=false,draftLife=0,privateDraftCheck=null,draftMarker=0;
function holdInput(t,active){
    if(!t||!!t.guard===active)return;
    t.guard=active;
    window.ipc?.postMessage(JSON.stringify({type:'draft_guard',editorView:t.query.editorView,marker:String(++draftMarker),active}));
}
function trackInput(user){
    queuedDraft??={query:{editorView:state.editorView}};
    queuedDraft.user=user;holdInput(queuedDraft,true);
    return queuedDraft;
}
function finishInput(t,user){
    if(!t||t!==queuedDraft||user!==t.user)return;
    holdInput(t,false);queuedDraft=null;
}
function acceptWipe(payload){
    if(!state.private||state.locked||payload?.editorView!==state.editorView||payload.wipe!==payload.edit||
        numberStamp(payload.wipe)==null||numberStamp(payload.wipe)<numberStamp(state.wipe)||
        payload.wipe===state.wipe&&!privateDraftCheck?.wiping)return;
    forgetDraftRecovery();contextVersion++;userEdit++;
    state.draft='';state.undo=false;state.edit=payload.edit;state.wipe=payload.wipe;
    state.restoredSelection=null;manualCaret=null;badSelection=null;rememberedRange=null;
    voiceStatus={phase:'idle'};
    if(page==='voice'){
        if(dom.dialog.open)dismiss();
        paintDraftNotice();
        const input=$('#editor');
        if(input){input.value='';input.readOnly=false;$('#charCount').textContent='0 字';selectionHint();}
    }
}
function forgetDraftRecovery(){
    draftLife++;privateDraftCheck=null;
    holdInput(queuedDraft,false);queuedDraft=null;
    holdInput(reconciliation,false);
    reconciliation=null;
}
function privateCheckNotice(){
    return state.private&&privateDraftCheck&&(privateDraftCheck.wiping||!privateDraftCheck.sending);
}
function beginPrivateEdit(v,life,view){
    const note=privateCheckNotice();
    privateDraftCheck={v,life,view,sending:true};
    if(note)paintDraftNotice();
    return privateDraftCheck;
}
async function checkPrivateInput(){
    const t=privateDraftCheck;
    const safe=()=>t&&privateDraftCheck===t&&state.private&&!state.locked&&page==='voice'&&!dom.dialog.open&&
        !editorAway&&!document.hidden&&document.hasFocus()&&t.v===userEdit&&t.life===draftLife&&t.view===state.editorView;
    if(!safe()||t.reading||t.sending)return;
    const view=activeView;
    t.reading=true;paintDraftNotice();
    const fresh=await api('snapshot').catch(()=>null);
    t.reading=false;
    if(privateDraftCheck===t)paintDraftNotice();
    if(!safe()||view!==activeView)return;
    if(!fresh){notify('未确认这次输入。离开窗口会清空私密草稿。',true);return;}
    if(t.wiping){
        // A read can confirm an empty, cleared epoch. Never restore the
        // text from a focus loss, even if this read overtook the clear.
        if(!fresh.private||fresh.locked||fresh.editorView!==t.view){cover();return;}
        if(fresh.draft===''&&fresh.wipe===fresh.edit)acceptWipe(fresh);
        else if(t.explicit&&fresh.edit===t.edit&&fresh.wipe===state.wipe&&fresh.draft===state.draft){
            privateDraftCheck=null;paintDraftNotice();
            if($('#editor'))$('#editor').readOnly=false;
            notify('本机没有清空，原稿已保留。',true);
        }else notify('未能核实清空。可重新核对，离开窗口会清空私密草稿。',true);
        return;
    }
    privateDraftCheck=null;paintDraftNotice();
    if(fresh.locked||!fresh.private||fresh.editorView!==t.view){cover();return;}
    state.edit=fresh.edit;state.wipe=fresh.wipe;
    if(fresh.draft!==state.draft){
        state.draft=fresh.draft;
        const input=$('#editor');
        if(input){input.value=state.draft;selectionHint();$('#charCount').textContent=[...state.draft].length+' 字';}
        notify('未保留上次私密修改，请核对当前文字。',true);
    }
}
const draftVisible=()=>state&&page==='voice'&&!state.private&&!state.locked&&!locking&&
    !editorAway&&document.hasFocus()&&!document.hidden;
const draftText=s=>s.replace(/\r\n?/g,'\n');
function draftEnvelope(data){
    return {before:state.draft,edit:state.edit,...data,confirmed:true,revision:state.revision,
        editorView:state.editorView,turn:String(++draftTurn)};
}
function draftQuery(operation,r){
    return {operation,turn:r.turn,edit:r.edit,revision:r.revision,editorView:r.editorView};
}
function matchingReceipt(q,result){
    const p=result?.draftReceipt,before=numberStamp(q.edit);
    return !!p&&before!=null&&p.turn===q.turn&&p.editorView===q.editorView&&p.operation===q.operation&&
        p.revision===q.revision&&p.prior===q.edit&&p.edit===result.edit&&numberStamp(p.edit)===before+1n;
}
function reviewedEdit(kind,r){
    if(kind==='undo_draft')return {takes:[]};
    if(kind==='clear_draft')return {expected:'',range:null,takes:[]};
    const span=r.span,body=kind==='voice_group_adopt'?r.words.join('\n'):kind==='correct_apply'?r.proposed:r.expected;
    const prior=draftText(r.before),value=draftText(body);
    const expected=span?prior.slice(0,span.start)+value+prior.slice(span.end):(prior?prior+'\n':'')+value;
    const range=span?.selected?{start:span.start,end:span.start+value.length}:null;
    const takes=kind==='voice_group_adopt'?r.jobs.map((job,i)=>({job,attempt:r.attempts[i]})):
        kind==='voice_adopt'?[{job:r.job,attempt:r.attempt}]:[];
    return {expected,range,takes};
}
function draftRange(data){
    const r=data?.restoredSelection;
    return r==null||r.edit===data.edit&&Number.isSafeInteger(r.start)&&Number.isSafeInteger(r.end)&&
        r.start>=0&&r.end>r.start&&r.end<=draftText(data.draft).length;
}
function reviewedResult(t,data){
    if(!matchingReceipt(t.query,data)||data.undo!==(!['undo_draft','clear_draft'].includes(t.query.operation))||
        typeof data.draft!=='string'||!fitsDraft(data.draft))return false;
    if(t.expected!=null&&draftText(data.draft)!==t.expected)return false;
    const range=data.restoredSelection;
    if(!draftRange(data))return false;
    if(t.expected!=null&&(t.range?range?.start!==t.range.start||range?.end!==t.range.end:!!range))return false;
    if(!t.takes.length)return true;
    const rows=data.state?.rows;
    return data.state?.type==='voice'&&Array.isArray(rows)&&t.takes.every(({job,attempt})=>
        rows.filter(v=>v.job===job).length===1&&rows.some(v=>v.job===job&&v.attempt===attempt&&v.adopted===true));
}
function draftReady(){
    if(queuedDraft)throw Error('正在保存手动输入，请稍后再操作');
    if(reconciliation)throw Error('请先在语音草稿里核对上次修改');
}
function draftNotice(){
    if(privateCheckNotice()){
        const busy=privateDraftCheck.reading||privateDraftCheck.sending;
        const kind=privateDraftCheck.wiping?'清空结果':'私密输入';
        return '<div class="spread tip" role="status"><span>'+(busy?'正在核对'+kind+'。':'尚未核实'+kind+'，重新核对只读取状态。')+
            '</span>'+(busy?'':btn('checkPrivateDraft','重新核对','refresh','chip'))+'</div>';
    }
    const t=reconciliation;
    if(!t||state.private||state.locked)return '';
    const waiting=t.sending||t.reading;
    const note=t.conflict?'有两份草稿。输入框中是你的临时输入，还没有覆盖本机版本。':
        waiting?'正在核对上次修改。你可以继续输入，新内容暂留在本页。':
        '暂未确认上次修改。重新核对只读取本机结果，不重复操作。';
    return '<div class="spread '+(waiting?'tip':'alert')+'"><span>'+note+'</span>'+
        (waiting?'':btn(t.conflict?'compareDrafts':'checkDraft',t.conflict?'比较两版':'重新核对','refresh','chip'))+'</div>';
}
function paintDraftNotice(){
    showLetterStatus();
    const box=$('#draftStatus');
    if(!box)return;
    box.innerHTML=draftNotice();box.hidden=!box.innerHTML||state.locked;
}
function pendingText(){
    return reconciliation?.typed??state.draft;
}
function keepTyping(input){
    const t=reconciliation;
    if(!t)return false;
    holdInput(t,true);
    t.typed=input.value;
    t.caret={start:input.selectionStart,end:input.selectionEnd};
    userEdit++;
    selectionHint();
    $('#charCount').textContent=[...t.typed].length+' 字';
    return true;
}
function showLocalEdit(data,preserveInput=false){
    userEdit++;
    state.draft=data.draft;state.edit=data.edit;state.undo=data.undo;
    state.restoredSelection=data.restoredSelection||null;
    rememberedRange=state.restoredSelection;badSelection=null;
    if(data.state)voiceEvent(data.state);else voiceStatus.group=null;
    if(preserveInput&&$('#editor')){
        // Keep the textarea and its running IME composition intact.
        const undo=$('#undoDraft');
        if(undo){undo.hidden=!!reconciliation||!data.undo;undo.disabled=undo.hidden;}
        paintDraftNotice();selectionHint();return;
    }
    render();
    if(!reconciliation&&rememberedRange)restoreSelection(rememberedRange);
}
function draftProtected(data){
    if(data?.protected){
        cover();
        refresh().catch(()=>notify('请重新检查工作区',true));
        return true;
    }
    return protectHistory(data);
}
async function changeDraft(operation,params,letter=null){
    draftReady();
    const visible=()=>letter?letterCurrent(letter):draftVisible()&&$('#editor')?.value===draftText(state.draft);
    if(!visible()||pendingRecall||templateSync)
        throw Error('请回到当前语音草稿，重新核对');
    const r=draftEnvelope(params);
    if(r.before!==state.draft||r.edit!==state.edit||numberStamp(r.editorView)==null)throw Error('原稿已改变，请重新查看');
    const query=draftQuery(operation,r);
    const t={query,sending:true,...reviewedEdit(operation,r)};
    const ctx=contextVersion,view=activeView,user=userEdit,focus=focusCycle,owner=dialogCommit,modal=dom.dialog.open;
    const same=()=>reconciliation===t&&visible()&&ctx===contextVersion&&view===activeView&&user===userEdit&&
        focus===focusCycle&&dom.dialog.open===modal&&owner===dialogCommit&&state.revision===r.revision&&state.edit===r.edit&&
        state.draft===r.before&&state.editorView===r.editorView;
    reconciliation=t;paintDraftNotice();
    let reply;
    try{reply=await api(operation,r);}catch(e){t.reason=e.message;}
    if(reconciliation!==t||draftProtected(reply))return;
    t.sending=false;
    const fromMedia=operation==='voice_adopt'||operation==='voice_group_adopt';
    const data=fromMedia&&reply?{...reply,draft:reply.text}:reply;
    if(same()&&reviewedResult(t,data)&&(!letter||letterReceipt(letter,data.letter))){
        holdInput(t,false);reconciliation=null;
        if(letter){
            letterView=null;clearTimeout(letter.timer);dismiss();
            peerState(data.letter.peer);
            showLocalEdit(data);go('voice');notify('来稿已放入本机草稿，可以撤回。');return;
        }
        if(fromMedia)adoptResult(data);
        else showLocalEdit(data);
        if(operation==='clear_draft')notify('已清空当前草稿。');
        if(operation==='undo_draft')notify(rememberedRange?'已撤回并恢复原选区':'已撤回轻遥上一次放入的文字');
        return;
    }
    if(letter)t.expected=null;
    paintDraftNotice();
    // The owning dialog closes when its commit returns. A successor dialog
    // or another page must not be dismissed or redrawn by this reply.
    if(!dom.dialog.open)await reconcileEditor();
}
function lostInput(entered,edit,t){
    if(!t||queuedDraft!==t||t.user!==userEdit||state.private||state.locked||locking)return;
    queuedDraft=null;
    t.query=draftQuery('draft',draftEnvelope({edit}));
    reconciliation=t;
    t.typed=entered;
    paintDraftNotice();void reconcileEditor();
}
function draftCheckShape(t,data){
    return data&&data.turn===t.query.turn&&data.operation===t.query.operation&&data.editorView===state.editorView&&
        data.revision===state.revision&&typeof data.draft==='string'&&fitsDraft(data.draft)&&typeof data.undo==='boolean'&&
        numberStamp(data.edit)!=null&&data.edit!=='0'&&draftRange(data)&&data.state?.type==='voice'&&Array.isArray(data.state.rows);
}
async function reconcileEditor(){
    const t=reconciliation;
    const visible=()=>draftVisible()||t?.query.operation==='peer_adopt'&&letterHere();
    if(!t||t.sending||t.reading||t.conflict||!visible()||dom.dialog.open)return;
    const ctx=contextVersion,view=activeView,focus=focusCycle,editor=state.editorView,edit=state.edit,revision=state.revision;
    if(t.query.editorView!==editor){forgetDraftRecovery();paintDraftNotice();return;}
    t.reading=true;paintDraftNotice();
    const data=await api('draft_check',t.query).catch(()=>null);
    if(reconciliation!==t)return;
    t.reading=false;
    if(draftProtected(data))return;
    if(!visible()||dom.dialog.open||ctx!==contextVersion||view!==activeView||focus!==focusCycle||
        edit!==state.edit||revision!==state.revision||editor!==state.editorView){
        paintDraftNotice();
        if(visible()&&!dom.dialog.open)queueMicrotask(reconcileEditor);
        return;
    }
    if(!draftCheckShape(t,data)){
        paintDraftNotice();notify(page==='peer'?'请到语音草稿重新核对上次操作。':'暂时未能核对，请稍后点「重新核对」。',true);return;
    }
    const known=reviewedResult(t,data);
    const unchanged=t.query.edit===data.edit;
    const sameInput=t.typed!=null&&draftText(data.draft)===t.typed;
    if(t.typed!=null&&!sameInput){
        t.conflict=true;t.hostEdit=data.edit;t.hostDraft=data.draft;
        t.hostRevision=data.revision;
    }else{holdInput(t,false);reconciliation=null;}
    showLocalEdit(data,t.typed!=null&&$('#editor')?.value===t.typed);
    if(t.conflict)return;
    if(sameInput)notify('已核对本机草稿，与你的输入一致。');
    else if(known)notify('已核实上次修改，没有重复执行。');
    else if(unchanged)notify(t.reason||'本机草稿没有变化，请核对后再操作。',true);
    else notify('已读回当前草稿。上次修改结果不确定，请核对。',true);
}
window.addEventListener('blur',()=>{editorAway=true;});
window.addEventListener('focus',()=>{editorAway=false;void reconcileEditor();void checkPrivateInput();});
document.addEventListener('visibilitychange',()=>{if(!document.hidden){void reconcileEditor();void checkPrivateInput();}});

// Compare both versions without sending either text anywhere. Closing the
// review keeps both until the user explicitly acts or the view is retired.
function compareDrafts(){
    const t=reconciliation;
    if(!t?.conflict||t.sending||!draftVisible()||dom.dialog.open)return;
    const text=t.typed,local=t.hostDraft;
    const valid=()=>reconciliation===t&&t.conflict&&t.typed===text&&state.draft===local&&
        state.edit===t.hostEdit&&state.revision===t.hostRevision&&state.editorView===t.query.editorView;
    if(!valid()){
        t.conflict=false;void reconcileEditor();return;
    }
    const body='<div id="draftCompare" class="stack"><p>选择后只保留一版。取消会暂留两版，你可以继续修改临时输入。</p>'+
        '<div class="draft-columns"><section class="panel inset"><b>本机版本</b><p tabindex="0" class="limit">'+markedText(local||'（空草稿）')+'</p></section>'+
        '<section class="panel inset"><b>临时输入</b><p tabindex="0" class="limit">'+markedText(text||'（空草稿）')+'</p></section></div></div>';
    confirmDialog('比较两份草稿',body,'保留临时输入',()=>choose(true),true);
    dom.dialog.querySelector('[data-action=accept]').insertAdjacentHTML('beforebegin',
        btn('keepHostDraft','保留本机版本','',''));
    const root=$('#draftCompare'),shown=root.innerHTML;
    async function choose(replace){
        if(!valid()||!draftVisible()||!dom.dialog.open||!root.isConnected||root.innerHTML!==shown||t.sending)
            throw Error('草稿已变化，请重新比较');
        if(!replace){
            holdInput(t,false);reconciliation=null;dismiss();render();notify('已保留本机版本');return;
        }
        t.sending=true;
        t.conflict=false;
        t.query=draftQuery('draft',draftEnvelope({edit:t.hostEdit}));
        dismiss();paintDraftNotice();
        await api('draft',{edit:t.hostEdit,before:local,text}).catch(()=>null);
        if(reconciliation!==t)return;
        t.sending=false;
        paintDraftNotice();await reconcileEditor();
    }
    $('#dialog [data-action=keepHostDraft]').addEventListener('click',()=>choose(false).catch(report));
}

// Confirm precisely the text the user saw. A modal does not stop incoming
// editor callbacks. The host checks the same revision a second time.
function clearableDraft(s){
    const field=$('#editor');
    return prefCurrent(s)&&prefDraftCurrent(s)&&samePrefPage(s)&&page==='voice'&&
        !inputSession&&!pendingRecall&&!templateSync&&!editorAway&&document.hasFocus()&&!document.hidden&&
        !clearingPreferences()&&!privacySwitch&&s.wipe===state.wipe&&
        field&&!field.readOnly&&!!state.draft&&field.value===draftText(state.draft);
}
function reviewClearDraft(){
    draftReady();
    if(inputSync){void synchronizeInput();throw Error('请先核对上次输入法追加的结果。');}
    if(!state.draft)throw Error('草稿已经是空的。');
    const s={...prefStamp(),wipe:state.wipe};
    if(!clearableDraft(s))throw Error('草稿还在更新，请稍后重新核对。');
    const amount=[...draftText(state.draft)].length;
    confirmDialog('清空当前草稿','<p>将清空当前草稿的全部 '+amount+
        ' 字，包括选区以外的文字。清空后不能撤回。</p><p class="small">不会删除已保存的历史记录或录音片段。</p>',
        '清空全文',async()=>{
            if(!clearableDraft(s))throw Error('草稿或设置已经改变，已保留当前内容。请关闭后重新核对。');
            if(s.private)await erasePrivateInput(s);
            else await changeDraft('clear_draft',{before:state.draft,edit:s.edit});
        },true);
}
async function erasePrivateInput(s){
    const t={v:s.user,life:s.life,view:s.editorView,edit:s.edit,wiping:true,explicit:true,sending:true};
    privateDraftCheck=t;
    $('#editor').readOnly=true;
    paintDraftNotice();
    const owner=dialogCommit;
    const answer=await api('private_erase',{editorView:t.view,edit:t.edit,wipe:s.wipe,revision:s.revision,confirmed:true}).catch(()=>null);
    if(t!==privateDraftCheck||!prefCurrent(s))return;
    t.sending=false;
    if((!dom.dialog.open||dialogCommit===owner||page!=='voice')&&answer?.type==='draftWiped'&&
        answer.editorView===t.view&&answer.wipe===answer.edit&&numberStamp(answer.edit)===numberStamp(t.edit)+1n){
        acceptWipe(answer);return;
    }
    paintDraftNotice();
    if(!dom.dialog.open)await checkPrivateInput();
}
