// Selecting a return window never grants typing permission or clipboard access.
let destinationReview=null;
function destinationTile(){
    const current=voiceStatus.destination,active=current?.bound;
    if(state.private||state.locked)return '';
    const disabled=voiceStatus.phase==='idle'&&current?'':'disabled';
    if(!active)return '<div class="spread destination-row">'+
        '<div class="line">'+icon('windows',18)+'<span class="small">去向 · 仅留在轻遥</span></div>'+
        '<div class="actions">'+btn('offerEditor','交给编辑器','note','chip',disabled)+btn('destinationList','选返回窗口','plus','chip',disabled)+'</div></div>';
    return '<div class="destination-row"><div class="spread"><div class="line">'+tile('windows')+
        '<div><strong>'+h(active.app)+'</strong><small>'+h(active.title)+'</small></div></div>'+
        btn('destinationClear','解除','','quiet chip',disabled)+'</div>'+
        '<div class="actions">'+btn('destinationCopy','复制并返回','copy','chip',disabled)+
        btn('destinationBack','只切窗口','arrow','chip',disabled)+'</div>'+
        '<p class="small">本次去向最多保留两分钟，失焦时解除。不会自动粘贴或发送，过期后只保留本机草稿。</p></div>';
}
function clearDestinationReview(){
    const previous=destinationReview;
    destinationReview=null;
    if(previous)api('destination_cancel',previous).catch(()=>{});
}
function checkDestination(prev,current,phaseChanged){
    if(destinationReview&&((destinationReview.token&&!current?.pending)||(destinationReview.list&&!current?.picker))){
        destinationReview=null;
        dismiss();
    }
    const out=$('#returnTarget');
    if(out&&(!prev||prev.tag!==current?.tag||phaseChanged))out.innerHTML=destinationTile();
}
function destinationRequest(){
    const tag=voiceStatus.destination?.tag,revision=state.revision,edit=state.edit;
    const view=activeView,ctx=contextVersion;
    if(!tag||state.private||state.locked||page!=='voice'||!document.hasFocus())throw Error('请回到语音草稿前台');
    const valid=()=>tag===voiceStatus.destination?.tag&&view===activeView&&ctx===contextVersion&&state.revision===revision&&edit===state.edit&&
        !state.private&&!state.locked&&page==='voice'&&document.hasFocus();
    const call=(op,data={})=>{
        if(!valid())throw Error('窗口、文字或设置已经改变，请重新核对');
        return api('destination_'+op,{tag,revision,edit,...data});
    };
    return {valid,call};
}
async function chooseDestination(){
    const {valid,call}=destinationRequest();
    const info=await call('list',{confirmed:true});
    const mark={list:info.list};
    if(!valid()||dom.dialog.open){await api('destination_cancel',mark);return;}
    const candidates=distinctWindows(info.items);
    if(!candidates.length){await api('destination_cancel',mark);throw Error('没有可区分的普通窗口，请先调整重名标题');}
    destinationReview=mark;
    const labels=Object.fromEntries(candidates.map(w=>[w.id,w.app+' · '+w.title]));
    confirmDialog('选择返回窗口',
        field('本机普通窗口',select('returnWindow',{'':'请选择',...labels},''))+
        '<p class="tip">现在只记住去向。收音和整理始终先进入轻遥，最后再决定是否复制。</p>'+
        '<p class="small">两分钟内有效。失焦、变更设置、核验不符或离开语音页时解除。窗口名和标题会随片段在本机临时显示。当前批次会封存，旧片段要逐段确认。</p>',
        '记住这个窗口',async()=>{
            const target=candidates.find(w=>w.id===$('#returnWindow').value);
            if(target&&!matchesWindowOption($('#returnWindow'),labels))throw Error('窗口名称已发生变化，请重新核对');
            if(!target||destinationReview!==mark)throw Error('请选择一个仍在清单中的窗口');
            try{
                const result=await call('bind',{...mark,...target,confirmed:true});
                if(destinationReview!==mark||!dom.dialog.open||!valid()){
                    if(destinationReview===mark)destinationReview=null;
                    await api('destination_cancel',mark);
                    return;
                }
                destinationReview=null;
                voiceEvent(result);notify('已绑定本次去向，尚未切窗');
            }catch(e){clearDestinationReview();dismiss();throw e;}
        });
}
async function useDestination(copy){
    const {valid,call}=destinationRequest();
    const span=copy?editorSpan():null;
    let focus=focusCycle;
    const original=voiceStatus.destination.bound;
    if(!original)throw Error('请先选择返回窗口');
    const preview=await call('preview',{copy,span});
    const mark={token:preview.token};
    const stillBound=()=>valid()&&focusCycle===focus&&!document.hidden&&['app','title'].every(k=>
        typeof original[k]==='string'&&original[k]===preview.destination?.[k]&&original[k]===voiceStatus.destination?.bound?.[k]);
    if(!stillBound()||!mark.token||dom.dialog.open||(copy&&(!sameSpan(span)||preview.text?.replace(/\r\n?/g,'\n')!==span.text))){
        await api('destination_cancel',mark);return;
    }
    destinationReview=mark;
    const windowName=preview.destination;
    const summary='<div class="panel inset"><b>'+h(windowName.app)+'</b><p class="limit">'+h(windowName.title)+'</p></div>';
    const body=copy?'<b>'+(span.selected?'只复制选区':'复制全文')+'</b><p class="limit">'+h(preview.text)+'</p>'+
        '<p class="alert">将替换系统剪贴板，其他应用可能读取。然后请求置顶上面的窗口。即使切窗失败，复制也可能已完成。请自行核对后粘贴。</p>':
        '<p>只向系统请求置顶这个窗口，不复制、不输入文字。系统可能拒绝。</p>';
    confirmDialog(copy?'核对复制内容和去向':'只切回原窗口','<div id="returnReview" class="stack">'+summary+body+'</div>',copy?'复制并返回':'请求切窗',async()=>{
        if(destinationReview!==mark||!stillBound()||(span&&!sameSpan(span))||$('#returnReview')?.innerHTML!==shown){
            if(destinationReview===mark){clearDestinationReview();dismiss();}
            throw Error('内容或去向已改变，请重新核对');
        }
        try{
            const result=await call('return',{...mark,copy,span,confirmed:true});
            if(destinationReview!==mark||!valid())return;
            destinationReview=null;
            voiceEvent(result.state);notify(result.message);
        }catch(e){if(destinationReview===mark)dismiss();throw e;}
    },copy);
    focus=focusCycle;
    const shown=$('#returnReview').innerHTML;
}
function destinationActions(){return {
    destinationList:chooseDestination,
    destinationClear:()=>{
        const {call}=destinationRequest();
        confirmDialog('解除这个去向','<p>保留轻遥里的草稿。原批次会封存，旧片段要单独复核。</p>','解除去向',
            async()=>voiceEvent(await call('clear',{confirmed:true})));
    },
    destinationCopy:()=>useDestination(true),
    destinationBack:()=>useDestination(false)
};}
