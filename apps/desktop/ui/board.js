// Paired summaries have their own read-only actions. No title, hint or display
// position is a session identity. The store orders manual waits by (since, id).
const taskGroups={all:'全部',question:'待答复',approval:'待审批',review:'待核对',running:'进行中',other:'其他'};
const noTaskFilter=()=>({group:'all',machine:'',provider:'',project:'',search:'',expanded:false});
let taskFilter=noTaskFilter(),taskClock,boardCovered=false;
const taskGroup=t=>t.pending||t.remote&&t.state==='review'?'review':['question','approval','running'].includes(t.state)?t.state:'other';
function orderedTasks(items,other,now){
    const entries=items.map((task,index)=>({task,index}));
    if(!other.length)return entries;
    entries.push(...other.map((task,index)=>({task,index})));
    const rank=t=>{
        if(!['question','approval'].includes(taskGroup(t)))return -2;
        if(t.remote)return t.minutes??-1;
        return !Number.isSafeInteger(t.since)||t.since<=0||t.since>now?-1:Math.floor((now-t.since)/60);
    };
    // Use whole minutes reported by each side, without comparing clocks.
    // Stable ties retain local order first, then the approved remote order.
    return entries.sort((a,b)=>rank(b.task)-rank(a.task));
}
function taskSubset(items,f,other=[]){
    const key=f.search.trim().toLowerCase();
    const counts=Object.fromEntries(Object.keys(taskGroups).map(k=>[k,0]));
    const results=[],running=[];
    let first=null;
    orderedTasks(items,other,taskLink?.compareAt??Math.floor(Date.now()/1000)).forEach(({task,index})=>{
        if(f.machine&&f.machine!==(task.remote?'peer':'local'))return;
        if((f.provider&&task.provider!==f.provider)||(f.project&&f.project!=='#'+task.project))return;
        if(key&&![task.title,task.reference,task.project].some(s=>s.toLowerCase().includes(key)))return;
        const group=taskGroup(task);
        counts.all++;counts[group]++;
        if(f.group!=='all'&&f.group!==group)return;
        const entry={task,index};
        if(group==='running'&&f.group==='all')running.push(entry);
        else results.push(entry);
        if(!first&&(group==='question'||group==='approval'))first=entry;
    });
    return {counts,results,running,first};
}
function waitTime(since,now=Math.floor(Date.now()/1000)){
    if(!Number.isSafeInteger(since)||since<=0||since>now)return '标记时间待核对';
    const mins=Math.floor((now-since)/60);
    if(mins===0)return '刚标记';
    if(mins<60)return '已标记 '+mins+' 分钟';
    const hours=Math.floor(mins/60);
    if(hours<24)return '已标记 '+hours+' 小时'+(mins%60?' '+mins%60+' 分钟':'');
    return '已标记 '+Math.floor(hours/24)+' 天'+(hours%24?' '+hours%24+' 小时':'');
}
function tickTaskClock(){
    clearTimeout(taskClock);
    if(document.hidden||page!=='agents'||boardCovered||state.private||state.locked)return;
    const stamps=$$('[data-wait-since]');
    for(const label of stamps)label.textContent=waitTime(Number(label.dataset.waitSince));
    if(stamps.length)taskClock=setTimeout(tickTaskClock,60000);
}
function resetTaskView(){
    clearTimeout(taskClock);taskFilter=noTaskFilter();boardCovered=false;
}
function coverTaskView(){
    if(page!=='agents')return;
    if(appOpening)invalidateOpening(appOpening);
    resetTaskView();boardCovered=true;
    if($('#taskArea'))$('#taskArea').innerHTML=taskRows();
}
function revealTaskView(){
    if(!boardCovered||page!=='agents'||document.hidden||!document.hasFocus())return;
    boardCovered=false;
    apps().catch(report);paintTasks();remindOpening();
}
window.addEventListener('focus',revealTaskView);
document.addEventListener('visibilitychange',()=>document.hidden?coverTaskView():revealTaskView());
function receiptTag(t){
    return t.pending?String(t.pending.id)+'/'+(t.pending.queued?'queued':'unknown'):'';
}
function taskAttributes({task:t,index}){
    return 'data-id="'+h(t.id)+'" data-index="'+index+'" data-revision="'+t.revision+'" data-receipt="'+h(receiptTag(t))+'"';
}
function earliestTask(first){
    if(!first)return '';
    return first.task.remote?btn('rosterFirst','最早待办 · 对方','peer','',remoteAttributes(first.task)):
        btn('taskFirst',peerTasks().length?'最早待办 · 本机':'最早待办','history','',taskAttributes(first));
}
function taskHeader(first){
    const stop=board.items.some(t=>t.watching)?btn('taskWatchEnd','停止全部接收','stop','chip','id="stopHints"'):'';
    const top=board.sending?'<span class="small" role="status">正在核对助手。停止不会中断助手正在执行的任务。</span>':'<h2>'+(peerTasks().length?'本机 '+board.items.length+' · 对方 '+peerTasks().length:'本机任务 · '+board.items.length)+'</h2>';
    const actions=board.sending?btn('taskStop','停止等待','stop','danger'):
        earliestTask(first)+(peerTasks().length?'':btn('taskNew','登记任务','plus','primary'));
    return top+'<div class="actions">'+stop+actions+'</div>';
}
function taskProjects(){
    const labels=new Set([...board.items,...peerTasks()].map(t=>t.project));
    const options=['<option value="">全部项目</option>'];
    const selected=taskFilter.project;
    // Keep a vanished filter empty instead of silently widening it.
    if(selected&&!labels.has(selected.slice(1)))options.push('<option value="'+h(selected)+'" selected disabled>原项目已移除</option>');
    for(const label of labels){
        const code='#'+label;
        options.push('<option value="'+h(code)+'"'+(selected===code?' selected':'')+'>'+
            (label?markedText(label,true):'（未填项目）')+'</option>');
    }
    return options.join('');
}
function taskFilters(){
    const controls='<div class="task-filters">'+
        input('taskSearch',taskFilter.search,'搜索名称、项目或编号','aria-label="搜索任务名称、项目或编号" maxlength="144" autocomplete="off" spellcheck="false"')+
        (peerTasks().length?select('taskMachine',{'':'两台电脑',local:hostName(),peer:'对方 · '+peerName()},taskFilter.machine,'aria-label="按电脑筛选"'):'')+
        select('taskProvider',{'':'全部助手',...agentNames},taskFilter.provider,'aria-label="按助手筛选"')+
        '<select id="taskProjectFilter" aria-label="按项目筛选">'+taskProjects()+'</select>'+
        btn('taskReset','清空筛选','','quiet')+'</div>';
    return controls+'<div class="pillbar" role="group" aria-label="按待办类型筛选">'+
        Object.keys(taskGroups).map(group=>btn('taskGroup',taskGroups[group],'','','data-group="'+group+'"')).join('')+'</div>';
}
function taskLabels(items){
    const code=t=>t.provider+'/'+t.reference.slice(-8),seen=new Set(),conflicts=new Set();
    for(const t of items){
        const key=code(t);
        if(seen.has(key))conflicts.add(key);
        seen.add(key);
    }
    return t=>taskLabel(t,conflicts.has(code(t))?t.reference:t.reference.slice(-8));
}
function taskLabel(t,ref){
    return [h(hostName()),h(agentNames[t.provider]),'<bdi>'+markedText(t.project||'未填项目')+'</bdi>','<bdi dir="ltr">'+h(ref)+'</bdi>'].join(' · ');
}
function refreshProjectChoices(){
    const field=$('#taskProjectFilter'),current=field.value;
    const labels=new Set([...board.items,...peerTasks()].map(t=>'#'+t.project));
    const hasMissing=taskFilter.project&&!labels.has(taskFilter.project);
    if(!hasMissing&&field.options.length===labels.size+1&&[...field.options].slice(1).every(o=>labels.has(o.value)&&!o.disabled))return;
    const picking=selectorEdit?.el===field;
    if(picking&&current&&!labels.has(current)){
        endPicker();cancelGestures();notify('候选项目已移除，已取消这次选择',true);
    }
    field.innerHTML=taskProjects();
    if(selectorEdit?.el===field)field.value=current;
}
function taskRow({task:t,index},labels){
    if(t.remote)return remoteTaskRow(t);
    const kind=taskGroup(t),approval=kind==='approval',question=kind==='question';
    const hint=t.pending?(t.pending.queued?'已入队，未结束':'回执未知'):((t.runtime||t.turn||t.claude||t.dsh||t.permissions||t.watching)?'手动 · ':'')+taskStates[t.state];
    const wait=question||approval?'<small data-wait-since="'+h(t.since)+'">'+waitTime(t.since)+'</small>':'';
    const model=t.catalog?'<small class="activity" data-model="'+h(t.id)+'">已选 · '+h(modelLabel(t.catalog.models.selected))+'</small>':'';
    return '<button type="button" class="row" data-action="taskShow" '+taskAttributes({task:t,index})+(board.sending?' disabled':'')+'>'+
        tile(t.pending?'lock':approval?'warn':question?'agents':'note',approval||t.pending?'orange':'violet')+
        '<span class="body"><b><bdi>'+markedText(t.title)+'</bdi></b><small>'+labels(t)+'</small>'+model+runtimeLine(t)+turnView(t)+claudeLine(t)+dshLine(t)+permissionCount(t)+questionRow(t)+activityLine(t)+'</span>'+
        '<span class="task-tag">'+badge(hint,t.pending||approval?'warn':question?'good':'')+wait+'</span>'+icon('right',16)+'</button>';
}
function taskRows(){
    if(state.private||state.locked)return '<p class="small">已隐藏本机任务。</p>';
    if(!board)return '<p class="small" role="status">正在读取本机登记…</p>';
    const head='<div id="taskHead" class="spread">'+taskHeader(null)+'</div>';
    if(boardCovered)return head+'<p class="small">已隐藏任务，回到窗口继续。</p>';
    if(!board.items.length&&!peerTasks().length)return head+'<p class="small">把常用会话放在这里。只保存你填的名称、编号和标记，不扫描聊天记录。</p>';
    return head+taskFilters()+'<p id="taskCount" class="small" role="status"></p><div class="task-list" role="group" aria-label="任务列表"></div>';
}
function paintTasks(refresh=false){
    const area=$('#taskArea');
    if(!area||page!=='agents')return;
    if(!$('#taskSearch')||!board||!board.items.length&&!peerTasks().length||Boolean($('#taskMachine'))!==Boolean(peerTasks().length)||state.locked||state.private||boardCovered){
        area.innerHTML=taskRows();
        if(!$('#taskSearch'))return;
    }else if(refresh)refreshProjectChoices();
    const rows=$('.task-list'),focus=document.activeElement,scroll=refresh||focus?.dataset.action==='taskFold'?rows.scrollTop:0;
    const {counts,results,running,first}=taskSubset(board.items,taskFilter,peerTasks());
    const count=results.length+running.length;
    $('#taskHead').innerHTML=taskHeader(first);
    for(const b of $$('#taskArea [data-group]')){
        const k=b.dataset.group;
        b.textContent=taskGroups[k]+' '+counts[k];
        b.setAttribute('aria-pressed',String(taskFilter.group===k));
    }
    const unseen=[...board.items,...peerTasks()].filter(t=>taskGroup(t)==='review').length-results.filter(e=>taskGroup(e.task)==='review').length;
    $('#taskCount').textContent='匹配 '+count+' 项'+(unseen?' · 筛选外还有 '+unseen+' 项待核对':'')+(peerTasks().length?'。等待时长按各自标记估算。同一分钟内本机在前。':'。按本机标记时间排序，状态提示不改变顺序。');
    const labels=taskLabels(board.items),row=item=>taskRow(item,labels);
    let body=results.map(row).join('');
    if(running.length){
        const expanded=taskFilter.expanded||!results.length;
        if(results.length)body+=btn('taskFold',(expanded?'收起':'展开')+'进行中的 '+running.length+' 项',expanded?'up':'right','quiet','aria-expanded="'+expanded+'"');
        if(expanded)body+=running.map(row).join('');
    }
    rows.innerHTML=body||'<p class="tip">没有匹配的任务。可以换个条件，或点「清空筛选」。</p>';
    rows.scrollTop=scroll;
    if(!dom.dialog.open&&focus?.matches('[data-action=taskShow],[data-action=taskFirst],[data-action=rosterFirst],[data-action=rosterTask],[data-action=taskFold]')){
        const match=$$('#taskArea [data-action]').find(b=>b.dataset.action===focus.dataset.action&&
            b.dataset.id===focus.dataset.id&&b.dataset.revision===focus.dataset.revision&&b.dataset.receipt===focus.dataset.receipt);
        const next=match&&!match.disabled?match:$('#taskArea [aria-pressed=true]');
        next?.focus({preventScroll:true});next?.scrollIntoView({block:'nearest'});
    }
    tickTaskClock();
}
function filterTasks(){
    if(!$('#taskSearch')||page!=='agents'||state.private||state.locked||boardCovered)return;
    cancelGestures();
    Object.assign(taskFilter,{machine:$('#taskMachine')?.value||'',provider:$('#taskProvider').value,project:$('#taskProjectFilter').value,search:$('#taskSearch').value,expanded:false});
    paintTasks();
}
document.addEventListener('input',e=>{if(e.target.id==='taskSearch'&&!e.isComposing)filterTasks();});
document.addEventListener('compositionend',e=>{if(e.target.id==='taskSearch')filterTasks();});
document.addEventListener('change',e=>{if(['taskMachine','taskProvider','taskProjectFilter'].includes(e.target.id))filterTasks();});
function openTaskRow(b){
    if(!b.isConnected||b.disabled||!b.closest('#taskArea')||page!=='agents'||boardCovered||dom.dialog.open)return;
    const task=taskAt(b);
    const {results,running,first}=taskSubset(board.items,taskFilter,peerTasks());
    if(b.dataset.action==='taskFirst'?task!==first?.task:
        !results.some(e=>e.task===task)&&!((taskFilter.expanded||!results.length)&&running.some(e=>e.task===task)))return;
    showTask(Number(b.dataset.index));
}
function boardActions(){
    return {
        taskShow:openTaskRow,taskFirst:openTaskRow,
        taskGroup:b=>{
            if(!b.isConnected||!Object.hasOwn(taskGroups,b.dataset.group))return;
            taskFilter.group=b.dataset.group;taskFilter.expanded=false;cancelGestures();paintTasks();
        },
        taskFold:b=>{if(b.isConnected){taskFilter.expanded=!taskFilter.expanded;cancelGestures();paintTasks();}},
        taskReset:b=>{
            if(!b.isConnected)return;
            taskFilter=noTaskFilter();
            if($('#taskMachine'))$('#taskMachine').value='';
            $('#taskSearch').value=$('#taskProvider').value=$('#taskProjectFilter').value='';
            filterTasks();
        }
    };
}
