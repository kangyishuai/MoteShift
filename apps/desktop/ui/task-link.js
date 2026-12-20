// A temporary paired task list never becomes an assistant target. The only
// optional return action is one mark on the original, still-open connection.
let taskLink=null,taskLinkTimer,endingLink=null;
const remoteState=key=>key==='review'?'待核对':taskStates[key];
function linkCurrent(c){
    return c&&taskLink===c&&c.ctx===contextVersion&&c.rev===state.revision&&state.monitored&&
        peerReady()&&document.hasFocus()&&!document.hidden&&performance.now()<c.until&&
        (page==='peer'||page==='agents'&&['view','marking'].includes(c.mode));
}
function closeTaskLink(){
    clearTimeout(taskLinkTimer);
    if(!taskLink)return;
    taskLink=null;
    if(peers.roster)peers={...peers,roster:null,remaining:null,status:'本轮待办已隐藏'};
    if($('#rosterSheet')){if(dom.dialog.open)dismiss();$('#rosterSheet')?.replaceChildren();}
    if(page==='agents'){
        resetTaskView();
        if($('#taskArea')){$('#taskArea').innerHTML=taskRows();paintTasks();}
    }
}
function stopTaskLink(){
    if(!taskLink)return endingLink;
    const uncertain=taskLink.mode==='marking';
    closeTaskLink();
    if(page==='peer')render();
    if(page==='agents'){$('#peerBanner')?.remove();renderRail();}
    const job=peerApi('stop').then(result=>{
        if(!taskLink&&endingLink===job){
            peerState(result);
            if(uncertain&&page!=='peer')notify(result.status||'标注结果未知，请核对',true);
        }
    }).catch(()=>notify('未确认停止，请锁定轻遥并在另一端核对',true))
      .finally(()=>{if(endingLink===job)endingLink=null;});
    endingLink=job;
    return job;
}
function armTaskLink(c,until){
    if(c!==taskLink)return;
    clearTimeout(taskLinkTimer);
    c.until=until;
    taskLinkTimer=setTimeout(()=>{if(c===taskLink){stopTaskLink();notify('临时待办已到期');}},Math.max(0,until-performance.now()));
}
function routeMatches(c,route){
    return c.route.local===route?.local&&c.route.remote===route.remote&&c.route.name===route.name&&
        c.route.fingerprint===route.fingerprint;
}
function acceptTaskLink(info){
    const v=info.roster,c=taskLink;
    if(!v){
        if(c&&(!c.id||info.endedRoster!==c.id))return false;
        if(c?.id&&c.mode!=='local'){
            const note=c.mode==='marking'||page==='agents';
            closeTaskLink();
            if(note&&info.status)notify(info.status);
        }
        return true;
    }
    if(!c||v.id!==c.id||!linkCurrent(c)||!routeMatches(c,{local:info.local,remote:info.remote,name:info.other?.name,fingerprint:info.other?.print}))return false;
    if(!Number.isSafeInteger(v.remaining)||v.remaining<1||v.remaining>120000){stopTaskLink();return false;}
    const previous=c.mode;
    const allowed={offer:['offer','shared','noted'],shared:['shared','noted'],noted:['noted'],
        reading:['reading','view'],view:['view','marking'],marking:['marking']};
    if(!allowed[previous]?.includes(v.mode))return false;
    c.mode=v.mode;
    const until=performance.now()+v.remaining;
    const firstLocalHint=v.mode==='noted'&&previous!=='noted';
    const cap=firstLocalHint?Math.min(c.limit,performance.now()+45000):c.until;
    armTaskLink(c,Math.min(cap,until));
    if(v.mode==='view'&&previous!=='view'){c.items=remoteRows(c,v.body);c.compareAt=Math.floor(Date.now()/1000);}
    if(v.mode!=='view')c.items=[];
    return true;
}
function taskLinkCloseDialog(){
    if(!taskLink?.modal||dom.dialog.open)return;
    if(taskLink.modal==='detail'){taskLink.modal=false;return;}
    stopTaskLink();
}
function leaveTaskLink(next){
    if(taskLink&&(taskLink.modal||next!=='peer'&&!(next==='agents'&&taskLink.mode==='view')))stopTaskLink();
}
document.addEventListener('visibilitychange',()=>{if(document.hidden)stopTaskLink();});
function sharedWait(minutes){
    if(!Number.isInteger(minutes)||minutes<0)return '标记时间待核对';
    if(minutes===43200)return '已标记至少 30 天';
    return minutes===0?'刚标记':minutes<60?'已标记约 '+minutes+' 分钟':minutes<1440?'已标记约 '+Math.floor(minutes/60)+' 小时':'已标记约 '+Math.floor(minutes/1440)+' 天';
}
function rosterDescription(row){
    const wait=['question','approval'].includes(row.state)?' · '+sharedWait(row.minutes):'';
    return '<div class="roster-description"><strong><bdi>'+h(row.label)+'</bdi></strong><small>'+
        h([agentNames[row.provider],row.project||'未填项目',remoteState(row.state)].join(' · ')+wait)+'</small></div>';
}
function rosterPanel(v){
    if(v.mode==='reading'||v.mode==='marking')return empty('refresh',v.mode==='reading'?'正在核对摘要':'等待标注结果','可以随时停止。已传出的内容无法收回。');
    if(v.mode==='review')return empty('agents','请核对本次用途','还没有共享任何任务。');
    if(v.mode==='noted'){
        return '<section class="panel stack"><h2>对方标出了这一项</h2>'+rosterDescription(v.body)+
            '<p>只在本机查看完整登记。没有打开助手或改变任务。</p>'+
            '<div class="actions">'+btn('rosterLocal','查看本机登记','agents','primary')+'</div></section>';
    }
    const viewing=v.mode==='view';
    const head=viewing?'来自 '+peerName()+' 的临时待办':v.mode==='shared'?'本次已分享的待办':'等待对方查看';
    return '<section class="panel stack"><div class="spread"><h2>'+h(head)+'</h2>'+badge('仍控制本机','good')+'</div>'+
        '<p class="small">仅本次短名、助手和标记摘要，最多查看一分钟。'+(v.body.mark?(viewing?'可在对方轻遥标出一项。':'允许对方标出一项。'):'只能查看。')+'</p>'+
        v.body.rows.map(rosterDescription).join('')+
        (viewing?'<div class="actions">'+btn('rosterBoard','合并查看待办','agents','primary')+'</div>':'')+
        '<small>停止、失焦或到期后清空本次列表。对方已看到的内容无法收回。</small></section>';
}
function rosterDialog(c,title,body,label,run){
    c.modal=true;
    confirmDialog(title,'<div id="rosterSheet" class="stack">'+body+'</div>',label,async()=>{
        if(!linkCurrent(c)||!dom.dialog.open||!$('#rosterSheet'))throw Error('已过期，请重新操作');
        return run();
    });
    dom.dialog.querySelector('[data-action=dismiss]')?.focus();
}
// Read the original controls for each local registration. No index from
// the page may redirect a confirmed alias to another registration.
function rosterInputs(root,items){
    const rows=[...root.querySelectorAll('.roster-option')].map((box,i)=>{
        const check=box.querySelector('[data-share-row]'),caption=box.querySelector('label span');
        return {box,check,caption,shown:caption.innerHTML,source:JSON.stringify(items[i]),
            label:box.querySelector('#rosterLabel'+i),project:box.querySelector('#rosterProject'+i)};
    });
    return ()=>{
        const boxes=root.querySelectorAll('.roster-option'),picks=[];
        if(!root.isConnected||rows.length!==items.length||rows.length!==boxes.length||
            root.querySelectorAll('[data-share-row]').length!==rows.length)throw Error('本机待办已变化，请重新选择');
        rows.forEach(({box,check,caption,shown,source,label,project},i)=>{
            if(boxes[i]!==box||check!==box.querySelector('[data-share-row]')||check.dataset.shareRow!==String(i)||
                caption!==box.querySelector('label span')||caption.innerHTML!==shown||source!==JSON.stringify(items[i])||
                label!==box.querySelector('#rosterLabel'+i)||project!==box.querySelector('#rosterProject'+i)||
                !label||!project||check.checked&&(check.disabled||box.hidden||box.querySelector('.cols')?.hidden!==false))
                throw Error('本机待办已变化，请重新选择');
            if(check.checked)picks.push({key:items[i].key,label:label.value.trim(),project:project.value.trim()});
        });
        return picks;
    };
}
function rosterLabels(c,items){
    if(!items.length){stopTaskLink();notify('请先到助手页登记本机任务');return;}
    const list=items.map((v,i)=>'<div class="roster-option">'+
        '<label class="peer-check"><input type="checkbox" data-share-row="'+i+'"><span><bdi>'+markedText(v.title)+'</bdi>'+
        '<small>'+h(agentNames[v.provider])+' · <bdi>'+markedText(v.project||'未填项目')+'</bdi> · '+h(remoteState(v.state))+'</small>'+
        '<small dir="ltr">'+h(v.reference)+'</small></span></label>'+
        '<div class="cols" hidden>'+field('发给对方的短名',input('rosterLabel'+i,'','必填','maxlength="24" autocomplete="off" spellcheck="false"'))+
        field('对外项目名',input('rosterProject'+i,'','选填','maxlength="24" autocomplete="off" spellcheck="false"'))+'</div></div>').join('');
    const body='<p>仅你能看到原登记。勾选 1 至 8 项，为每项填写不含私密内容的短名。下一步再核对。</p>'+
        input('rosterFind','','查找本机登记','aria-label="筛选本机登记" maxlength="144" autocomplete="off" spellcheck="false"')+
        '<div id="rosterOptions">'+list+'</div><p class="small" role="status" id="rosterCount"></p>'+
        peerGrant('rosterMayMark','允许对方在这台轻遥标出其中一项。由我决定是否查看，不会打开助手。');
    rosterDialog(c,'选择本机任务',body,'预览分享内容',async()=>{
        const picks=read();
        if(!picks.length||picks.length>8)throw Error('请选择 1 至 8 项');
        const names=new Set();
        for(const pick of picks){
            const name=shareLabel(pick.label,72);
            if(!name||pick.project&&!shareLabel(pick.project,72)||names.has(name))
                throw Error('请给每项填写不同的短名。限 24 字，仅用文字、数字、空格、中点、括号、横线和下划线');
            names.add(name);
        }
        if($('#rosterMayMark')!==grant||grant.parentElement.textContent!==permission)throw Error('请重新核对标注权限');
        const mark=grant.checked;
        const result=await peerApi('roster_preview',{id:c.id,items:picks,mark}).catch(e=>{stopIfCurrent(c);throw e;});
        if(!linkCurrent(c)||!dom.dialog.open||!$('#rosterOptions'))return;
        let current;
        try{current=read();}catch{stopIfCurrent(c);throw Error('本机待办已变化，请重新选择');}
        const summary=result.summary;
        if(grant!==$('#rosterMayMark')||grant.parentElement.textContent!==permission||mark!==grant.checked||
            JSON.stringify(current)!==JSON.stringify(picks)||summary?.mark!==mark||picks.length!==summary.rows?.length||picks.some((p,i)=>{
            const original=items.find(t=>t.key===p.key),next=summary.rows[i];
            return next?.label!==p.label||next.project!==p.project||next.provider!==original.provider||next.state!==original.state;
        })){stopIfCurrent(c);throw Error('分享内容已变化，请重新选择');}
        rosterApproval(c,result);
    });
    const read=rosterInputs($('#rosterOptions'),items),grant=$('#rosterMayMark'),permission=grant.parentElement.textContent;
    const count=()=>{
        const total=$$('[data-share-row]:checked').length;
        $('#rosterCount').textContent='已选择 '+total+' / 8 项，选中的项目始终可见';
        const q=$('#rosterFind').value.trim().toLowerCase();
        for(const check of $$('[data-share-row]')){
            check.disabled=!check.checked&&total>=8;
            const box=check.closest('.roster-option');
            box.querySelector('.cols').hidden=!check.checked;
            box.hidden=!check.checked&&!box.querySelector('label').textContent.toLowerCase().includes(q);
        }
    };
    $('#rosterFind').addEventListener('input',count);
    $('#rosterOptions').addEventListener('change',count);
    count();
}
function stopIfCurrent(c){if(taskLink===c)stopTaskLink();}
function rosterPresentation(){
    const sheet=$('#rosterSheet')?.cloneNode(true);
    // A cursor or screenshot can leave an empty style on the checkbox.
    // Keep changes to text, visibility, structure and all names significant.
    sheet?.querySelector('#rosterChecked[style=""]')?.removeAttribute('style');
    return sheet?.innerHTML;
}
function rosterApproval(c,approval){
    const offer=c.role==='offer',data=approval.summary;
    if(c.id!==approval.id||!approval.grant||!routeMatches(c,approval.route)||approval.mode!==c.role||offer!==!!data){
        stopIfCurrent(c);throw Error('身份或许可已改变，请重新选择');
    }
    armTaskLink(c,Math.min(c.until,performance.now()+45000));
    const detail=offer?'<p>只发送以下内容。先开放 2 分钟，身份核对后对方最多看 60 秒。</p>'+
        data.rows.map(rosterDescription).join('')+'<p class="tip">'+(data.mark?'对方可以标出一项，仅在本机显示提示。':'仅允许查看，不允许标注。')+'</p>':
        '<p>只读取对方本次同意分享的短名、项目短名、助手和标记摘要。最多保留 60 秒，离开前台即清空。</p>';
    const body=fingerprint(offer?'分享给':'查看来源',{name:c.route.name,print:c.route.fingerprint})+
        '<small>'+h(c.route.local)+' → '+h(c.route.remote)+'</small>'+detail+
        '<small>双方继续控制各自电脑。不会传送原会话编号、消息或草稿。对方已看到的内容无法收回。</small>'+
        peerGrant('rosterChecked',offer?'已完整核对内容和收件电脑':'确认查看这台电脑本次分享的待办');
    const frozen=JSON.stringify(approval);
    rosterDialog(c,offer?'核对公开给对方的内容':'只查看一次待办',body,offer?'开启本次分享':'连接并查看',async()=>{
        if(!$('#rosterChecked')?.checked||JSON.stringify(approval)!==frozen||rosterPresentation()!==presented)throw Error('请重新核对完整内容');
        c.modal=false;c.mode=offer?'offer':'reading';dismiss();
        c.limit=performance.now()+(offer?120000:60000);
        armTaskLink(c,c.limit);render();
        const res=await peerApi('roster_start',{id:c.id,approval,confirmed:true}).catch(e=>{stopIfCurrent(c);throw e;});
        if(linkCurrent(c))peerState(res);
    });
    const presented=rosterPresentation();
    const accept=dom.dialog.querySelector('[data-action=accept]');
    accept.disabled=true;
    $('#rosterChecked').addEventListener('change',e=>{accept.disabled=!e.target.checked;});
}
async function beginTaskLink(role){
    if(taskLink||endingLink||peerActive()||dom.dialog.open||page!=='peer'||!peerReady()||!state.monitored)return;
    const route={...routes(),name:peerName()};
    if(!route.local||!route.remote||!route.fingerprint)throw Error('请填写双方地址并核对配对');
    const c={ctx:contextVersion,rev:state.revision,route,role,mode:'prepare',items:[],id:null,modal:false};
    taskLink=c;
    armTaskLink(c,performance.now()+(role==='offer'?90000:45000));
    const view=activeView;
    render();
    try{
        const reply=await peerApi('roster_begin',{local:route.local,remote:route.remote,fingerprint:route.fingerprint,mode:role,confirmed:true});
        if(!linkCurrent(c)||view!==activeView||dom.dialog.open||!reply?.id||!routeMatches(c,reply.route)){
            stopIfCurrent(c);return;
        }
        c.id=reply.id;
        if(role==='offer')rosterLabels(c,reply.items);
        else rosterApproval(c,reply);
    }catch(e){stopIfCurrent(c);throw e;}
}

