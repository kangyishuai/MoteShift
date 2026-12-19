// A local window request is distinct from a link, a receipt or a message.
let taskWindow=null;
const windowKinds={assistant:'桌面助手',terminal:'终端',editor:'编辑器'};
function forgetTaskWindow(){
    const c=taskWindow;
    taskWindow=null;
    if(!c)return;
    clearTimeout(c.timeout);
    if(c.owner)api('task_window_drop',{owner:c.owner}).catch(()=>{});
}
function currentTaskOnBoard(list,original){
    return !list?.sending&&list?.items.some(t=>['id','revision','provider','reference','state','title','project'].every(k=>t[k]===original[k]));
}
function currentWindowTask(c){
    const t=c.task;
    return taskWindow===c&&c.view===activeView&&c.context===contextVersion&&
        c.key.config===state.revision&&c.devices===inventoryVersion&&currentTaskOnBoard(board,t)&&
        page==='agents'&&dom.dialog.open&&document.hasFocus()&&!document.hidden&&
        !state.private&&!state.locked&&performance.now()<c.until;
}
function rejectWindowTask(c,message){
    if(taskWindow!==c)return;
    forgetTaskWindow();dismiss();notify(message||'任务或窗口已变化，请重新选择',true);
}
function taskWindowDeadline(c,remaining,start){
    if(!Number.isInteger(remaining)||remaining<=0||remaining>60000)return false;
    c.until=Math.min(c.until,start+remaining);
    if(!currentWindowTask(c))return false;
    clearTimeout(c.timeout);
    c.timeout=setTimeout(()=>rejectWindowTask(c,'窗口清单已过期，请重新打开'),Math.max(0,c.until-performance.now()));
    return true;
}
function taskAppLabel(choice){
    const kind=windowKinds[choice.kind];
    return kind===choice.app?kind:kind+' · '+choice.app;
}
function taskChoice(choice){
    return '<div class="panel inset"><b>'+h(taskAppLabel(choice))+'</b><p dir="auto" class="limit">'+h(choice.title)+'</p></div>';
}
async function offerTaskWindow(b){
    const t=taskAt(b);
    if(taskWindow||!state.monitored||!document.hasFocus()||!dom.dialog.open)return;
    const started=performance.now();
    const c={task:{...t},devices:inventoryVersion,view:activeView,context:contextVersion,
        key:{...taskKey(t),title:t.title,project:t.project,reference:t.reference,state:t.state,provider:t.provider,config:state.revision,confirmed:true},
        until:performance.now()+60000,stage:'consent'};
    taskWindow=c;
    confirmDialog('核对任务','<p role="status">正在核对本机任务登记，尚未读取窗口标题。</p>',null,null,false,'task-window');
    try{
        const ready=await api('task_window_begin',c.key);
        if(!currentWindowTask(c)){
            api('task_window_drop',{owner:ready.owner}).catch(()=>{});
            rejectWindowTask(c);return;
        }
        c.owner=ready.owner;
        if(!c.owner||!taskWindowDeadline(c,ready.remaining,started)){rejectWindowTask(c);return;}
    }catch(e){rejectWindowTask(c,e.message);return;}
    confirmDialog('定位已打开的窗口',identity(t)+
        '<p>只在本机核对可见窗口的应用名和标题。会列出对应助手及支持的终端、编辑器。标题可能包含文件名。</p>'+
        '<p class="small">不会读取聊天内容、启动程序、粘贴或发送。这份清单只用于本次选择，最多保留一分钟。'+
        (state.platform==='macos'?'需要已开启的辅助功能权限。':'不切换到管理员窗口。')+'</p>',
        '查看窗口',()=>listTaskWindows(c),false,'task-window');
}
async function listTaskWindows(c){
    if(c.stage!=='consent')return;
    if(!currentWindowTask(c)){rejectWindowTask(c);return;}
    c.stage='loading';
    const start=performance.now();
    confirmDialog('正在核对窗口','<p role="status">查找当前电脑已打开的普通窗口。</p>',null,null,false,'task-window');
    try{
        const data=await api('task_window_list',{...c.key,owner:c.owner,allowTitles:true});
        if(!currentWindowTask(c)){rejectWindowTask(c);return;}
        if(c.owner!==data.owner||!taskWindowDeadline(c,data.remaining,start)||!data.items?.length||
            data.items.some(w=>!w.id||!w.app||!w.title||!Object.hasOwn(windowKinds,w.kind))){
            rejectWindowTask(c,'没有可核对的窗口，请回原应用查看');return;
        }
        const normalize=s=>s.normalize('NFKC').trim().replace(/\s+/gu,' ').toLowerCase();
        const visible=w=>JSON.stringify([normalize(w.app),normalize(w.title)]);
        const counts=new Map();
        for(const row of data.items)counts.set(visible(row),1+(counts.get(visible(row))||0));
        c.items=data.items.filter(row=>counts.get(visible(row))===1);
        if(!c.items.length){rejectWindowTask(c,'没有能区分的窗口，请在原应用核对');return;}
        c.stage='choose';
        const choices=c.items.map((w,i)=>'<button class="row" data-action="chooseTaskWindow" data-index="'+i+'">'+
            tile(w.kind==='assistant'?'agents':w.kind==='editor'?'note':'windows','violet')+
            '<span class="body"><b>'+h(w.title)+'</b><small>'+h(taskAppLabel(w))+'</small></span>'+icon('right',16)+'</button>').join('');
        confirmDialog('选择本机窗口',identity(c.task)+'<p class="small">请选择原来的窗口。终端或编辑器里的标签和会话仍需你核对。</p>'+
            '<div id="taskWindowRows" class="listbox">'+choices+'</div>',null,null,false,'task-window');
    }catch(e){rejectWindowTask(c,e.message);}
}
async function chooseTaskWindow(b){
    const c=taskWindow;
    if(!c||!b.isConnected||c.stage!=='choose')return;
    const choice=c.items[Number(b.dataset.index)];
    if(!currentWindowTask(c)||!choice){rejectWindowTask(c);return;}
    c.stage='checking';c.items=[];
    const start=performance.now();
    confirmDialog('正在核对原窗口',taskChoice(choice),null,null,false,'task-window');
    try{
        const p=await api('task_window_review',{...c.key,owner:c.owner,choice});
        if(!currentWindowTask(c)||!taskWindowDeadline(c,p.remaining,start)||c.owner!==p.owner||!p.ticket||
            !['id','app','title','kind'].every(k=>p.choice?.[k]===choice[k])){rejectWindowTask(c);return;}
        c.stage='review';
        confirmDialog('只切换窗口',identity(c.task)+taskChoice(choice)+
            '<p>切换后请核对标签和会话编号。不会提交文字、答复、批准或中断任务。</p>'+
            '<label class="peer-check"><input type="checkbox" id="taskWindowCheck">已核对所选窗口</label>',
            '切换到所选窗口',async()=>{
                if(c.stage!=='review')return;
                if(!currentWindowTask(c)||!$('#taskWindowCheck')?.checked){rejectWindowTask(c);return;}
                c.stage='requested';
                try{
                    const result=await api('task_window_focus',{...c.key,owner:c.owner,choice,ticket:p.ticket,checked:true});
                    if(taskWindow!==c)return;
                    if(!result.requested){rejectWindowTask(c,'切换结果未知，请核对原窗口');return;}
                    clearTimeout(c.timeout);taskWindow=null;dismiss();notify('已请求切换，请核对实际会话');
                }catch(e){rejectWindowTask(c,e.message);}
            },false,'task-window');
        const accept=dom.dialog.querySelector('[data-action="accept"]');
        accept.disabled=true;
        $('#taskWindowCheck').addEventListener('change',e=>{accept.disabled=!e.target.checked;});
    }catch(e){rejectWindowTask(c,e.message);}
}
document.addEventListener('visibilitychange',()=>{if(document.hidden&&taskWindow)rejectWindowTask(taskWindow);});
