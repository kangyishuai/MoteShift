// Textarea offsets are UTF-16 code units. Rust translates them to exact
// UTF-8 byte ranges and rejects invalid boundaries and outdated revisions.
let rewritePermit=null,correctionPermit=null,badSelection=null,rememberedRange=null;
// A local mutation may have succeeded just as this view lost focus.
// Re-read only on the current unlocked view, never replay the operation.
let reconciliation=null;
function reconcileLater(prior){
    if(state.locked||state.private||state.edit!==prior)return;
    reconciliation={prior,user:userEdit};
    if(document.hasFocus()&&!document.hidden)reconcileEditor().catch(report);
}
async function reconcileEditor(){
    const ticket=reconciliation,ctx=contextVersion;
    if(!ticket||document.hidden||!document.hasFocus())return;
    const current=()=>ticket===reconciliation&&ctx===contextVersion&&!state.locked&&!state.private&&
        ticket.user===userEdit&&ticket.prior===state.edit&&!document.hidden&&document.hasFocus();
    if(!current())return;
    const fresh=await api('snapshot');
    if(!current())return;
    const media=fresh.locked||fresh.private?null:await api('voice_state');
    if(!current())return;
    reconciliation=null;
    state=fresh;userEdit++;
    rememberedRange=fresh.restoredSelection||null;
    if(media)voiceEvent(media);
    else voiceStatus={phase:'idle'};
    render();
    if(fresh.edit!==ticket.prior)notify('已重新核对本机草稿');
}
window.addEventListener('focus',()=>reconcileEditor().catch(report));
document.addEventListener('visibilitychange',()=>reconcileEditor().catch(report));
function dropCorrection(){
    const token=correctionPermit;
    correctionPermit=null;
    if(token)api('correct_drop',{token}).catch(()=>{});
}
function rememberRange(){
    const input=$('#editor');
    if(!input||state?.private||state?.locked){rememberedRange=null;return;}
    rememberedRange=input.selectionEnd>input.selectionStart?
        {start:input.selectionStart,end:input.selectionEnd,edit:state.edit}:null;
}
function restoreSelection(range){
    const input=$('#editor');
    if(!range||range.edit!==state.edit)return;
    badSelection=state.edit;
    if(!input||!Number.isSafeInteger(range.start)||!Number.isSafeInteger(range.end)||range.start<0||
        range.end<=range.start||range.end>input.value.length)throw Error('没有恢复原选区，请先重新选择文字');
    input.setSelectionRange(range.start,range.end);
    if(input.selectionStart!==range.start||input.selectionEnd!==range.end)throw Error('请先重新选择文字');
    badSelection=null;rememberRange();selectionHint();
}
function editorSpan(){
    const input=$('#editor');
    if(page!=='voice'||!input||state.locked)throw Error('请在语音草稿中选择文字');
    const text=input.value;
    if(text!==state.draft.replace(/\r\n?/g,'\n'))throw Error('页面内容已改变，请重新核对');
    const selected=input.selectionEnd>input.selectionStart;
    if(reconciliation?.prior===state.edit&&reconciliation.user===userEdit)throw Error("正在核对本机草稿，请稍后重试");
    if(!selected&&badSelection===state.edit)throw Error('没有恢复原选区，请重新选择文字');
    if(selected)badSelection=null;
    const start=selected?input.selectionStart:0,end=selected?input.selectionEnd:text.length;
    if(!text.slice(start,end).trim())throw Error('请先输入或选择有效文字');
    return {text:text.slice(start,end),start,end,selected,edit:state.edit,revision:state.revision};
}
function sameSpan(span){
    if(state.locked||page!=='voice')return false;
    try{return JSON.stringify(editorSpan())===JSON.stringify(span);}catch{return false;}
}
function selectionHint(){
    const input=$('#editor'),out=$('#selectionSize');
    if(!input||!out)return;
    const length=[...input.value.slice(input.selectionStart,input.selectionEnd)].length;
    out.textContent=length?'纠错、整理、复制、朗读、存历史和口令只用选中的 '+length+' 字':'未选中文字时处理全文';
}
function restoreEditor(old){
    const input=$('#editor');if(!input)return;
    input.value=state.draft;
    if(old&&old.value===input.value)input.setSelectionRange(old.start,old.end);
    else if(!state.private){
        const range=rememberedRange?.edit===state.edit?rememberedRange:state.restoredSelection;
        if(range?.edit===state.edit)restoreSelection(range);
    }
    input.onselect=input.onkeyup=input.onpointerup=input.onselectionchange=selectionHint;selectionHint();
}
async function correctRange(){
    const span=editorSpan(),frame=focusCycle;
    const result=await api('correct',{span});
    if(!sameSpan(span)||frame!==focusCycle||!document.hasFocus()||dom.dialog.open){
        api('correct_drop',{token:result.token}).catch(()=>{});return;
    }
    if(result.original===result.text){notify('没有可替换的词条');return;}
    reviewDialog(span.selected?'核对选区纠错':'核对全文纠错','',result.original,result.text,result.changes,'采用修改',async reviewed=>{
        if(!sameSpan(span)||!result.token||correctionPermit!==result.token)throw Error('选区已变化，请重新核对');
        const v=userEdit,context=contextVersion;
        const updated=await api('correct_apply',{span,token:result.token,confirmed:true,proposed:result.text,reviewed});
        if(context!==contextVersion||v!==userEdit){reconcileLater(span.edit);return;}
        state=updated;userEdit++;voiceStatus.group=null;render();restoreSpan(span,result.text);
    });
    correctionPermit=result.token;
    setTimeout(()=>{
        if(correctionPermit&&correctionPermit===result.token){dismiss();notify('纠错确认已过期，请重新核对');}
    },120000);
}
function dropRewrite(){
    if(!rewritePermit)return;
    const token=rewritePermit;
    rewritePermit=null;
    api('rewrite_drop',{token}).catch(()=>{});
}
async function rewriteRange(){
    const span=editorSpan(),frame=focusCycle,workflow=activeFlow(),visibility=flowVisibility,until=performance.now()+60000;
    if(state.private||localFlows.includes(workflow))throw Error('请先核对当前工作流和处理范围');
    const preview=await api('rewrite_preview',{span,workflow});
    const matches=()=>{
        const p=state.preferences,service=p.services.find(s=>s.kind==='llm'&&s.id===p.selected.llm);
        return service&&JSON.stringify(service)===JSON.stringify(preview.service)&&
            preview.workflow===workflow&&activeFlow()===workflow&&typeof preview.prompt==='string'&&preview.prompt.trim()&&
            typeof preview.original==='string'&&preview.original.replace(/\r\n?/g,'\n')===span.text;
    };
    if(!sameSpan(span)||frame!==focusCycle||!document.hasFocus()||document.hidden||state.private||state.locked||!matches()||
        visibility!==flowVisibility||performance.now()>=until){
        await api('rewrite_drop',{token:preview.token});
        if(frame===focusCycle&&document.hasFocus())throw Error('选区、流程或服务已变化，请重新核对');
        return;
    }
    rewritePermit=preview.token;
    const hint=span.selected?'仅发送以下选区和整理要求。不会发送前后段落。':'未选中文字，将发送以下整份草稿和整理要求。';
    confirmDialog(span.selected?'只整理选区':'整理全文','<div class="stack" id="rewriteReview"><b>'+h(workflowOptions[workflow])+'</b><p>'+hint+'</p>'+sourceSummary('llm')+
        '<section><strong>将发送的原文</strong><p class="limit">'+markedText(preview.original)+'</p></section>'+
        '<details><summary>查看完整整理要求</summary><p class="limit">'+markedText(preview.prompt)+'</p></details>'+
        '<p class="small">仅本次授权，服务可能收费。结果需再次核对，未采用前不改草稿。</p></div>',
        span.selected?'发送选区':'发送全文',async()=>{
            if(!sameSpan(span)||state.private||rewritePermit!==preview.token||!document.hasFocus()||document.hidden||visibility!==flowVisibility||performance.now()>=until||
                !matches()||rewriteScope()!==shown)throw Error('选区、流程或授权已变化');
            rewritePermit=null;dismiss();
            voiceEvent(await api('rewrite',{span,confirmed:true,revision:span.revision,token:preview.token,
                workflow,service:preview.service,instruction:preview.prompt}));
        });
    const shown=rewriteScope();
    setTimeout(()=>{
        if(rewritePermit===preview.token){dropRewrite();dismiss();notify('整理确认已过期');}
    },Math.max(0,until-performance.now()));
}
function rewriteScope(){
    const node=$('#rewriteReview')?.cloneNode(true);
    node?.querySelector('details')?.removeAttribute('open');
    return node?.innerHTML;
}

function restoreSpan(span,text){
    if(!span?.selected)return;
    const normalized=text.replace(/\r\n?/g,'\n'),end=span.start+normalized.length;
    badSelection=state.edit;
    rememberedRange=null;
    if(state.draft.replace(/\r\n?/g,'\n').slice(span.start,end)!==normalized){
        throw Error('请重新选中修改后的文字');
    }
    rememberedRange={start:span.start,end,edit:state.edit};
    if(page==='voice'&&$('#editor'))restoreSelection(rememberedRange);
}