// Temporary rows are appended only to the display input, never to board.items.
// Their position only indexes the immutable approved sheet on this connection.
function remoteRows(c,summary){
    return summary.rows.map((row,slot)=>({
        remote:true,owner:c.id,slot,row,id:'remote-'+c.id+'-'+slot,title:row.label,project:row.project,
        provider:row.provider,state:row.state,reference:'',machine:c.route.name,minutes:row.minutes
    }));
}
function peerTasks(){
    return taskLink?.mode==='view'&&linkCurrent(taskLink)?taskLink.items:[];
}
function remoteAttributes(t){
    return 'data-owner="'+h(t.owner)+'" data-id="'+h(t.id)+'" data-slot="'+t.slot+'"';
}
function remoteTaskRow(t){
    const wait=['approval','question'].includes(t.state)?'<small>'+h(sharedWait(t.minutes))+'</small>':'';
    const subtitle=['对方 · '+t.machine,agentNames[t.provider],t.project||'未填项目','本次第 '+(t.slot+1)+' 项'].join(' · ');
    return '<button class="row remote-task" type="button" data-action="rosterTask" '+remoteAttributes(t)+'>'+
        tile('peer','blue')+'<span class="body"><b><bdi>'+h(t.title)+'</bdi></b><small>'+h(subtitle)+'</small></span>'+
        '<span class="task-tag">'+badge(remoteState(t.state),['approval','review'].includes(t.state)?'warn':'')+wait+'</span>'+icon('right',16)+'</button>';
}
function rosterTarget(c,t){
    return linkCurrent(c)&&c.mode==='view'&&t?.owner===c.id&&c.items[t.slot]===t&&peers.roster?.id===c.id;
}
function showPeerTask(b){
    const c=taskLink,t=c?.items[Number(b.dataset.slot)];
    if(!b.isConnected||dom.dialog.open||page!=='agents'||!t||!rosterTarget(c,t)||t.id!==b.dataset.id||c.id!==b.dataset.owner)return;
    const {first,results,running}=taskSubset(board.items,taskFilter,c.items);
    if(b.dataset.action==='rosterFirst'?first?.task!==t:![...results,...(taskFilter.expanded||!results.length?running:[])].some(e=>e.task===t))return;
    const mark=peers.roster.body.mark;
    const body=fingerprint('对方电脑',{name:c.route.name,print:c.route.fingerprint})+
        rosterDescription(t.row)+'<p class="small">本次分享的第 '+(t.slot+1)+' 项。这里只显示分享时的摘要。请对方在本机核对完整编号。当前仍控制本机。</p>'+
        (mark?'<p>可在对方轻遥标出这一项。对方自己决定是否打开登记。不会切换电脑、打开助手、发消息或批准。</p>':'<p>对方只允许查看，不能标注。</p>');
    rosterDialog(c,'查看对方的待办',body,mark?'核对标注':null,async()=>{
        if(!mark||!rosterTarget(c,t))throw Error('临时待办已过期');
        c.modal='review';
        const approval=await peerApi('roster_propose',{id:c.id,row:t.row,slot:t.slot}).catch(e=>{stopIfCurrent(c);throw e;});
        if(!rosterTarget(c,t)||!dom.dialog.open||!$('#rosterSheet'))return;
        if(!routeMatches(c,approval.route)||approval.id!==c.id||!approval.grant||approval.slot!==t.slot||JSON.stringify(approval.row)!==JSON.stringify(t.row)){
            stopIfCurrent(c);throw Error('任务或电脑已变化，未发送');
        }
        rosterDialog(c,'只在对方轻遥标出这一项',body+peerGrant('rosterChecked','已核对电脑和短名。本次标注后查看结束'), '标出这一项',async()=>{
            if(!rosterTarget(c,t)||!$('#rosterChecked')?.checked||rosterPresentation()!==presented)throw Error('请重新核对电脑和任务');
            c.mode='marking';c.modal=false;c.items=[];dismiss();
            resetTaskView();render();
            const reply=await peerApi('roster_mark',{id:c.id,approval,confirmed:true}).catch(e=>{stopIfCurrent(c);throw e;});
            if(taskLink===c)peerState(reply);
        });
        const presented=rosterPresentation();
        const accept=dom.dialog.querySelector('[data-action=accept]');
        accept.disabled=true;$('#rosterChecked').addEventListener('change',e=>{accept.disabled=!e.target.checked;});
    });
    c.modal='detail';
}
async function viewNotedTask(b){
    const c=taskLink;
    if(!c||c.mode!=='noted'||!b.isConnected||!linkCurrent(c)||page!=='peer')return;
    const row=peers.roster?.body,view=activeView,ctx=contextVersion,rev=state.revision,until=c.until;
    c.mode='local';
    const key=await peerApi('roster_local',{id:c.id,row,confirmed:true}).catch(e=>{stopIfCurrent(c);throw e;});
    if(!linkCurrent(c)||view!==activeView||page!=='peer'||dom.dialog.open){stopIfCurrent(c);return;}
    closeTaskLink();go('agents');
    const next=activeView;
    await loadBoard();
    if(next!==activeView||ctx!==contextVersion||rev!==state.revision||performance.now()>=until||!document.hasFocus()||dom.dialog.open||boardCovered)return;
    const i=board?.items.findIndex(t=>t.id===key.id&&t.revision===key.revision&&receiptTag(t)===receiptTag(key));
    if(!(i>=0)||board.sending)throw Error('本机任务或回执已变化，请重新查看');
    showTask(i);
}
function rosterActions(){
    return {
        offerRoster:()=>beginTaskLink('offer'),readRoster:()=>beginTaskLink('read'),
        rosterBoard:()=>{if(peerTasks().length)go('agents');},
        rosterLocal:viewNotedTask,rosterFirst:showPeerTask,rosterTask:showPeerTask
    };
}
