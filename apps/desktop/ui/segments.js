// Segment actions always refer to the immutable take ID. Display order is
// independent of which provider response completed first.
function timeInfo(t={}){
    const entries=[['ready','准备就绪'],['first','准备至收音通知'],['pressFrame','起流至收音通知'],['audio','录音长度'],['connect','建立连接'],['response','等到响应头'],['body','接收响应正文'],['total','请求全程'],['model','服务自报模型用时']];
    if(!entries.some(([key])=>t[key]!=null))return '';
    const fmt=n=>n==null?'未提供':n>=1000?(n/1000).toFixed(2)+' 秒':n+' 毫秒';
    return '<details class="time-info"><summary>查看用时</summary><dl class="measure">'+entries.map(([key,label])=>
        '<div><dt>'+h(label)+'</dt><dd>'+h(fmt(t[key]))+'</dd></div>').join('')+
        '</dl><p class="small">收音按原生通知到达时间计，可能包含等待按键。请求全程包含网络和服务处理，不能与其他项相加。</p></details>';
}
function grouping(){
    if(state.private)return '';
    const on=!!voiceStatus.group;
    return '<div class="spread">'+btn('groupToggle',on?'结束本批':'连续口述','note',on?'primary chip':'chip',voiceStatus.phase!=='idle'?'disabled':'')+
        '<small>'+(on?'本批 '+voiceStatus.rows.filter(s=>s.group===voiceStatus.group).length+' 段 · 结束本批后再合并':'默认每段独立。连续口述可按顺序合并。')+'</small></div>';
}
function groupRows(id){return voiceStatus.rows.filter(s=>s.group===id);}
function groupActions(s){
    const rows=groupRows(s.group);
    if(rows[0]?.job!==s.job||s.adopted)return '';
    const gathering=s.group===voiceStatus.group;
    const ready=rows.every(t=>t.text&&!t.error&&!t.adopted&&!t.moved);
    const attrs='data-group="'+h(s.group)+'"';
    const buttons=gathering?btn('groupToggle','结束本批','check','chip',voiceStatus.phase==='idle'?'':'disabled'):
        btn('mergeGroup','核对合并','plus','primary chip',attrs+(ready&&!voiceStatus.group?'':' disabled'))+btn('splitGroup','拆为单段','','quiet chip',attrs);
    return '<div class="batch-head spread"><div><b>连续口述 · '+rows.length+' 段</b><p class="small">'+
        (gathering?'本批仍在接收新段':rows.some(t=>t.moved)?'原去向已变。请拆分后逐段核对。':ready?'请核对后一次采用':'请先补齐缺口或明确移除该段')+'</p></div><div class="actions">'+buttons+'</div></div>';
}
function takeControls(s,data){
    if(s.retaking&&s.undo)return btn('undoTake','撤销重说','back','chip',data);
    if(s.adopted||s.capturing||(!s.text&&!s.error))return '';
    return btn('editTake',s.text?'修订':'手动补齐','edit','chip',data)+
        (s.undo?btn('undoTake','恢复上一版','back','quiet chip',data):'')+
        (s.kind==='asr'&&!s.moved?btn('retake','重说','voice','quiet chip',data+(voiceStatus.phase==='idle'?'':' disabled')):'');
}
function adoptResult(result){
    voiceEvent(result.state);
    userEdit++;
    state.draft=result.text;state.edit=result.edit;state.undo=result.undo;
    state.restoredSelection=result.restoredSelection||null;
    render();
    const view=activeView,ctx=contextVersion,revision=userEdit;
    if(result.paint)requestAnimationFrame(()=>requestAnimationFrame(()=>{
        if(view!==activeView||ctx!==contextVersion||revision!==userEdit||state.edit!==result.edit||state.private||state.locked||
            page!=='voice'||document.hidden||!document.hasFocus()||dom.dialog.open||$('#editor')?.value!==result.text)return;
        api('draft_painted',{receipt:result.paint,edit:result.edit}).catch(()=>{});
    }));
}
function editTake(b,undo=false){
    const s=voiceStatus.rows.find(t=>t.job===b.dataset.key);
    if(!s||s.adopted)return;
    const body=undo?'<p>仅恢复第 '+s.order+' 段的上一版文字。</p>':field('第 '+s.order+' 段',area('takeBody','','输入这段文字','maxlength="16384"'))+
        '<p class="small">只改这一段，不会重新请求服务。提交前可继续核对。</p>';
    confirmDialog(undo?'恢复上一版':'修订文字',body,undo?'恢复':'保留修订',async()=>{
        const text=undo?null:$('#takeBody').value;
        if(!undo&&s.text&&s.text.replace(/\r\n?/g,'\n')===text)return;
        voiceEvent(await api(undo?'voice_undo':'voice_edit',{job:s.job,before:s.text??null,text}));
    });
    if(!undo)$('#takeBody').value=s.text||'';
}
function groupReview(button,adopt){
    const group=button.dataset.group,rows=groupRows(group);
    const preview=state.draft,edit=state.edit;
    const cmd={group,jobs:rows.map(t=>t.job),words:rows.map(t=>t.text),before:preview,edit,confirmed:true};
    if(!adopt){
        confirmDialog('拆为单段','<p>拆开后每段单独核对和采用。没有返回的结果仍留在原位置。</p>','拆分',async()=>voiceEvent(await api('voice_split',cmd)));return;
    }
    const body='<p class="small">按录制顺序添加到本机草稿末尾，每段之间换行。不会发送到其他应用。</p>'+
        rows.map(s=>'<section><b>第 '+s.order+' 段</b><p class="limit">'+h(s.text)+'</p></section>').join('');
    confirmDialog('核对 '+rows.length+' 段文字',body,'按序放入草稿',async()=>{
        if(edit!==state.edit||state.draft!==preview)throw Error('编辑内容已变化，请重新核对');
        const scope=contextVersion,version=userEdit;
        const result=await api('voice_group_adopt',cmd);
        if(!state.private&&!state.locked&&scope===contextVersion&&version===userEdit)adoptResult(result);
    });
}
function segmentActions(){return {
    commandOnce:async()=>{
        const span=editorSpan(),edit=span.edit,text=span.text,view=activeView;
        const data=await api('command_preview',{span});
        if(view!==activeView||!sameSpan(span)||data.edit!==edit||state.private||state.locked)return;
        const recognized=Object.hasOwn(pages,data.page);
        const body='<p class="limit">'+h(text)+'</p><p>'+(recognized?'这次只打开「'+h(pages[data.page])+'」。下次听写仍然只产生文字。':
            '没有匹配本机口令。可以前往助手页，手动选择要处理的会话。不会发送这段文字。')+'</p>'+
            '<p class="small">试试“打开设置”“切换窗口”或“查看待办”。</p>';
        confirmDialog('单次口令',body,recognized?'打开'+pages[data.page]:'前往助手页',()=>{
            if(view!==activeView||!sameSpan(span)||state.private||state.locked)throw Error('草稿已发生变化');
            go(recognized?data.page:'agents');
        });
    },
    groupToggle:async()=>{
        if(voiceStatus.group){voiceEvent(await api('voice_group',{enabled:false}));return;}
        confirmDialog('开始连续口述','<p>后续片段按开始顺序组成一批。每段单独确认收音。改动草稿、离开此页或失去焦点时结束本批。</p>',
            '开始新一批',async()=>voiceEvent(await api('voice_group',{enabled:true,confirmed:true})));
    },
    editTake:b=>editTake(b),undoTake:b=>editTake(b,true),
    retake:b=>transferPrompt('voice_retake',b.dataset.key),
    mergeGroup:b=>groupReview(b,true),splitGroup:b=>groupReview(b,false),
    undoDraft:async()=>{
        const before=state.draft,edit=state.edit,ctx=contextVersion;
        const result=await api('undo_draft',{before,edit});
        if(state.draft===before&&state.edit===edit&&!state.private&&!state.locked){
            if(ctx!==contextVersion){reconcileLater(edit);return;}
            state=result;userEdit++;
            rememberedRange=result.restoredSelection||null;
            render();
            if(page==='voice'&&rememberedRange)restoreSelection(rememberedRange);
            notify(rememberedRange?'已撤回并恢复原选区':'已撤回轻遥上一次放入的文字');
        }
    }
};}
