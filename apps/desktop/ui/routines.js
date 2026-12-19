// Saved steps are inert. Only a short-lived, version-bound confirmation can
// start one job. Operations that leave the page must be last.
const routineKinds={notice:'显示提醒',wait:'等待',draft:'追加到本机草稿',page:'打开轻遥页面',web:'打开网页',app:'打开本机应用'};
let savedRoutines=null,routineEdit=null,routinePreview=null,runStatus=null,routineGen=0;
function clearRoutines(){
    savedRoutines=null;routineEdit=null;routinePreview=null;runStatus=null;routineGen++;
}
function detail(step){
    switch(step.kind){
        case 'page':return pages[step.value];
        case 'wait':return step.value+' 毫秒';
        default:return step.value;
    }
}
function routineSteps(steps){
    return '<ol class="steps">'+steps.map(s=>'<li><strong>'+h(routineKinds[s.kind])+'</strong><p class="small">'+h(detail(s))+'</p></li>').join('')+'</ol>';
}
function routines(){
    const head=title('快捷操作','把常做的几件事排好顺序。每次运行前都能预演。',
        jump('players','媒体控制')+btn('routineNew','新建操作','plus','primary',state.private||runStatus?.active?'disabled':''));
    if(state.private)return head+empty('lock','隐私模式已开启','暂时隐藏本机快捷操作。');
    const status=runStatus?'<section class="panel spread" role="status"><div><b>'+h(runStatus.active?(runStatus.dry?'正在预演':'正在运行'):'本次结果')+
        (runStatus.total?' · '+h(runStatus.position)+' / '+h(runStatus.total):'')+'</b><p class="'+(runStatus.error?'badtext':'small')+'">'+h(runStatus.message)+'</p></div>'+
        (runStatus.active?btn('routineStop','立即停止','stop','danger'):btn('routineHide','','close','quiet square','aria-label="关闭结果"'))+'</section>':'';
    if(!savedRoutines)return head+status+'<p class="small" role="status">正在读取本机操作…</p>';
    const disabled=runStatus?.active?' disabled':'';
    const rows=savedRoutines.map((r,i)=>{
        const args='data-index="'+i+'" data-id="'+h(r.id)+'" data-rev="'+r.revision+'"'+disabled;
        return '<section class="panel stack"><div class="spread"><div class="line">'+tile('bolt','violet')+'<div><h2>'+h(r.title)+'</h2><small>'+r.steps.length+' 步 · 仅本机</small></div></div>'+
        '<div class="actions">'+btn('routineEdit','','edit','quiet square',args+' aria-label="编辑 '+h(r.title)+'"')+
        btn('routineDelete','','trash','quiet square',args+' aria-label="移除 '+h(r.title)+'"')+'</div></div>'+
        '<div class="routine-path">'+r.steps.map(s=>'<span>'+h(routineKinds[s.kind])+'</span>').join(icon('right',14))+'</div>'+
        '<div class="actions end">'+btn('routineDry','预演','play','',args)+btn('routineRun','核对后运行','arrow','primary',args)+'</div></section>';
    }).join('');
    const starter='<section class="panel stack"><div class="line">'+tile('note')+'<div><h2>试做一个收尾提醒</h2>'+
        '<p class="small">先提醒，再等一秒，把笔记开头放进草稿，最后打开草稿页。</p></div></div>'+
        '<div class="routine-path"><span>提醒</span>'+icon('right',14)+'<span>等待 1 秒</span>'+icon('right',14)+'<span>追加文字</span>'+icon('right',14)+'<span>语音草稿</span></div>'+
        '<div class="actions">'+btn('routineSample','从这个示例开始','plus')+'</div></section>';
    return head+'<div class="stack">'+status+(rows||starter)+'<p class="small">失焦、锁定或手动停止会取消剩余步骤。已完成的步骤不会自动撤回。</p></div>';
}
function routineActive(){return !!runStatus?.active||!!routinePreview;}
function routineExit(){
    if(routineActive())api('routine_stop').catch(()=>{});
    clearRoutines();
}
function routineEvent(event){
    if(!state||state.private||state.locked||!event)return;
    if(event.draft){state.draft=event.draft.text;state.edit=event.draft.edit;state.undo=true;userEdit++;}
    if(event.active===false&&routinePreview){routinePreview=null;dismiss();}
    runStatus=event;
    if(event.page&&page==='routines'&&document.hasFocus()){
        notify(event.message);go(event.page);return;
    }
    if(page==='routines')render();
}
async function listRoutines(){
    if(state.private||state.locked||page!=='routines')return;
    const serial=++routineGen,view=activeView;
    const reply=await api('routine_list');
    if(serial!==routineGen||view!==activeView||state.private||state.locked)return;
    savedRoutines=reply.items;render();
}
function routineAt(b){
    const r=savedRoutines?.[Number(b.dataset.index)];
    if(!r||r.id!==b.dataset.id||r.revision!==Number(b.dataset.rev)||state.private||state.locked)throw Error('操作已变化，请刷新');
    return r;
}
function redrawSteps(){
    const list=routineEdit.steps;
    $('#routineSteps').innerHTML=list.map((step,i)=>{
        const tag='data-index="'+i+'"';
        let control;
        if(step.kind==='page')control=select('stepValue'+i,Object.fromEntries(Object.entries(pages).filter(([k])=>!['routines','players','pointer','cable'].includes(k))),step.value,tag+' data-role="value" aria-label="第 '+(i+1)+' 步页面"');
        else if(step.kind==='app')control='<div class="line"><p class="small">'+h(step.value||'未选择')+'</p>'+btn('pickProgram','选择程序','folder','chip',tag)+'</div>';
        else{
            const type=step.kind==='wait'?'type="number" min="200" max="15000"':'maxlength="'+(step.kind==='draft'?4096:2048)+'"';
            control=input('stepValue'+i,step.value,({notice:'一条简短提醒',draft:'本机固定文字',web:'https://example.org/',wait:'毫秒'})[step.kind],
                type+' '+tag+' data-role="value" aria-label="第 '+(i+1)+' 步内容" autocomplete="off"');
        }
        return '<div class="stepEditor"><div class="line"><b>'+(i+1)+'</b>'+select('stepKind'+i,routineKinds,step.kind,tag+' data-role="kind" aria-label="第 '+(i+1)+' 步类型"')+
            btn('raiseStep','','up','square quiet',tag+' aria-label="上移第 '+(i+1)+' 步"'+(i?'':' disabled'))+
            btn('dropStep','','close','square quiet',tag+' aria-label="删除第 '+(i+1)+' 步"'+(list.length>1?'':' disabled'))+'</div>'+control+'</div>';
    }).join('');
    $('#appendStep').disabled=list.length>=8;
}
function editRoutine(old,example=false){
    const item=old?structuredClone(old):example?{title:'收尾提醒',steps:[
        {kind:'notice',value:'回顾今天的进度'},{kind:'wait',value:1000},{kind:'draft',value:'今天完成的工作'},{kind:'page',value:'voice'}]}:
        {title:'',steps:[{kind:'notice',value:''}]};
    routineEdit=item;
    confirmDialog(old?'编辑快捷操作':'新建快捷操作',
        field('名称',input('routineTitle',item.title,'例如，每日收尾','maxlength="48" autocomplete="off"'))+
        '<div id="routineSteps"></div>'+btn('moreStep','增加一步','plus','','id="appendStep"')+
        '<p class="small">最多 8 步，等待合计 30 秒。网页、应用或切页须放在最后。只填写普通 HTTPS 链接，不含账号、参数或片段。名称、步骤与程序路径仅保存在本机，请勿填写密钥。</p>',
        '保存到本机',async()=>{
            if(routineEdit!==item||page!=='routines')throw Error('页面已变化');
            const data=await api('routine_save',{...item,title:$('#routineTitle').value.trim(),confirmed:true});
            if(routineEdit===item&&page==='routines'&&!state.locked&&!state.private){savedRoutines=data.items;render();notify('已保存，没有运行');}
        });
    redrawSteps();
}
function routineChange(target){
    const role=target.dataset.role;
    if(!role||!routineEdit||!target.closest('#routineSteps'))return;
    const i=Number(target.dataset.index),steps=routineEdit.steps;
    if(role==='kind'){
        const kind=target.value;
        steps[i]={kind,value:kind==='wait'?1000:kind==='page'?'home':''};redrawSteps();
        $('#stepKind'+i)?.focus();
    }else if(role==='value'){
        steps[i].value=steps[i].kind==='wait'?Number(target.value):target.value;
    }
}
async function previewRoutine(b,dry){
    const item=routineAt(b),v=activeView;
    const data=await api('routine_preview',{id:item.id,revision:item.revision,dry});
    if(v!==activeView||page!=='routines'||state.private||state.locked||data.source.id!==item.id){await api('routine_stop');return;}
    routinePreview=data.token;
    confirmDialog((dry?'预演 · ':'运行 · ')+data.source.title,routineSteps(data.source.steps)+
        '<p class="'+(dry?'tip':'alert')+'">'+(dry?'按顺序显示说明和等待时间。不会写入草稿、启动程序或访问网页。':
            '本次仅执行以上步骤。打开程序或网页会交给系统，可能联网。失焦会停止剩余步骤。')+'</p>',dry?'开始预演':'确认运行',async()=>{
            if(routinePreview!==data.token||v!==activeView)throw Error('请重新确认');
            routinePreview=null;dismiss();
            const reply=await api('routine_start',{token:data.token,confirmed:true,dry});
            if(v===activeView)routineEvent(reply);
        });
}
function routineActions(){return {
    routineNew:()=>editRoutine(null),routineSample:()=>editRoutine(null,true),
    routineEdit:b=>editRoutine(routineAt(b)),
    routineDry:b=>previewRoutine(b,true),routineRun:b=>previewRoutine(b,false),
    routineStop:async()=>routineEvent(await api('routine_stop')),
    routineHide:()=>{runStatus=null;render();},
    routineDelete:b=>{
        const r=routineAt(b);
        confirmDialog('移除快捷操作','<p>仅删除「'+h(r.title)+'」的本机配置。不会删除应用。</p>','移除',async()=>{
            const response=await api('routine_remove',{id:r.id,revision:r.revision,confirmed:true});
            if(page==='routines'&&!state.locked&&!state.private){savedRoutines=response.items;render();}
        },true);
    },
    pickProgram:async b=>{
        const edit=routineEdit,row=edit.steps[Number(b.dataset.index)];
        const chosen=await api('routine_pick');
        if(!chosen.cancelled&&routineEdit===edit&&$('#routineSteps')&&row.kind==='app'){
            row.pick=chosen.pick;row.value=chosen.path;redrawSteps();
        }
    },
    moreStep:()=>{if(routineEdit.steps.length<8)routineEdit.steps.push({kind:'wait',value:1000});redrawSteps();},
    raiseStep:b=>{const i=Number(b.dataset.index),steps=routineEdit.steps;if(i>0)[steps[i-1],steps[i]]=[steps[i],steps[i-1]];redrawSteps();},
    dropStep:b=>{const steps=routineEdit.steps;if(steps.length>1)steps.splice(Number(b.dataset.index),1);redrawSteps();}
};}
