// Textarea offsets are UTF-16 code units. Rust translates them to exact
// UTF-8 byte ranges and rejects invalid boundaries and outdated revisions.
let rewritePermit=null;
function editorSpan(){
    const input=$('#editor');
    if(page!=='voice'||!input||state.locked)throw Error('请在语音草稿中选择文字');
    const text=input.value;
    if(text!==state.draft.replace(/\r\n?/g,'\n'))throw Error('页面内容已改变，请重新核对');
    const selected=input.selectionEnd>input.selectionStart;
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
    input.onselect=input.onkeyup=input.onpointerup=input.onselectionchange=selectionHint;selectionHint();
}
function comparison(before,after,warnings){
    const a=[...before],b=[...after];
    let left=0,right=0;
    while(left<a.length&&left<b.length&&a[left]===b[left])left++;
    while(left+right<a.length&&left+right<b.length&&a[a.length-right-1]===b[b.length-right-1])right++;
    const changed=(t,tag)=>h(t.slice(0,left).join(''))+'<'+tag+'>'+h(t.slice(left,t.length-right).join(''))+'</'+tag+'>'+h(t.slice(t.length-right).join(''));
    return (warnings?.length?'<p class="alert">请核对 '+h(warnings.join('、'))+'</p>':'')+
        '<div class="comparison"><strong>原文</strong><p class="limit">'+changed(a,'del')+'</p>'+
        '<strong>建议</strong><p class="limit">'+changed(b,'ins')+'</p></div>';
}
async function correctRange(){
    const span=editorSpan(),frame=focusCycle;
    const result=await api('correct',{span});
    if(!sameSpan(span)||frame!==focusCycle||!document.hasFocus())return;
    if(result.original===result.text){notify('没有可替换的词条');return;}
    confirmDialog(span.selected?'核对选区纠错':'核对全文纠错',comparison(result.original,result.text,result.risks),'采用修改',async()=>{
        if(!sameSpan(span))throw Error('选区已变化，请重新核对');
        const v=userEdit,context=contextVersion;
        const updated=await api('correct_apply',{span,confirmed:true,proposed:result.text});
        if(context!==contextVersion||v!==userEdit)return;
        state=updated;userEdit++;voiceStatus.group=null;render();restoreSpan(span,result.text);
    });
}
function dropRewrite(){
    if(!rewritePermit)return;
    const token=rewritePermit;
    rewritePermit=null;
    api('rewrite_drop',{token}).catch(()=>{});
}
async function rewriteRange(){
    const span=editorSpan(),frame=focusCycle;
    if(state.private)throw Error('隐私模式不允许整理服务');
    const preview=await api('rewrite_preview',{span});
    if(!sameSpan(span)||frame!==focusCycle||!document.hasFocus()||state.private||state.locked){await api('rewrite_drop',{token:preview.token});return;}
    rewritePermit=preview.token;
    const hint=span.selected?'仅发送以下选区和整理要求。不会发送前后段落。':'未选中文字，将发送以下整份草稿和整理要求。';
    confirmDialog(span.selected?'只整理选区':'整理全文','<p>'+hint+'</p>'+sourceSummary('llm')+
        '<section><strong>将发送的原文</strong><p class="limit">'+h(preview.original)+'</p></section>'+
        '<details><summary>查看完整整理要求</summary><p class="limit">'+h(preview.prompt)+'</p></details>'+
        '<p class="small">仅本次授权，服务可能收费。结果需再次核对，未采用前不改草稿。</p>',
        span.selected?'发送选区':'发送全文',async()=>{
            if(!sameSpan(span)||state.private||rewritePermit!==preview.token)throw Error('选区或授权已变化');
            rewritePermit=null;dismiss();
            voiceEvent(await api('rewrite',{span,confirmed:true,revision:span.revision,token:preview.token}));
        });
    setTimeout(()=>{
        if(rewritePermit===preview.token){dropRewrite();dismiss();notify('整理确认已过期');}
    },60000);
}

function restoreSpan(span,text){
    const input=$('#editor');if(!input||!span?.selected)return;
    const length=text.replace(/\r\n?/g,'\n').length;
    if(length===0){notify('选区已清空，请重新选择文字');return;}
    input.setSelectionRange(span.start,span.start+length);
    selectionHint();
}
