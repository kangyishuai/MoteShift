// Independent consent for a count. No row, reply token, resource label or
// approval action is accepted by the renderer.
function permissionCount(t,detail=false){
    const p=t.permissions,v=p?.info;
    if(t.provider!=='opencode'||!t.canReadPermissions||t.opencodePrivate||!v||
       !Number.isFinite(p.until)||performance.now()>=p.until||
       !Number.isInteger(v.count)||v.count<0||v.count>64||!/^[0-9a-f]{8}-[0-9a-f]{8}$/.test(v.fingerprint)||
       t.catalog||t.forms||!modelHosts().some(h=>h.url===p.url&&h.id===p.service))return '';
    const mark=' data-permissions="'+h(t.id)+'" data-revision="'+t.revision+'"';
    const text='OpenCode · 查询时 '+v.count+' 项待审批';
    if(!detail)return '<small class="activity'+(v.count?' attention':'')+'"'+mark+'>'+text+'</small>';
    return '<div class="panel inset"'+mark+'><b>'+text+'</b><p class="small">'+h(p.url)+' · '+h(v.fingerprint)+'</p>'+
        '<small>最多显示 40 秒。空清单不能证明已结束。请在原助手核对和操作。</small></div>';
}
function permissionSection(t,attrs){
    if(t.provider!=='opencode')return '';
    if(t.opencodePrivate)return '<p class="tip">私密清单已停用 OpenCode 的会话查询与模型更改。</p>';
    if(!modelHosts().length)return '';
    const ready=state.monitored&&t.canReadPermissions;
    return '<div class="spread"><b>待审批</b>'+(ready?btn('taskPermissions','查待审批数量','info','chip',attrs):'')+'</div>'+
        (permissionCount(t,true)||'<p class="small">'+(ready?'只查一次数量。不会替你同意或拒绝。':!state.monitored?'请先核对系统锁定保护。':'请登记有效的 OpenCode 会话编号。')+'</p>');
}
function forgetPermissionCounts(){
    for(const task of board?.items||[])delete task.permissions;
    for(const n of $$('[data-permissions]'))n.textContent='';
}
function observePermissionCounts(list,began){
    for(const task of list.items)if(task.permissions){
        const left=task.permissions.remaining;
        if(!Number.isSafeInteger(left)||left<1||left>40000)delete task.permissions;
        else{
            task.permissions.until=began+left;
            if(!permissionCount(task))delete task.permissions;
        }
    }
    for(const n of $$('#dialog [data-permissions]')){
        const t=list.items.find(t=>t.id===n.dataset.permissions&&String(t.revision)===n.dataset.revision);
        if(!t||!permissionCount(t))n.textContent='待审批查询已失效';
    }
}
function permissionMatches(p,t,extra){
    const model=p.models;
    const exact=board?.items.find(x=>x.id===t.id&&x.revision===t.revision);
    return state.monitored&&t.canReadPermissions&&!t.opencodePrivate&&t.provider==='opencode'&&
        currentTaskOnBoard(board,p.target)&&exact?.canReadPermissions&&!exact.opencodePrivate&&
        p.body===''&&p.operation==null&&p.change==null&&model&&
        state.revision===extra.config&&model.service===extra.service&&model.url===extra.url&&
        typeof model.withPassword==='boolean'&&model.withPassword===extra.withPassword&&
        modelHosts().some(v=>v.id===model.service&&v.url===model.url);
}
function reviewPermissions(p,t,extra,left,context){
    if(!permissionMatches(p,t,extra)){
        taskPreview=null;api('task_drop',{token:p.token}).catch(()=>{});
        throw Error('本机服务或会话已变化，请重新核对');
    }
    const origin=p.models;
    const body='<div id="permissionScope" class="stack">'+identity(t)+
        '<div class="tip"><b>OpenCode V2</b><p class="small">'+h(origin.url)+' · '+
        (origin.withPassword?'使用这个地址的独立密码':'不用密码')+'</p></div>'+
        '<p>核对本机会话和工作目录，读取这条会话待审批清单，再核对一次会话。清单可能带工具名称、路径和说明。</p>'+
        '<p class="small">只显示数量和核对标识。不查询聊天记录，不会批准、拒绝或发送消息。保留本机标记和原回执。本次确认最多有效 '+Math.ceil(left/1000)+' 秒。</p></div>'+
        peerGrant('countOnly','已核对本机服务和会话，同意读取本次清单并计数');
    const expires=performance.now()+left;
    confirmDialog('只查一次待审批数量',body,'读取并计数',async()=>{
        if(!dom.dialog.open||taskPreview!==p.token||!$('#countOnly')?.checked||state.locked||state.private||document.hidden||
            !document.hasFocus()||context!==contextVersion||performance.now()>=expires||
            $('#permissionScope')?.innerHTML!==visible||!permissionMatches(p,t,extra))throw Error('本次确认已失效，请重新选择');
        const response=api('task_confirm',{token:p.token,action:'permissions',confirmed:true,countOnly:true,
            ...taskKey(t),reference:t.reference,provider:t.provider,models:origin,config:extra.config});
        taskPreview=null;dismiss();
        if(board){board.sending=true;render();}
        try{await response;}finally{await loadBoard();}
    });
    const visible=$('#permissionScope').innerHTML,accept=dom.dialog.querySelector('[data-action=accept]');
    accept.disabled=true;
    $('#countOnly').addEventListener('change',e=>{accept.disabled=!e.target.checked;});
    dom.dialog.querySelector('[data-action=dismiss]')?.focus();
    setTimeout(()=>{
        if(taskPreview!==p.token)return;
        taskPreview=null;dismiss();api('task_drop',{token:p.token}).catch(()=>{});notify('已过期，请重新核对');
    },left);
}
