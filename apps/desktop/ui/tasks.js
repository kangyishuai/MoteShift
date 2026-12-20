// Local bookmarks only. Private conversation lists never load on startup.
const taskStates={question:'待答复',approval:'待审批',running:'进行中',idle:'空闲',offline:'离线',unknown:'未标记'};
let board=null,boardVersion=0,taskPreview=null,probeTimer,hintTimer,hintRequest=0,watchReview=null;
function cancelWatch(){
    const token=watchReview;
    watchReview=null;
    if(token)api('task_watch_cancel',{token}).catch(()=>{});
}
const eventLabels={started:'会话已打开',working:'收到开始提示',question:'可能待答复',permission:'可能待审批',stopped:'收到停止提示',problem:'收到异常提示',closed:'收到关闭提示'};
function hintText(t){
    if(!t.watching)return '';
    if(!t.hint)return '状态读取失败 · 回宿主核对';
    const remaining=Math.max(1,Math.ceil(t.hint.remaining/60));
    const age=t.hint.age;
    if(!Object.hasOwn(eventLabels,t.hint.kind)||!Number.isInteger(age)||age<0)return '等待状态提示 · 剩余 '+remaining+' 分钟';
    if(age>=90)return '提示已过期 · 回宿主核对';
    return eventLabels[t.hint.kind]+' · '+(age<5?'刚刚':age+' 秒前');
}
function activityLine(t){
    return '<small class="activity" data-hint="'+h(t.id)+'">'+h(hintText(t))+'</small>';
}
function scheduleHints(delay=5000){
    clearTimeout(hintTimer);
    if(document.hidden||page!=='agents'||!board?.items.some(t=>t.watching)||state.private||state.locked)return;
    hintTimer=setTimeout(updateHints,delay);
}
async function updateHints(){
    const list=board,version=boardVersion,request=++hintRequest;
    if(!list||document.hidden||page!=='agents'||state.private||state.locked)return;
    let info;
    try{info=await api('task_hints');}catch{info=null;}
    if(board!==list||version!==boardVersion||request!==hintRequest||page!=='agents'||state.private||state.locked)return;
    for(const t of list.items.filter(t=>t.watching)){
        const row=info?.find(x=>x.id===t.id&&x.revision===t.revision);
        t.watching=!info||!!row;
        t.hint=row?.hint??null;
        for(const label of $$('[data-hint]')){
            if(label.dataset.hint===t.id){
                label.textContent=t.watching?hintText(t):'已停止接收';
                label.classList.toggle('attention',t.hint?.age<90&&['permission','question'].includes(t.hint?.kind));
            }
        }
    }
    if($('#stopHints'))$('#stopHints').hidden=!list.items.some(t=>t.watching);
    scheduleHints();
}
document.addEventListener('visibilitychange',()=>scheduleHints(0));
window.addEventListener('focus',()=>scheduleHints(0));
const taskKey=t=>({id:t.id,revision:t.revision});
const runtimeStates={running:'正在运行',question:'等待答复',approval:'等待审批',both:'等待答复和审批',idle:'当前空闲',unloaded:'尚未加载',error:'宿主异常',unknown:'未知状态'};
let runtimeTimer,prepareSeq=0;
const turnStates={running:'进行中',completed:'已完成',failed:'已失败',interrupted:'已中断'};
function turnView(t,detail=false){
    const sample=t.turn,d=sample?.info;
    if(!d||t.provider!=='codex'||!Object.hasOwn(turnStates,d.state)||!Number.isFinite(sample.until)||performance.now()>=sample.until)return '';
    const attr=' data-turn="'+h(t.id)+'"';
    const label='最近一轮 · 查询时'+turnStates[d.state];
    if(!detail)return '<small class="activity"'+attr+'>'+h(label)+'</small>';
    const stamp=seconds=>new Date(seconds*1000).toLocaleString();
    return '<div class="panel inset"'+attr+'><b>'+h(label)+'</b>'+
        '<p class="small">开始 '+h(stamp(d.start))+(d.end?' · 结束 '+h(stamp(d.end)):'')+'</p>'+
        '<p class="small" dir="ltr">'+h(d.id)+'</p><small>实例与会话 '+h(d.fingerprint)+' · 最多保留 40 秒</small>'+
        '<p class="small">这条信息不能用作回执。请回原助手核对后再答复或中断。</p></div>';
}
function runtimeText(t,detail=false){
    const sample=t.runtime,info=sample?.info;
    if(!info||t.provider!=='codex'||!Number.isFinite(sample.until)||performance.now()>=sample.until)return '';
    const status=Object.hasOwn(runtimeStates,info.state)?runtimeStates[info.state]:runtimeStates.unknown;
    return 'Codex 查询时 · '+status+(detail?' · '+(info.pinned?'匹配原实例':'本次查询实例')+' '+info.fingerprint:'');
}
function runtimeLine(t,detail=false){
    const caption=runtimeText(t,detail);
    if(!caption)return '';
    return '<small class="activity" data-runtime="'+h(t.id)+'">'+h(caption)+'</small>';
}
function expireRuntimes(){
    clearTimeout(runtimeTimer);
    const now=performance.now();
    let delay=Infinity;
    for(const task of board?.items||[]){
        if(task.turn){
            if(task.turn.until<=now){
                delete task.turn;
                for(const n of $$('[data-turn]'))if(n.dataset.turn===task.id)n.textContent='轮次查询已过期';
            }else delay=Math.min(delay,task.turn.until-now);
        }
        if(task.permissions){
            if(task.permissions.until<=now){
                delete task.permissions;
                for(const n of $$('[data-permissions]'))if(n.dataset.permissions===task.id)n.textContent='待审批查询已过期';
            }else delay=Math.min(delay,task.permissions.until-now);
        }
        if(task.dsh){
            if(task.dsh.until<=now){
                delete task.dsh;
                for(const n of $$('[data-dsh]'))if(n.dataset.dsh===task.id)n.textContent='核对已过期';
            }else delay=Math.min(delay,task.dsh.until-now);
        }
        if(task.claude){
            if(task.claude.until<=now){
                delete task.claude;
                for(const n of $$('[data-claude]'))if(n.dataset.claude===task.id)n.textContent='状态查询已过期';
            }else delay=Math.min(delay,task.claude.until-now);
        }
        if(!task.runtime)continue;
        if(task.runtime.until<=now){
            delete task.runtime;
            for(const n of $$('[data-runtime]'))if(n.dataset.runtime===task.id)n.textContent='查询已过期';
        }else delay=Math.min(delay,task.runtime.until-now);
    }
    if(Number.isFinite(delay))runtimeTimer=setTimeout(expireRuntimes,Math.ceil(delay));
}
function clearTasks(leaving=false){
    cancelOpening();if(!leaving||!appUncertain)showOpenOutcome('');
    installed={};appRead++;
    resetTaskView();
    forgetTaskWindow();
    clearQuestionList();
    prepareSeq++;clearTimeout(catalogExpiry);clearTimeout(runtimeTimer);
    cancelWatch();clearTimeout(hintTimer);clearTimeout(probeTimer);hintRequest++;board=null;boardVersion++;
    taskPreview=null;
}
function abortTask(){
    forgetPermissionCounts();
    forgetTaskWindow();
    clearQuestionList();
    boardVersion++;prepareSeq++;hintRequest++;clearTimeout(catalogExpiry);clearTimeout(probeTimer);clearTimeout(runtimeTimer);
    taskPreview=null;
    if(board)for(const task of board.items){delete task.scope;delete task.runtime;delete task.turn;delete task.claude;delete task.dsh;delete task.catalog;}
    for(const n of $$("[data-model]"))n.textContent="";
    for(const n of $$('[data-runtime],[data-turn],[data-claude],[data-dsh]'))n.textContent='';
    stopAgentWork().then(loadBoard).catch(()=>notify('未收到停止回执，请核对助手状态',true));
}
async function loadBoard(){
    if(page!=='agents'||state.private||state.locked)return;
    const v=++boardVersion,view=activeView,ctx=contextVersion;
    const began=performance.now();
    const list=await api('task_list');
    if(v!==boardVersion||view!==activeView||ctx!==contextVersion||state.private||state.locked)return;
    for(const node of $$('#dialog [data-runtime]')){
        const fresh=list.items.find(t=>t.id===node.dataset.runtime);
        if(!fresh?.runtime)node.textContent='查询已过期';
    }
    observePermissionCounts(list,began);
    for(const task of list.items)if(task.dsh){
        const left=task.dsh.remaining;
        if(!Number.isInteger(left)||left<=0||left>40000||!task.canReadDsh)delete task.dsh;
        else task.dsh.until=began+left;
    }
    for(const node of $$('#dialog [data-dsh]')){
        const t=list.items.find(t=>t.id===node.dataset.dsh);
        if(!t?.dsh||!dshLine(t))node.textContent='核对已过期';
    }
    for(const task of list.items)if(task.claude){
        const left=task.claude.remaining;
        if(!Number.isInteger(left)||left<=0||left>40000||!task.canReadClaude)delete task.claude;
        else task.claude.until=began+left;
    }
    for(const node of $$('#dialog [data-claude]')){
        const t=list.items.find(t=>t.id===node.dataset.claude);
        if(!t?.claude||!claudeLine(t))node.textContent='状态查询已过期';
    }
    for(const task of list.items)if(task.turn){
        const left=task.turn.remaining;
        if(!Number.isFinite(left)||left<=0||left>40000)delete task.turn;
        else task.turn.until=began+left;
    }
    for(const node of $$('#dialog [data-turn]')){
        const t=list.items.find(t=>t.id===node.dataset.turn);
        if(!t?.turn||!turnView(t))node.textContent='轮次查询已过期';
    }
    if(!list.sending&&commandDelivery?.acknowledged)clearDelivery(commandDelivery);
    if(appOpening&&!openingMatches(appOpening,list))invalidateOpening(appOpening);
    if(taskWindow&&!currentTaskOnBoard(list,taskWindow.task))rejectWindowTask(taskWindow);
    invalidateTaskDetail(list);
    board=list;
    catalogTimer(list,began);trackQuestions(list,began);
    for(const task of list.items)if(task.runtime)task.runtime.until=began+Math.max(0,59-task.runtime.age)*1000;
    expireRuntimes();scheduleHints();
    clearTimeout(probeTimer);
    const probe=list.items.find(t=>t.scope);
    if(probe){
        const left=probe.scopeRemaining-(performance.now()-began);
        if(!Number.isFinite(left)||left<=0)delete probe.scope;
        else probeTimer=setTimeout(()=>loadBoard().catch(report),left+1);
    }
    state.blocked=board.items.flatMap(t=>t.pending?[t.pending]:[]);
    renderRail();paintTasks(true);
}
function taskNew(){
    confirmDialog('登记本机会话',
        field('助手',select('assistant',agentNames,'codex'))+field('会话编号',input('taskRef','','Codex 聊天链接或原会话编号','maxlength="144" autocomplete="off" spellcheck="false"'))+
        field('方便自己辨认的名称',input('taskName','','例如，检查首页布局','maxlength="60" autocomplete="off"'))+
        '<div class="cols">'+field('项目（选填）',input('taskProject','','本机','maxlength="60"'))+
        field('当前标记',select('taskState',taskStates,'unknown'))+'</div>'+
        '<p class="small">保存在本机，配置备份不包含这些信息。请勿填写密钥、正文或私密路径。</p>',
        '保存到本机',async()=>{
            const val=k=>$('#'+k).value.trim();
            await api('task_add',{task:{provider:val('assistant'),instance:'local',reference:val('taskRef'),title:val('taskName'),
                project:val('taskProject'),state:val('taskState')}});
            await loadBoard();notify('已登记，没有启动助手');
        });
}
function taskSnapshot(b,list){
    const task=list?.items[Number(b.dataset.index)];
    return task&&!list.sending&&task.id===b.dataset.id&&String(task.revision)===b.dataset.revision&&
        receiptTag(task)===b.dataset.receipt?task:null;
}
function invalidateTaskDetail(list){
    const mark=$('#dialog #markState');
    if(dom.dialog.open&&mark&&!taskSnapshot(mark,list)){
        dismiss();notify('任务或待核对操作有变化，请重新选择',true);
    }
}
function taskAt(b){
    const task=b&&taskSnapshot(b,board);
    if(!task||!b.isConnected||state.locked||state.private||boardCovered||page!=='agents'||(b.closest('dialog')&&!dom.dialog.open))
        throw Error('任务已变化，请重新选择');
    const mark=$('dialog #markState');
    if(mark&&b!==mark&&b.closest('dialog')&&mark.value!==task.state)
        throw Error('本机标记尚未保存。请先更新标记，或改回原选项。');
    return task;
}
function identity(t){
    return '<div class="panel inset"><b><bdi>'+markedText(t.title)+'</bdi></b><p class="small">'+
        h(hostName()+' · '+agentNames[t.provider])+' · <bdi>'+markedText(t.project||'未填项目')+'</bdi></p>'+
        '<p class="small" dir="ltr">'+h(t.reference)+'</p></div>';
}
function showTask(i){
    const t=board?.items[i];
    if(!t||state.locked||state.private||board.sending)return;
    const attributes=taskAttributes({task:t,index:i});
    const canLink=t.provider==='codex'&&state.platform==='macos'&&!t.pinned;
    let body='<div id="openIdentity">'+identity(t)+'</div>'+runtimeLine(t,true)+turnView(t,true)+field('本机标记',select('markState',taskStates,t.state,attributes));
    if(t.pinned)body+='<p class="small">已有实例绑定。系统打开应用时无法确认它正使用该实例，因此不传会话编号。</p>';
    if(t.pending&&t.provider==='opencode')body+='<p class="alert">模型更改 #'+h(t.pending.id)+' 未确认。本版轻遥不能解除这次冻结，请回 OpenCode 查看和操作。</p>';
    else if(t.pending)body+='<p class="alert">操作 #'+h(t.pending.id)+(t.pending.queued?' 已入队，尚未确认结束。':' 回执未知。')+' 核对原操作后才能再次投递。</p>';
    else if(['approval','question'].includes(t.state))body+='<p class="small">请回原会话查看问题和权限。轻遥不会替你作答或批准。</p>';
    else if(t.canQueue&&board.queue){
        body+='<p class="small">'+(state.preferences.boundary!=='cloud'?'当前处理范围限制外发。可在语音草稿页更改。':
            reconciliation||queuedDraft?'请先到语音页核对草稿。':state.draft.trim()?'当前草稿共 '+[...state.draft].length+' 字。加入队列前将单独核对。':'先到语音草稿页准备内容，再来这里核对。')+'</p>';
    }
    body+='<div class="actions">'+btn('taskOpen',canLink?'打开会话链接':'打开应用','arrow','',attributes+(installed[t.provider]?'':' disabled'))+
        (state.monitored?btn('taskWindow','定位已开窗口','windows','',attributes):'')+
        (board.queue&&t.provider==='codex'?btn('taskLive','查当前状态','info','',attributes):'')+
        (board.queue&&t.provider==='codex'?btn('taskTurn','查看最近一轮','history','',attributes):'')+
        (board.queue&&t.provider==='codex'&&t.pending?btn('taskCheck','查原回执','refresh','',attributes):'')+
        (board.queue&&!t.pending&&t.canQueue&&!reconciliation&&!queuedDraft&&state.draft.trim()&&state.preferences.boundary==='cloud'?btn(t.scope?'taskQueue':'taskProbe',t.scope?'核对草稿':'检查会话','note','',attributes):'')+
        (t.pending?'':btn('taskRemove','移除登记','trash','quiet',attributes))+'</div>';
    body+=dshSection(t,attributes)+claudeSection(t,attributes)+permissionSection(t,attributes)+questionSection(t,attributes)+modelSection(t,attributes);
    body+='<div class="spread"><div><b>本机状态提示</b>'+activityLine(t)+'</div><div class="actions">'+
        btn('taskWatch',t.watching?'接入说明':'接收提示','agents','chip',attributes)+
        (t.watching?btn('taskWatchStop','停止接收','stop','chip',attributes):'')+'</div></div>'+
        (t.watching?'<p class="small">只作提醒，不算执行回执。更新标记或关闭工作区会停止接收。</p>':'');
    confirmDialog('任务详情',body,'更新标记',async()=>{
        const field=$('#markState');
        const active=taskAt(field);
        if(active.id!==t.id||active.revision!==t.revision||receiptTag(t)!==receiptTag(active))throw Error('请重新确认标记');
        await api('task_mark',{...taskKey(t),state:field.value});
        await loadBoard();notify('仅更新本机标记');
    });
    bindTaskOpen(t);
}
function validQueueTarget(preview,t){
    return preview?.target?.provider==='codex'&&preview.target.instance==='local'&&preview.target.reference===t.reference&&
        typeof preview.directory==='string'&&!!preview.directory.trim()&&/^[0-9a-f]{12}$/.test(preview.scope)&&preview.scope===t.scope;
}
function queueReview(p,range){
    return '<section id="queueReview"><b>宿主最近报告的工作目录</b><p class="queue-path" dir="ltr">'+h(p.directory)+'</p>'+
        '<p class="small">发送前会再核对一次。入队后，助手的实际工作目录仍可能变化。</p><p class="small">实例和会话指纹 · '+h(p.scope)+'</p><b>将交给助手的'+h(range)+'</b>'+
        pagingControls()+'<p id="reviewVersions" class="queue-body" dir="auto">'+markedText(p.body)+'</p></section>'+
        '<div class="alert">将交给本机 Codex 正在运行的会话。助手可能上云、计费并执行操作。入队后不能靠轻遥撤回。</div>'+
        '<label class="peer-check"><input type="checkbox" id="queueVerified">已核对工作目录、会话编号和本次文字</label>';
}
function bindQueueReview(){
    bindPaging();
    const input=$('#queueVerified'),btn=dom.dialog.querySelector('[data-action=accept]');
    btn.disabled=true;
    input.addEventListener('change',()=>{btn.disabled=!input.checked;});
}
function queueApproval(p){
    if(!dom.dialog.open||!$('#queueVerified')?.checked)throw Error('请先核对目标和正文');
    return {targetChecked:true,directory:p.directory,scope:p.scope};
}
async function prepareTask(b,action,extra={},target=null){
    const t=target||taskAt(b),view=activeView,version=boardVersion,send=action==='queue';
    if(send)draftReady();
    if(['permissions','forms','models','switch_model'].includes(action))forgetPermissionCounts();
    const request=++prepareSeq,ctx=contextVersion,started=performance.now(),edit=state.edit;
    const stale=()=>request!==prepareSeq||view!==activeView||version!==boardVersion||!dom.dialog.open||
        !b.isConnected||state.private||state.locked||ctx!==contextVersion||!document.hasFocus();
    let preview;
    try{preview=await api('task_prepare',{...taskKey(t),action,...extra,operation:action==='check'?t.pending?.id:undefined,text:send?state.draft:''});}
    catch(error){if(stale())return;throw error;}
    if(stale()||preview.target.id!==t.id||preview.target.revision!==t.revision||
        preview.target.reference!==t.reference||(action==='check'&&(!t.pending?.id||preview.operation!==t.pending.id))||(send&&(preview.body!==state.draft||state.edit!==edit||!validQueueTarget(preview,t)))){
        await api('task_drop',{token:preview.token}).catch(()=>{});
        if(!stale()&&(send||action==='check'))throw Error('会话、目录、草稿或原操作已变化，请重新检查');return;
    }
    taskPreview=preview.token;
    const inspect=action==='status',probe=action==='probe',models=action==='models',claude=action==='claude_status',dsh=action==='dsh_list';
    if(dsh&&(!t.canReadDsh||t.provider!=='dsh'||!validateDshPreview(preview.dsh)||
        !currentTaskOnBoard(board,preview.target)||preview.target.provider!=='dsh'||preview.body!=='')){
        taskPreview=null;await api('task_drop',{token:preview.token});throw Error('请核对本机路径和原任务');
    }
    if(claude&&(!t.canReadClaude||t.provider!=='claude'||preview.target.provider!=='claude'||
       !preview.claudeProgram||!currentTaskOnBoard(board,preview.target)||preview.body!=='')){
        taskPreview=null;await api('task_drop',{token:preview.token});throw Error('请重新核对程序与任务');
    }
    const switching=action==='switch_model';
    const left=Math.min(60000,Number(preview.remaining??60000))-(performance.now()-started)-(switching?17000:0);
    if(!Number.isFinite(left)||left<=0){
        taskPreview=null;await api('task_drop',{token:preview.token});throw Error('确认时间不足，请重新读取');
    }
    if(action==='permissions')return reviewPermissions(preview,t,extra,left,ctx);
    const turn=action==='turn',forms=action==='forms';
    const warning=dsh?dshReview(preview.dsh):claude?claudeWarning(preview):forms?formReview(preview.models):turn?'<p>向本机 Codex 请求这个会话最近一轮的编号、状态和时间。不请求消息列表。基本信息可能附带预览，轻遥不展示或保存预览。</p><p>只读一次。答复和中断仍需回原助手确认。</p>':switching?modelChangePreview(preview.change):models?modelReview(preview.models):send?queueReview(preview,'草稿全文'):
        inspect||probe?'<p>通过本机 Codex 代理核对这一条已登记会话。只请求基本信息，不恢复会话、不查询历史轮次或提交文字。</p>'+
        '<p class="small">宿主可能附带标题和摘要，不会显示或保存这些内容。</p>'+
        (probe?'<p>仅在会话进行中且没有待处理请求时允许进一步核对草稿。不会自动入队。</p>':
        '<p>状态只在当前视图短暂显示。不会解冻未决操作，也不能证明任务已完成或正在使用哪个模型。</p>'):
        '<p><strong>本次仅核对操作 #'+h(preview.operation)+'</strong></p><p>只向本机 Codex 请求这个会话最多 96 轮摘要和 256 项队列，用编号核对原消息。摘要仅在内存中核对，不进历史。</p>';
    confirmDialog(dsh?'只核对保存记录':claude?'查询 Claude Code 状态':forms?'只读核对待答问题':turn?'读取最近一轮':switching?'确认更改此会话':models?'只读核对模型':send?'确认加入队列':inspect?'查当前状态':probe?'入队前核对':'核对原操作',identity(preview.target)+warning+
        '<p class="small">本次确认最多 '+Math.ceil(left/1000)+' 秒，离开窗口须重新核对。</p>',dsh?'启动并核对':claude?'只查一次':forms?'读取选项':turn?'只查轮次':switching?'确认切换':models?'确认读取':send?'确认入队':inspect?'只查状态':probe?'检查会话':'只读核对',async()=>{
            if(taskPreview!==preview.token||ctx!==contextVersion||state.private||state.locked||!document.hasFocus())throw Error('已过期，请重新核对');
            if(action==='check'&&!board?.items.some(item=>item.id===t.id&&item.revision===t.revision&&receiptTag(item)===receiptTag(t)))
                throw Error('操作或回执已变更，请回到任务列表重新核对');
            if(send)draftReady();
            if(send&&(edit!==state.edit||state.draft!==preview.body||!validQueueTarget(preview,t)))throw Error('草稿已更新，请重新预览');
            if(dsh&&(!dshMatch(preview.dsh)||!currentTaskOnBoard(board,preview.target)))throw Error('请重新确认启动范围');
            if(claude&&(!$('#claudeScope')?.checked||!currentTaskOnBoard(board,preview.target)||
                $('#claudeProgram')?.textContent!==preview.claudeProgram))throw Error('请重新核对读取范围和程序');
            const response=api('task_confirm',{token:preview.token,reference:t.reference,operation:preview.operation,models:preview.models,change:preview.change,confirmed:true,action,
                ...(dsh?{...taskKey(t),provider:t.provider,dsh:preview.dsh,profileApproved:true}:{}),
                ...(claude?{...taskKey(t),provider:t.provider,claudeProgram:preview.claudeProgram,activeMetadata:true}:{}),
                ...(send?queueApproval(preview):{})});
            taskPreview=null;
            dismiss();
            if(board){board.sending=true;render();}
            try{await response;}finally{await loadBoard();}
        },send||switching);
    if(claude||dsh){
        const accept=dom.dialog.querySelector('[data-action="accept"]');
        accept.disabled=true;
        $(dsh?'#dshScope':'#claudeScope').addEventListener('change',e=>{accept.disabled=!e.target.checked;});
    }
    if(send)bindQueueReview();
    dom.dialog.querySelector('[data-action="dismiss"]')?.focus();
    setTimeout(()=>{
        if(taskPreview===preview.token){taskPreview=null;dismiss();api('task_drop',{token:preview.token}).catch(()=>{});notify('确认已过期，请重新检查会话');}
    },left);
}
async function reviewWatch(b){
    const t=taskAt(b),view=activeView,version=boardVersion;
    const binding={...taskKey(t),config:state.revision,provider:t.provider,reference:t.reference};
    let info;
    try{info=await api('task_watch_help',binding);}
    catch(e){if(b.isConnected&&dom.dialog.open&&view===activeView&&version===boardVersion)throw e;return;}
    if(!b.isConnected||!dom.dialog.open||activeView!==view||boardVersion!==version||state.private||state.locked||!document.hasFocus()){
        if(info.token)await api('task_watch_cancel',{token:info.token}).catch(()=>{});
        return;
    }
    watchReview=info.token;
    const adapter=['opencode','antigravity'].includes(t.provider)?'需要一个本机适配器，按说明传入三个字段。':
        (t.provider==='dsh'?'需要兼容的命令钩子插件。':'可由兼容的命令钩子提供。');
    const help='<p class="small">'+adapter+'轻遥不会修改你的助手设置。</p>'+
        '<details><summary>查看本机接入参数</summary><div class="stack">'+
        field('程序路径',input('hookProgram',info.executable,'','readonly spellcheck="false"'))+
        field('两个参数',input('hookArgs',info.args.join(' '),'','readonly spellcheck="false"'))+
        '<p class="small">通过标准输入传入一条 JSON。建议只传版本、会话编号和事件。</p>'+
        '<code class="sample-note">'+h(JSON.stringify({v:1,reference:t.reference,event:'working'}))+'</code></div></details>';
    const copy=identity(t)+'<p>只接收本机这个会话的提示，一小时后自动停止。任务结果请回宿主核实。</p>'+
        '<p class="small">宿主可能附带正文或路径。轻遥在内存中筛选，不保存原消息。切换应用时仍接收。锁定、隐私、急停或关窗后停止。</p>'+help;
    const blocked=!state.monitored;
    if(info.token)setTimeout(()=>{if(watchReview===info.token){cancelWatch();dismiss();notify('确认已过期，请重新打开任务');}},60000);
    confirmDialog(t.watching?'接入说明':'接收状态提示',copy+(blocked?'<p class="alert">系统锁定监听不可用，请到设置中重新检查。</p>':''),
        !info.token||t.watching||blocked?null:'接收一小时',async()=>{
            if(info.token!==watchReview||t.watching||view!==activeView||boardVersion!==version||state.private||state.locked||!document.hasFocus())throw Error('请重新核对任务');
            const owner=dialogCommit;
            const current=()=>watchReview===info.token&&dom.dialog.open&&owner===dialogCommit&&
                view===activeView&&page==='agents'&&!state.locked&&!state.private;
            try{await api('task_watch_start',{...binding,token:info.token,confirmed:true});}
            catch(error){if(!current())return;cancelWatch();dismiss();throw error;}
            if(!current()){
                await api('task_watch_cancel',{token:info.token}).catch(()=>{});return;
            }
            watchReview=null;
            await loadBoard();
            if(owner===dialogCommit&&view===activeView&&dom.dialog.open)notify('已开启，等待本机事件');
        });
}
function taskActions(){
    return {
        taskWindow:offerTaskWindow,chooseTaskWindow,taskWatch:reviewWatch,
        taskWatchStop:async b=>{
            if(!b.isConnected||b.disabled)return;
            const t=taskAt(b),owner=dialogCommit,view=activeView,ctx=contextVersion;
            const current=()=>b.isConnected&&dom.dialog.open&&owner===dialogCommit&&view===activeView&&ctx===contextVersion;
            b.disabled=true;
            try{await api('task_watch_stop',taskKey(t));}catch(e){if(current())throw e;return;}
            finally{if(current())b.disabled=false;}
            if(!current()){scheduleHints(0);return;}
            dismiss();await loadBoard();
            if(view===activeView&&ctx===contextVersion&&!dom.dialog.open)notify('已停止接收这个任务的提示');
        },
        taskWatchEnd:async()=>{await api('task_watch_end');await loadBoard();notify('已停止全部状态接收');},
        taskNew,...boardActions(),
        taskOpen:openAssistant,
        taskRemove:b=>{
            const t=taskAt(b);
            confirmDialog('从轻遥移除',identity(t)+'<p>只移除本机登记，助手里的会话不会改变。</p>','移除登记',async()=>{
                await api('task_remove',taskKey(t));await loadBoard();
            },true);
        },
        taskPermissions:b=>modelSource(b,'permissions'),taskDsh:offerDsh,taskClaude:b=>prepareTask(b,'claude_status'),taskTurn:b=>prepareTask(b,'turn'),taskLive:b=>prepareTask(b,'status'),taskProbe:b=>prepareTask(b,'probe'),
        taskQueue:b=>prepareTask(b,'queue'),taskCheck:b=>prepareTask(b,'check'),
        taskStop:async()=>{boardVersion++;hintRequest++;await stopAgentWork();notify('已请求停止。交付状态以回执为准。');await loadBoard();}
    };
}
