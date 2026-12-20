// Opening an installed application is distinct from switching a window.
// The platform keeps the installation path and stamp. The view sees a file
// name, the original bookmark and the one use offered for this action.
let appOpening=null,appOutcome='',appRead=0,appUncertain=false,appReminder=false;
const launchRows=new WeakMap();
const openNames=()=>({...agentNames,claude:'Claude'});
function newOpenOwner(){
    const id=crypto.getRandomValues(new Uint8Array(16));
    return 'open-'+Array.from(id,v=>v.toString(16).padStart(2,'0')).join('');
}
const openingHere=()=>state&&page==='agents'&&!state.private&&!state.locked&&!locking&&
    !boardCovered&&document.hasFocus()&&!document.hidden;
function bookmarkForOpen(t){
    return {id:t.id,revision:t.revision,title:t.title,project:t.project,reference:t.reference,state:t.state,
        pinned:!!t.pinned,pending:t.pending?{id:t.pending.id,queued:t.pending.queued}:null};
}
function openChoice(app,t=null){
    return {app,link:!!t&&app==='codex'&&state.platform==='macos'&&!t.pinned,task:t?bookmarkForOpen(t):null};
}
function sameOpening(a,b){
    if(a===b)return true;
    if(!a||!b||typeof a!=='object'||typeof b!=='object'||Array.isArray(a)||Array.isArray(b))return false;
    const keys=Object.keys(a);
    return keys.length===Object.keys(b).length&&keys.every(k=>Object.hasOwn(b,k)&&sameOpening(a[k],b[k]));
}
function bindLaunchRows(){
    const names=Object.keys(agentNames),buttons=$$('#agentLaunchers [data-action=launch]');
    if(names.length!==buttons.length)return;
    buttons.forEach((b,i)=>{
        if(b.dataset.key===names[i])launchRows.set(b,{choice:openChoice(names[i]),body:b.innerHTML});
    });
}
function bindTaskOpen(t){
    const b=$('dialog [data-action=taskOpen]'),item=$('#openIdentity');
    if(b&&item)launchRows.set(b,{choice:openChoice(t.provider,t),body:b.innerHTML,item,shown:item.innerHTML});
}
function openingMatches(c,list=board){
    if(!c.choice.task)return true;
    const t=list?.items.find(t=>t.id===c.choice.task.id);
    return !!t&&!list.sending&&t.provider===c.choice.app&&sameOpening(openChoice(t.provider,t),c.choice);
}
function liveOpening(c){
    return appOpening===c&&openingHere()&&c.view===activeView&&c.context===contextVersion&&c.devices===inventoryVersion&&
        c.config===state.revision&&c.editorView===state.editorView&&performance.now()<c.until&&
        dom.dialog.open&&!!$('#openApplication')&&installed[c.choice.app]===true&&openingMatches(c);
}
function remindOpening(){
    if(!appReminder||!openingHere()||dom.dialog.open)return;
    appReminder=false;notify(appOutcome,true);
}
function showOpenOutcome(text,uncertain=false){
    appOutcome=text;appUncertain=uncertain;appReminder=uncertain;
    const node=$('#openOutcome');
    if(node){node.textContent=text;node.className=uncertain?'alert':'tip';node.hidden=!text;}
    if(uncertain)queueMicrotask(remindOpening);
}
function dropOpening(owner){
    if(typeof owner==='string'&&/^open-[0-9a-f]{32}$/.test(owner))api('task_open_drop',{owner}).catch(()=>{});
}
function cancelOpening(){
    const c=appOpening;
    if(!c)return;
    appOpening=null;clearTimeout(c.timer);dropOpening(c.owner);
    if(c.sent)showOpenOutcome('上次请求打开 '+openNames()[c.choice.app]+(c.choice.link?' 会话链接':'')+'，结果未确认。请先核对，不会自动重试。',true);
}
function invalidateOpening(c,message){
    if(appOpening!==c)return;
    const own=dom.dialog.open&&$('#openApplication');
    cancelOpening();
    if(own)dismiss();
    if(openingHere())notify(message||'应用、任务或许可已变化，请重新选择',true);
}
async function openAssistant(b){
    if(appOpening||!b.isConnected||b.disabled||!openingHere())return;
    const saved=launchRows.get(b),choice=saved?.choice;
    if(!choice||saved.body!==b.innerHTML||installed[choice.app]!==true)throw Error('请重新读取应用列表');
    if(choice.task){
        const task=taskAt(b);
        if(!dom.dialog.open||saved.item!==$('#openIdentity')||saved.item.innerHTML!==saved.shown||
            !sameOpening(openChoice(task.provider,task),choice))throw Error('请重新选择原任务');
    }else if(dom.dialog.open||!b.closest('#agentLaunchers')||b.dataset.key!==choice.app)return;
    if(!appUncertain)showOpenOutcome('');
    const start=performance.now();
    const c={choice,owner:newOpenOwner(),view:activeView,context:contextVersion,devices:inventoryVersion,config:state.revision,
        editorView:state.editorView,until:start+30000};
    const base={choice,editorView:c.editorView,config:c.config};
    appOpening=c;
    confirmDialog('核对本机应用','<p id="openApplication" role="status">正在检查安装位置和私密清单，尚未请求打开。</p>',null,null,false,'open-app');
    try{
        const result=await api('task_open_prepare',{...base,owner:c.owner,review:true});
        if(appOpening!==c)return;
        const proof=result?.proof,file=proof?.program,approval=proof?.approval;
        if(!liveOpening(c)||result?.owner!==c.owner||!windowToken(approval)||!Number.isInteger(result.remaining)||
            result.remaining<=0||result.remaining>30000||typeof file!=='string'||!file.trim()||
            windowMarks.test(file)||/[\\/]/.test(file)||!file.toLowerCase().endsWith(state.platform==='macos'?'.app':'.exe')||
            !sameOpening(proof,{...base,program:file,approval})){invalidateOpening(c);return;}
        c.until=start+result.remaining;
        if(!liveOpening(c)){invalidateOpening(c);return;}
        const app=openNames()[choice.app],label=choice.link?'打开会话链接':'只打开应用';
        const scope=choice.link?'轻遥只把上面的会话编号交给本机 Codex。打开后请核对会话。':
            (choice.task?.pinned?'这项任务已绑定一个实例，无法确认默认应用使用该实例。':'')+
            '不传会话编号，由应用决定显示的页面。';
        const task=choice.task;
        const mark=task?'<p class="small">本机标记 · '+h(taskStates[task.state]||'未标记')+
            '。这次只定位，不改变标记。</p>':'';
        const pending=task?.pending?'<p class="alert">操作 #'+h(task.pending.id)+
            (task.pending.queued?' 已入队，尚未确认结束。':' 的结果仍未知。')+'打开后仍需核对原操作。</p>':'';
        const body='<div id="openApplication" class="stack">'+(task?identity({...task,provider:choice.app}):'')+mark+pending+
            '<section class="panel inset"><b>'+h(app)+'</b><p class="small">本机程序 · <bdi>'+h(file)+'</bdi></p></section>'+
            '<p>'+scope+'</p><p class="small">应用可能按自身设置联网或恢复上次页面。轻遥不发送草稿，不回答、批准或中断任务。30 秒内仅可使用一次。</p></div>';
        confirmDialog(label,body,label,async()=>{
            if(c.sent)return;
            if(!liveOpening(c)||$('#openApplication').innerHTML!==c.shown){invalidateOpening(c);return;}
            c.sent=true;
            let response;
            try{response=await api('task_open_confirm',{...base,owner:c.owner,proof,confirmed:true});}catch{}
            if(c!==appOpening)return;
            if(!liveOpening(c)||$('#openApplication').innerHTML!==c.shown||response?.owner!==c.owner||response.requested!==true||response.linked!==choice.link){
                invalidateOpening(c,'未确认打开结果，请先核对目标应用。不会自动重试。');return;
            }
            clearTimeout(c.timer);appOpening=null;
            const note=choice.link?'已请求打开链接，请在 Codex 核对实际会话。':'已请求打开 '+app+'，请在应用内选择会话。';
            showOpenOutcome(note);dismiss();notify(note);
        },false,'open-app');
        c.shown=$('#openApplication').innerHTML;
        c.timer=setTimeout(()=>invalidateOpening(c,c.sent?'打开结果未确认，请核对实际应用。':'已过期，请重新选择应用。'),Math.max(0,c.until-performance.now()));
    }catch(e){invalidateOpening(c,e.message||'未能核对应用。');}
}
document.addEventListener('visibilitychange',()=>{if(document.hidden&&appOpening)invalidateOpening(appOpening);});
