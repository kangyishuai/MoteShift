// Manual, single-use routing of an unmatched local command. The original
// textarea range stays pinned while the host checks the selected thread.
let commandPanel=null,commandAttempt=0,commandDelivery=null;
function clearDelivery(d){
    if(!d||commandDelivery!==d)return;
    clearTimeout(d.timer);commandDelivery=null;
}
function stopAgentWork(){
    const current=commandDelivery;
    if(!current)return api('task_abort');
    clearDelivery(current);
    return api('task_command_drop',{owner:current.owner});
}
function trackDelivery(c){
    const d={owner:c.owner,acknowledged:false};
    commandDelivery=d;
    d.timer=setTimeout(()=>{
        if(commandDelivery===d)stopAgentWork().catch(()=>notify('请在助手页核对本次操作',true));
    },Math.max(0,c.until-performance.now()));
    return d;
}
function releaseCommand(owner){
    if(owner)api('task_command_drop',{owner}).catch(()=>notify('未收到关闭确认。请检查助手页',true));
}
function closeCommand(){
    commandAttempt++;
    const c=commandPanel;
    if(!c)return;
    commandPanel=null;
    clearTimeout(c.timeout);clearTimeout(c.refresh);
    releaseCommand(c.owner);
}
function endCommand(c,error){
    if(commandPanel!==c)return;
    closeCommand();dismiss();
    if(error)report(error);
}
function currentCommand(c){
    return commandPanel===c&&dom.dialog.open&&page==='voice'&&c.view===activeView&&c.ctx===contextVersion&&
        sameSpan(c.span)&&!state.locked&&!state.private&&state.preferences.boundary==='cloud'&&
        !document.hidden&&document.hasFocus()&&performance.now()<c.until&&!peerActive()&&
        !voiceStatus.group&&!voiceStatus.destination?.bound&&voiceStatus.phase==='idle';
}
function commandRequest(c){
    const t=c.task;
    return {owner:c.owner,span:c.span,...taskKey(t),reference:t.reference};
}
function commandView(c,name,body,action,run,important=false){
    confirmDialog(name,body,action,async()=>{
        if(!currentCommand(c)){endCommand(c,Error('口令或原选区已变化，请重新核对'));return;}
        await run();
    },important,'command');
}
function commandText(span){
    return '<p class="small">'+(span.selected?'只处理选中的文字':'未选中文字，本次处理草稿全文')+'</p>'+
        '<p class="limit" dir="auto">'+markedText(span.text)+'</p>';
}
async function commandOnce(){
    const span=editorSpan(),view=activeView,ctx=contextVersion,attempt=++commandAttempt;
    const result=await api('command_preview',{span});
    const fresh=()=>attempt===commandAttempt&&view===activeView&&ctx===contextVersion&&sameSpan(span)&&
        result.edit===span.edit&&!state.private&&!state.locked&&document.hasFocus()&&!document.hidden;
    if(!fresh()||dom.dialog.open)return;
    const matched=Object.hasOwn(pages,result.page);
    const eligible=state.preferences.boundary==='cloud'&&!peerActive()&&!voiceStatus.group&&
        !voiceStatus.destination?.bound&&voiceStatus.phase==='idle';
    const label=matched?'打开'+pages[result.page]:eligible?'选择接收会话':'前往助手页';
    const detail=matched?'这次只打开「'+h(pages[result.page])+'」。下次听写仍只产生文字。':
        eligible?'没有匹配本机口令。可以选择已登记的本机 Codex 运行会话。选择列表只读取轻遥的登记信息，不会提交文字。':
        '没有匹配本机口令。可前往助手页查看任务。转交口令需允许外部服务，先结束双机、听写和返回窗口。';
    confirmDialog('单次口令',commandText(span)+'<p>'+detail+'</p>'+
        '<p class="small">试试“打开设置”“切换窗口”或“查看待办”。</p>',label,async()=>{
        if(!fresh()||!dom.dialog.open)throw Error('草稿或页面已变化');
        if(matched||!eligible){go(matched?result.page:'agents');return;}
        const c={span,view,ctx,stage:'list',owner:null,until:performance.now()+60000};
        commandPanel=c;
        const begin=performance.now();
        let list;
        try{list=await api('task_command_list',{span});}
        catch(error){endCommand(c,error);return;}
        if(!currentCommand(c)){releaseCommand(list.owner);endCommand(c);return;}
        c.owner=list.owner;
        c.until=Math.min(c.until,begin+list.remaining);
        if(typeof c.owner!=='string'||!c.owner||!Number.isFinite(list.remaining)||!currentCommand(c)||
            !Array.isArray(list.items)||!list.items.length){
            endCommand(c,Error('没有可用会话，请回助手页核对登记'));return;
        }
        c.timeout=setTimeout(()=>endCommand(c,Error('本次口令核对已过期。草稿已保留。')),Math.max(0,c.until-performance.now()));
        chooseCommandTask(c,list.items);
    });
}
function chooseCommandTask(c,tasks){
    c.stage='choose';
    const labels=Object.fromEntries(tasks.map(t=>[t.id,t.title+' · '+(t.project||'本机')+' · '+t.reference]));
    commandView(c,'选择接收会话',field('本机 Codex · 进行中',select('commandChoice',{'':'请选择，不按名称自动匹配',...labels},''))+
        '<div id="commandTarget"></div><p>只读核对这一条会话的实例、工作目录和状态。不会恢复会话、读取历史轮次或提交口令。</p>'+
        '<p class="small">从打开列表起最多 60 秒。要加入队列还需另行确认。</p>', '只查这个会话',async()=>{
        const t=chosen();
        if(!t||t!==c.task||c.stage!=='choose')throw Error('请核对指定会话');
        c.stage='waiting';
        commandView(c,'正在核对会话',identity(t)+'<p role="status">只读检查中，尚未提交文字。关闭即可取消。</p>',null,null);
        try{
            await api('task_command_probe',{...commandRequest(c),confirmed:true});
            if(commandPanel===c&&c.stage==='waiting'&&!c.busy)fetchCommandReview(c);
        }catch(error){endCommand(c,error);}
    });
    const target=$('#commandChoice'),button=dom.dialog.querySelector('[data-action=accept]');
    const chosen=()=>tasks.find(t=>target.value===t.id&&t.provider==='codex'&&t.instance==='local'&&t.state==='running');
    target.value='';button.disabled=true;
    target.addEventListener('change',()=>{
        c.task=chosen();
        $('#commandTarget').innerHTML=c.task?identity(c.task):'';
        button.disabled=!c.task;
    });
}
async function fetchCommandReview(c){
    if(commandPanel!==c||c.busy||c.stage!=='waiting')return;
    if(!currentCommand(c)){endCommand(c);return;}
    c.busy=true;clearTimeout(c.refresh);
    try{
        const p=await api('task_command_review',commandRequest(c));
        if(!currentCommand(c)){endCommand(c);return;}
        if(p.waiting===true){
            c.refresh=setTimeout(()=>fetchCommandReview(c),1000);
            return;
        }
        const span=c.span,t=c.task;
        if(p.owner!==c.owner||!p.token||p.target?.id!==t.id||p.target.revision!==t.revision||
            p.target.title!==t.title||p.target.project!==t.project||!validQueueTarget(p,{...t,scope:p.scope})||
            p.span?.selected!==span.selected||p.span.start!==span.start||p.span.end!==span.end||
            p.span.edit!==span.edit||p.span.revision!==span.revision||p.body.replace(/\r\n?/g,'\n')!==span.text||
            !Number.isFinite(p.remaining)||p.remaining<=0)throw Error('会话、口令或选区不一致，请重新核对');
        c.stage='review';
        const place=span.selected?'选中口令':'草稿全文';
        commandView(c,'确认口令入队',identity(p.target)+queueReview(p,place)+
            '<p class="small">只新增一条排队消息，不会替你回复待办、批准权限或停止任务。</p>', '确认入队',async()=>{
            if(c.stage!=='review')throw Error('本次口令已结束');
            const request={...commandRequest(c),...queueApproval(p),token:p.token,confirmed:true,action:'queue'};
            c.stage='submitted';
            const delivery=trackDelivery(c),reply=api('task_confirm',request);
            clearTimeout(c.timeout);commandPanel=null;
            dismiss();go('agents');
            try{
                const result=await reply;
                delivery.acknowledged=true;
                if(result?.sending===false)clearDelivery(delivery);
            }catch(error){
                if(commandDelivery===delivery){
                    clearDelivery(delivery);releaseCommand(delivery.owner);
                }
                throw error;
            }finally{loadBoard().catch(report);}
        },true);
        bindQueueReview();
    }catch(error){endCommand(c,error);}
    finally{c.busy=false;}
}
document.addEventListener('visibilitychange',()=>{
    if(document.hidden&&commandPanel)endCommand(commandPanel);
    if(document.hidden&&commandDelivery)stopAgentWork().catch(()=>notify('请在助手页核对是否停止',true));
});
