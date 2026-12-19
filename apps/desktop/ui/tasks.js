// Local bookmarks only. Private conversation lists never load on startup.
const taskStates={question:'待答复',approval:'待审批',running:'进行中',idle:'空闲',offline:'离线',unknown:'未标记'};
let board=null,boardVersion=0,taskPreview=null,probeTimer;
const taskKey=t=>({id:t.id,revision:t.revision});
const taskLabel=t=>[agentNames[t.provider],t.project||'本机',t.reference.slice(-8)].join(' · ');
function clearTasks(){
    clearTimeout(probeTimer);board=null;boardVersion++;
    taskPreview=null;
}
function abortTask(){
    taskPreview=null;
    if(board)for(const task of board.items)delete task.scope;
    api('task_abort').then(loadBoard).catch(()=>{});
}
async function loadBoard(){
    if(page!=='agents'||state.private||state.locked)return;
    const v=++boardVersion,view=activeView;
    const list=await api('task_list');
    if(v!==boardVersion||view!==activeView||state.private||state.locked)return;
    board=list;
    clearTimeout(probeTimer);
    if(list.items.some(t=>t.scope))probeTimer=setTimeout(()=>loadBoard().catch(report),60500);
    state.blocked=board.items.flatMap(t=>t.pending?[t.pending]:[]);
    render();
}
function taskRows(){
    if(state.private)return '<p class="small">隐私模式下隐藏任务。</p>';
    if(!board)return '<p class="small" role="status">正在读取本机登记…</p>';
    const waiting=board.items.filter(t=>['approval','question'].includes(t.state));
    const top=board.sending?'<div class="spread"><span class="small" role="status">正在等宿主回执，已交付的内容无法撤回。</span>'+btn('taskStop','请求停止','stop','danger')+'</div>':
        '<div class="spread"><h2>我的任务 · '+board.items.length+'</h2>'+
        '<div class="actions">'+(waiting.length?btn('taskFirst','最早待办','history'):'')+btn('taskNew','登记任务','plus','primary')+'</div></div>';
    if(!board.items.length)return top+'<p class="small">把常用会话放在这里。只保存你填的名称、编号和标记，不扫描聊天记录。</p>';
    const rows=board.items.map((t,i)=>{
        const hint=t.pending?(t.pending.queued?'已入队，未结束':'回执未知'):taskStates[t.state];
        return '<button type="button" class="row" data-action="taskShow" data-id="'+h(t.id)+'" data-index="'+i+'" '+(board.sending?'disabled':'')+'>'+
            tile(t.pending?'lock':t.state==='approval'?'warn':t.state==='question'?'agents':'note','violet')+
            '<span class="body"><b>'+h(t.title)+'</b><small>'+h(taskLabel(t))+'</small></span>'+
            badge(hint,t.pending||t.state==='approval'?'warn':'')+icon('right',16)+'</button>';
    }).join('');
    return top+'<p class="small">本机手动标记 · 待答复和待审批按等待时间排列</p><div class="task-list">'+rows+'</div>';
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
function taskAt(b){
    const task=board?.items[Number(b.dataset.index)];
    if(!task||state.locked||state.private||task.id!==b.dataset.id)throw Error('任务已变化，请重新选择');
    return task;
}
function identity(t){
    return '<div class="panel inset"><b>'+h(t.title)+'</b><p class="small">'+h(agentNames[t.provider]+' · '+(t.project||'本机'))+'</p><p class="small" dir="ltr">'+h(t.reference)+'</p></div>';
}
function showTask(i){
    const t=board?.items[i];
    if(!t||state.locked||state.private||board.sending)return;
    const attributes='data-index="'+i+'" data-id="'+h(t.id)+'"';
    const canLink=t.provider==='codex'&&state.platform==='macos';
    let body=identity(t)+field('本机标记',select('markState',taskStates,t.state));
    if(t.pending)body+='<p class="alert">操作 #'+h(t.pending.id)+(t.pending.queued?' 已入队，尚未确认结束。':' 回执未知。')+' 核对原操作后才能再次投递。</p>';
    else if(['approval','question'].includes(t.state))body+='<p class="small">请回原会话查看问题和权限。轻遥不会替你作答或批准。</p>';
    else if(t.canQueue&&board.queue){
        body+='<p class="small">'+(state.preferences.boundary!=='cloud'?'当前处理范围限制外发。可在语音草稿页更改。':
            state.draft.trim()?'当前草稿共 '+[...state.draft].length+' 字。加入队列前将单独核对。':'先到语音草稿页准备内容，再来这里核对。')+'</p>';
    }
    body+='<div class="actions">'+btn('taskOpen',canLink?'打开会话链接':'打开应用','arrow','',attributes+(installed[t.provider]?'':' disabled'))+
        (board.queue&&t.pending?btn('taskCheck','查原回执','refresh','',attributes):'')+
        (board.queue&&!t.pending&&t.canQueue&&state.draft.trim()&&state.preferences.boundary==='cloud'?btn(t.scope?'taskQueue':'taskProbe',t.scope?'核对草稿':'检查会话','note','',attributes):'')+
        (t.pending?'':btn('taskRemove','移除登记','trash','quiet',attributes))+'</div>';
    confirmDialog('任务详情',body,'更新标记',async()=>{
        await api('task_mark',{...taskKey(t),state:$('#markState').value});
        await loadBoard();notify('仅更新本机标记');
    });
}
async function prepareTask(b,action){
    const t=taskAt(b),view=activeView,version=boardVersion,send=action==='queue';
    let preview;
    try{preview=await api('task_prepare',{...taskKey(t),action,text:send?state.draft:''});}
    catch(error){dismiss();abortTask();throw error;}
    if(view!==activeView||version!==boardVersion||!dom.dialog.open||!b.isConnected||state.private||state.locked||
        preview.target.id!==t.id||preview.target.reference!==t.reference||(send&&preview.body!==state.draft)){
        abortTask();return;
    }
    taskPreview=preview.token;
    const warning=send?'<p class="limit" dir="auto">'+h(preview.body)+'</p><div class="alert">将交给本机 Codex 正在运行的会话。助手可能上云、计费并执行操作。入队后不能靠轻遥撤回。</div>':
        '<p>只向本机 Codex 请求这个会话最多 96 轮摘要和 256 项队列，用编号核对原消息。摘要仅在内存中核对，不进历史。</p>';
    confirmDialog(send?'确认加入队列':'核对原操作',identity(preview.target)+(send?'<p class="small">本机实例及会话指纹 · '+h(preview.scope)+'</p>':'')+warning+
        '<p class="small">本次确认 60 秒内有效，离开窗口须重新核对。</p>',send?'确认入队':'只读核对',async()=>{
            if(taskPreview!==preview.token)throw Error('已过期，请重新核对');
            const response=api('task_confirm',{token:preview.token,reference:t.reference,confirmed:true,action});
            taskPreview=null;
            dismiss();
            if(board){board.sending=true;render();}
            try{await response;}finally{await loadBoard();}
        },send);
    dom.dialog.querySelector('[data-action="dismiss"]')?.focus();
    setTimeout(()=>{
        if(taskPreview===preview.token){dismiss();abortTask();notify('确认已过期，请重新检查会话');}
    },60000);
}
function taskActions(){
    return {
        taskNew,taskShow:b=>{taskAt(b);showTask(Number(b.dataset.index));},taskFirst:()=>showTask(0),
        taskOpen:async b=>{
            const t=taskAt(b);
            const result=await api('task_open',taskKey(t));dismiss();
            notify(result.linked?'已请求打开链接，请核对实际会话':'已请求打开应用，请在里面选择会话');
        },
        taskRemove:b=>{
            const t=taskAt(b);
            confirmDialog('从轻遥移除',identity(t)+'<p>只移除本机登记，助手里的会话不会改变。</p>','移除登记',async()=>{
                await api('task_remove',taskKey(t));await loadBoard();
            },true);
        },
        taskProbe:b=>{
            const t=taskAt(b);
            confirmDialog('检查会话',identity(t)+'<p>连接本机 Codex，确认会话正在运行且没有待处理请求。仅查询状态，不读取历史轮次，不提交草稿。</p>','检查会话',async()=>{
                await api('task_probe',{...taskKey(t),confirmed:true});await loadBoard();
            });
        },
        taskQueue:b=>prepareTask(b,'queue'),taskCheck:b=>prepareTask(b,'check'),
        taskStop:async()=>{await api('task_abort');notify('已请求停止。交付状态以回执为准。');await loadBoard();}
    };
}
