// Local-only client. Every effect is checked again by the Rust host.
const $ = sel => document.querySelector(sel);
const $$ = sel => [...document.querySelectorAll(sel)];
const h = s => String(s ?? '').replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const pages={home:'主页',windows:'切换窗口',voice:'语音草稿',agents:'助手',routines:'快捷操作',players:'媒体控制',cable:'声音转接',pointer:'指针与窗口',remote:'遥控器',peer:'双机互联',settings:'设置'};
const positionNames={power:'电源',voice:'语音',up:'上',down:'下',left:'左',right:'右',ok:'中间确认',back:'返回',home:'主页',menu:'菜单',volumeUp:'音量加',volumeDown:'音量减',tv:'信号源 / TV'};
const gestures={tap:'轻按',double:'双击',hold:'长按'};
const agentNames={codex:'Codex',claude:'Claude Code',opencode:'OpenCode',dsh:'DeepSeek Harness',antigravity:'Antigravity'};
const flows=['原样听写','基础纠错','整理表达','编程提示词','技术听写','正式表达','简洁表达','中译英','英译中','Markdown 整理','待办提取','自定义整理'];
const workflowOptions=Object.fromEntries(flows.map((f,i)=>['W'+String(i+1).padStart(2,'0'),f]));
const modeNames={local:'仅本机',lan:'允许局域网',cloud:'允许外部服务'};
const scenes={off:'不分配',home:'主页',windows:'切换窗口',voice:'语音草稿',agents:'助手',routines:'快捷操作',players:'媒体控制',cable:'声音转接',pointer:'指针与窗口',remote:'遥控器',practice:'练习按键',back:'返回',lock:'锁定轻遥',previous:'上一项',next:'下一项',confirm:'选择当前项',nextLayer:'切到下一层',baseLayer:'回基础层',peer:'双机互联',settings:'设置'};
const dom={page:$('#page'),rail:$('#rail'),dialog:$('#dialog'),notice:$('#notice')};
let state=null,device={},page='home',chosen='ok',tab='general',winList=[],installed={},activeView=0,seq=0,noticeTimer,queuedDraft;
let contextVersion=0,userEdit=0,locking=false;
let voiceStatus={phase:'idle'},lastFocus=null,dialogCommit=null;
const calls=new Map();
const native=(type,data={})=>new Promise((resolve,reject)=>{
    if(!window.ipc){reject(new Error('请在轻遥客户端中打开'));return;}
    const urgent=['lock','private','emergency','voice_cancel','voice_discard','speech_stop','vault_remove','cable_stop','pointer_stop','player_stop','routine_stop','practice_stop','task_abort','peer_stop'].includes(type);
    if(!['practice_stop','routine_stop','player_stop'].includes(type)&&calls.size>=(urgent?32:24)){reject(new Error('正在处理之前的操作，请稍后重试'));return;}
    const id=++seq,timeout=setTimeout(()=>{calls.delete(id);reject(new Error('请求未收到回执，请核对状态。'));},120000);
    calls.set(id,{resolve,reject,timeout});
    window.ipc.postMessage(JSON.stringify({...data,type,seq:id}));
});
function notify(text,error=false){
    clearTimeout(noticeTimer);
    dom.notice.textContent=text;
    dom.notice.className='show'+(error?' bad':'');
    noticeTimer=setTimeout(()=>dom.notice.className='',3700);
}
function report(e){
    if(dom.dialog.open && $('#modalError')){
        $('#modalError').textContent=e.message||String(e);$('#modalError').scrollIntoView({block:'nearest'});
    }
    else notify(e.message||String(e),true);
}
window.moteReceive=payload=>{
    if(payload.seq){
        const call=calls.get(payload.seq);
        if(!call)return;
        clearTimeout(call.timeout);calls.delete(payload.seq);
        if(payload.error)call.reject(new Error(payload.error));
        else call.resolve({data:payload.data,page:payload.page});
        return;
    }
    if(payload.type==='keyProfile'){applySource(payload.profile);return;}
    if(payload.type==='practice')practiceEvent(payload);
    if(payload.type==='cable'){cableEvent(payload);return;}
    if(payload.type==='pointer'){pointerEvent(payload);return;}
    if(payload.type==='players'){playerEvent(payload);return;}
    if(payload.type==='routine'){routineEvent(payload);return;}
    if(payload.type==='mask'){cover();return;}
    if(payload.type==='page')go(payload.page);
    if(payload.type==='error')notify(payload.message,true);
    if(payload.type==='refresh'){locking=false;dismiss();refresh().catch(report);if(payload.message)notify(payload.message);}
    if(payload.type==='draftWiped'&&state?.private){
        contextVersion++;userEdit++;dismiss();state.draft='';state.undo=false;state.edit=payload.edit;
        voiceStatus={phase:'idle'};render();
    }
    if(payload.type==='peer')peerState(payload);
    if(payload.type==='peerStep')peerNavigate(payload.token).catch(report);
    if(payload.type==='voice')voiceEvent(payload);
    if(payload.type==='tasksRefresh'&&state&&!state.locked&&!state.private){
        notify(payload.message);loadBoard().catch(report);
        if(page!=='agents')api('snapshot').then(d=>{if(!state.locked&&!state.private){state.blocked=d.blocked;renderRail();}}).catch(report);
    }
};
async function api(type,data){return (await native(type,data)).data;}
function btn(action,label,ico='',style='',attrs=''){
    return '<button type="button" data-action="'+action+'" class="'+style+'" '+attrs+'>'+(ico?icon(ico,18):'')+h(label)+'</button>';
}
const jump=(key,caption)=>btn('go',caption||pages[key],'right','textbtn','data-page="'+key+'"');
const badge=(text,style='')=>'<span class="badge '+style+'"><i class="dot"></i>'+h(text)+'</span>';
const options=(items,value)=>Object.entries(items).map(([k,label])=>'<option value="'+h(k)+'" '+(value===k?'selected':'')+'>'+h(label)+'</option>').join('');
const field=(label,input)=>'<label><span>'+h(label)+'</span>'+input+'</label>';
const select=(id,dict,current,attrs='')=>'<select id="'+id+'" '+attrs+'>'+options(dict,String(current))+'</select>';
const input=(id,current,placeholder='',attrs='')=>'<input id="'+id+'" value="'+h(current)+'" placeholder="'+h(placeholder)+'" '+attrs+'>';
const area=(id,current,placeholder='',attrs='')=>'<textarea id="'+id+'" placeholder="'+h(placeholder)+'" '+attrs+'>'+h(current)+'</textarea>';
const tile=(name,style='')=>'<span class="tile '+style+'">'+icon(name,21)+'</span>';
const hostName=()=>state.platform==='macos'?'这台 Mac':state.platform==='windows'?'这台 Windows 电脑':'本机';
function row(action,ico,title,caption,extra='',style=''){
    return '<button type="button" class="row" data-action="'+action+'" '+extra+'>'+tile(ico,style)+
        '<span class="body"><b>'+h(title)+'</b><small>'+h(caption)+'</small></span>'+icon('right',16)+'</button>';
}
const empty=(name,title,description,actions='')=>'<div class="empty">'+tile(name)+'<h3>'+h(title)+'</h3><p>'+h(description)+'</p>'+actions+'</div>';
const title=(name,sub,controls='')=>'<header><div><h1>'+h(name)+'</h1><p class="lead">'+h(sub)+'</p></div><div class="actions">'+controls+'</div></header>';
function confirmDialog(name,body,accept,run,destructive=false){
    cancelGestures();if(!dom.dialog.open)lastFocus=document.activeElement;
    dialogCommit=run;
    dom.dialog.innerHTML='<div class="dialog-body"><div class="spread"><h2 id="dialogTitle">'+h(name)+'</h2>'+btn('dismiss','','close','square quiet','aria-label="关闭"')+'</div><div class="stack">'+body+'<p role="alert" class="badtext" id="modalError"></p></div><div class="actions end">'+btn('dismiss',accept?'取消':'关闭')+(accept?btn('accept',accept,'',destructive?'danger':'primary'):'')+'</div></div>';
    dom.dialog.setAttribute('aria-labelledby','dialogTitle');
    if(!dom.dialog.open)dom.dialog.showModal();
    newDialogFocus();
}
function dismiss(){if(dom.dialog.open)dom.dialog.close();dialogCommit=null;}
dom.dialog.addEventListener('close',()=>{
    if(dom.dialog.open)return;
    focusCycle++;cancelGestures();
    dropRewrite();patchConfirmation=false;
    if(linkConfirmation){const grant=linkConfirmation;linkConfirmation=null;api('cable_dismiss',{grant}).catch(()=>{});}
    routineEdit=null;
    if(routinePreview){routinePreview=null;api('routine_stop').catch(()=>{});}
    if(taskPreview)abortTask();
    if(peerReview){peerReview='';peerApi('cancel_review').catch(()=>{});}
    if(peerConfirm){peerConfirm='';peerApi('decline').catch(()=>{});}
    closePractice();dom.dialog.replaceChildren();dialogCommit=null;
    delete actions.restoreText;
    if(lastFocus?.isConnected)lastFocus.focus();else dom.page.focus({preventScroll:true});});
function renderRail(){
    const link=key=>'<button class="nav" data-action="go" data-page="'+key+'" '+(page===key||page==='cable'&&key==='voice'||page==='players'&&key==='routines'||page==='pointer'&&key==='windows'?'aria-current="page"':'')+'>'+icon(key,19)+'<span>'+h(pages[key])+'</span>'+(key==='agents'&&state.blocked.length?'<span class="count">'+state.blocked.length+'</span>':'')+'</button>';
    dom.rail.innerHTML='<div class="brand">'+emblem()+'<div><strong>轻遥</strong><small>MoteShift</small></div></div>'+
        '<nav aria-label="工作区">'+['home','windows','voice','agents','routines'].map(link).join('')+'<div class="navlabel">设备</div>'+link('remote')+link('peer')+'</nav>'+
        '<div class="rail-bottom">'+link('settings')+btn(state.locked?'unlock':'lock',state.locked?'解锁方法':'口袋锁','lock','nav')+
        '<div class="machine">'+icon('peer')+'<div><strong>'+h(hostName())+'</strong><small>'+(state.private?'隐私模式':h(peerSummary()))+'</small></div></div></div>';
}
function appearance(){
    const p=state.preferences;
    document.documentElement.dataset.theme=p.theme==='system'?(matchMedia('(prefers-color-scheme: dark)').matches?'dark':'light'):p.theme;
    document.documentElement.dataset.motion=p.reduce_motion?'off':'auto';
    document.documentElement.style.fontSize=(15*p.scale/100)+'px';
}
matchMedia('(prefers-color-scheme: dark)').addEventListener('change',()=>state&&appearance());
function cover(){
    contextVersion++;dismiss();cancelGestures();
    activeView++;winList=[];voiceStatus={phase:'idle'};delete actions.restoreText;
    leaveCable();leavePointer();leavePlayers();clearRoutines();leaveLayer();keySource=null;peerClear();clearTasks();state.locked=true;state.draft='';
    render();
}
function render(){
    endPicker();
    const oldField=$('#editor'),previous=oldField?{value:oldField.value,start:oldField.selectionStart,end:oldField.selectionEnd}:null;
    cancelGestures();appearance();renderRail();
    let inner=locking?empty('lock','正在请求停止','等待本机确认，请勿继续操作。'):state.locked?empty('lock','轻遥已锁定','自定义动作和录音已暂停。系统仍可能响应遥控器原键。',lockedHelp()):
        ({home,remote,windows,agents,voice,settings,peer,routines,players,pointer,cable})[page]();
    dom.page.innerHTML='<div class="wrap">'+peerBanner()+layerMark()+inner+'</div>';
    if(!state.locked && page==='windows')renderWindows();
    if(!state.locked&&page==='voice')restoreEditor(previous);
}
function go(key){
    if(!Object.hasOwn(pages,key))return;
    if(page==='cable')leaveCable();
    if(page==='pointer')leavePointer();
    if(page==='players')leavePlayers();
    if(page==='routines')routineExit();
    if(page==='voice'&&key!=='voice'&&voiceStatus.group)api('voice_leave').then(voiceEvent).catch(report);
    if(page==='voice'&&key!=='voice'&&voiceStatus.phase!=='idle'){api('voice_cancel',{job:voiceStatus.job}).then(voiceEvent).catch(report);}
    if(page==='windows'&&key!=='windows'){api('leave_windows').catch(()=>{});}
    peerPress=null;
    if(page==='peer'&&key!=='peer'&&peers.offering)peerDo('stop').catch(report);
    if(page==='agents'){if(key!==page)abortTask();clearTasks();}
    cancelGestures();
    dismiss();page=key;activeView++;
    if(page!=='windows')winList=[];
    render();dom.page.scrollTop=0;dom.page.focus({preventScroll:true});
    if(state.locked)return;
    if(page==='voice'&&!state.private)api('voice_state').then(voiceEvent).catch(report);
    if(page==='remote'&&!state.private)api('voice_state').then(voiceEvent).catch(report);
    if(page==='windows')listWindows().catch(report);
    if(page==='peer'&&peerReady())peerDo('state').catch(report);
    if(page==='routines')listRoutines().catch(report);
    if(page==='agents'){apps().catch(report);loadBoard().catch(report);}
}
async function refresh(){
    state=await api('snapshot');
    device=await api('device').catch(()=>({}));
    render();
}
async function save(prefs){
    const updated=await api('save',{revision:state.revision,preferences:prefs});
    if(updated.private||updated.enforced||JSON.stringify(updated.preferences.private_apps)!==JSON.stringify(state.preferences.private_apps)){leaveLayer();keySource=null;keyScope='global';}
    if(updated.private!==state.private||updated.enforced!==state.enforced){
        contextVersion++;userEdit++;voiceStatus={phase:'idle'};clearTasks();peerClear();state=updated;
    }else{
        state.preferences=updated.preferences;state.revision=updated.revision;state.undo=updated.undo;state.edit=updated.edit;
    }
    if(!state.private&&page==='voice')voiceStatus=await api('voice_state');
    render();notify('设置已保存');
}
const update=data=>save({...state.preferences,...data});
function handset(){
    const key=(name,ico=name)=>'<button type="button" data-action="key" data-key="'+name+'" title="'+h(positionNames[name])+'" aria-label="'+h(positionNames[name])+'" aria-pressed="'+(chosen===name)+'" class="'+(chosen===name?'chosen':'')+'">'+(name==='ok'?'OK':icon(ico,17))+'</button>';
    return '<div class="remote-frame"><div role="group" aria-label="RC003 十三个实体位置" class="handset '+(device.matched?'connected':'')+'"><i class="signal"></i>'+
         key('power')+key('voice')+'<div class="ring">'+['up','down','left','right','ok'].map(k=>key(k)).join('')+'</div>'+
         key('back')+key('home')+key('menu')+key('volumeUp','plus')+key('volumeDown','minus')+key('tv')+'<span class="mark">RC003</span></div></div>';
}
function hardwareBadge(){
    if(device.matched)return badge('已检测到设备','good');
    return badge(device.count>1?'有多个候选':device.count===0?'未连接':'等待核对',device.count>1?'warn':'');
}
function home(){
    const p=state.preferences;
    const heading=device.matched?'遥控器已连接':'连接你的遥控器';
    const tagline=device.matched?'当前按键保留系统原功能。打开前台面板后再选择操作。':'请先在系统蓝牙设置里配对 RC003，也可以直接使用本机工具。';
    return title('主页','当前控制 '+hostName(),btn('reload','重新检查','refresh','quiet')+btn(state.enforced?'privacySettings':'private',state.enforced?'私密清单生效中':state.private?'退出隐私模式':'隐私模式','lock',state.private?'primary':''))+
        '<div class="gridhome"><div class="stack"><section class="panel hero"><svg aria-hidden="true" class="wash" viewBox="0 0 240 240" fill="none" stroke="currentColor"><circle cx="119" cy="119" r="115"/><circle cx="119" cy="119" r="83"/><circle cx="119" cy="119" r="53"/><path d="M119 0v23m0 194v23M0 119h23m194 0h23"/></svg>'+
        badge('RC003  ·  '+(device.matched?'蓝牙已连接':'蓝牙设备'),device.matched?'good':'')+'<h2>'+heading+'</h2><p>'+tagline+'</p><div class="actions">'+
        (device.matched?btn('practice','练习按键','remote','primary'):btn('help','打开蓝牙设置','bluetooth','primary','data-key="bluetooth"'))+
        btn('go','查看设备','','','data-page="remote"')+'</div></section>'+
        '<section class="panel"><h2>常用操作</h2>'+row('go','windows','切换窗口','浏览本机运行中的应用和窗口','data-page="windows"','blue')+
        row('go','voice','语音草稿',workflowOptions[p.workflow]+' · '+modeNames[p.boundary],'data-page="voice"')+
        row('go','agents','助手待办',state.blocked.length?state.blocked.length+' 项待核对':'打开常用助手或整理提示词','data-page="agents"','violet')+'</section>'+
        '<section class="panel"><div class="spread"><h2>当前草稿</h2>'+jump('voice',state.draft?'继续编辑':'新建草稿')+'</div><p class="small">'+
        h(state.private?'隐私模式下不显示摘要':state.draft?state.draft.slice(0,92):'这里会保留本次使用中的文字。')+'</p></section></div>'+
        '<section class="panel"><div class="spread"><h2>遥控器</h2>'+hardwareBadge()+'</div>'+handset()+
        '<div class="keyhelp"><h3>'+h(positionNames[chosen])+'</h3><p>点按图上的键，查看它的可用操作</p>'+jump('remote','编辑键位')+'</div></section></div>';
}
function remote(){
    const p=state.preferences;
    return title('遥控器','轻按图上的位置查看键位。系统原键可能仍有作用。',btn('practice','练习按键','play','primary'))+
    '<div class="cols remote-detail"><section class="panel stack"><div class="spread"><h2>'+h(positionNames[chosen])+'</h2>'+badge('前台面板')+'</div>'+
    keyEditor()+
    '<div class="split"></div><div class="line">'+field('双击间隔（毫秒）',input('double',p.double_ms,'','type="number" min="150" max="500"'))+field('长按阈值（毫秒）',input('hold',p.hold_ms,'','type="number" min="300" max="1500"'))+'</div>'+
    btn('timing','保存按压时长')+'</section><section class="panel"><div class="spread"><h2>RC003</h2>'+hardwareBadge()+'</div>'+handset()+
    '<div class="keyhelp"><span id="battery" class="small">'+h(batteryText())+'</span><p>13 个位置 · 实际可用范围取决于系统</p>'+jump('settings','检查权限')+'</div></section></div>';
}
function windows(){
    return title('切换窗口','选择本机窗口。切换后不会自动输入或发送。',jump('pointer','指针与窗口')+btn('windows','刷新列表','refresh'))+
       '<section class="panel"><div class="filter">'+input('query','','搜索应用或窗口','type="search" aria-label="搜索应用或窗口"')+'</div><div class="listbox" id="windowRows"></div></section>';
}
function renderWindows(){
    const container=$('#windowRows');if(!container)return;
    const query=$('#query').value.toLowerCase();
    let rows=winList.filter(w=>(w.app+' '+w.title).toLowerCase().includes(query));
    container.innerHTML=rows.length?rows.map(w=>row('focus','windows',w.title||w.app,w.app+' · '+(w.exact?'窗口':'仅应用')+(w.hidden?' · 已隐藏':''),'data-key="'+h(w.id)+'"','blue')).join(''):
        empty('windows',query?'未找到匹配的窗口':'没有可选窗口',query?'试试应用名称或其他关键词。':'打开其他应用后刷新列表。');
}
async function listWindows(){
    const gen=activeView;
    const entries=await api('windows');
    if(gen!==activeView)return;
    winList=entries.items;renderWindows();
}
async function apps(){
    const gen=activeView;
    const data=await api('apps');
    if(gen!==activeView)return;
    installed=data.installed;render();
}

function agents(){
    const prompts=state.preferences.prompts;
    return title('助手','先找到正在等你的会话，再决定下一步。',btn('promptNew','新建提示词','plus'))+
        '<section class="panel">'+taskRows()+'</section><div class="spacer"></div>'+
        '<div class="cols"><section class="panel"><h2>本机应用</h2>'+Object.entries(agentNames).map(([k,v])=>
        row('launch','agents',v,installed[k]?'打开应用':'未找到应用','data-key="'+k+'" '+(installed[k]?'':'disabled'),'violet')).join('')+'</section><div class="stack">'+

        '<section class="panel"><h2>常用提示词</h2>'+prompts.map((p,i)=>'<div class="row">'+
            '<button type="button" class="body flat" style="text-align:left;display:block;padding:0" data-action="promptUse" data-key="'+i+'"><b>'+h(p.name)+'</b><small>'+h(p.text.slice(0,76))+'</small></button>'+
            btn('promptEdit','','edit','square quiet','aria-label="编辑 '+h(p.name)+'" data-key="'+i+'"')+
            btn('promptRemove','','trash','square quiet','aria-label="移除 '+h(p.name)+'" data-key="'+i+'"')+'</div>').join('')+'</section></div></div>';
}
function voice(){
    const p=state.preferences,service=p.services.find(s=>s.id===p.selected.asr);
    const editable=['W01','W02','W05'].includes(p.workflow);
    return title('语音草稿','确认内容后再复制或改投。听写不会执行命令。',jump('cable','声音转接')+btn('history','历史','history')+btn('services','服务','settings'))+
        '<div class="stack"><section class="panel stack"><div class="voicebar">'+tile('wave')+'<div class="body"><h2 id="captureState">'+
        h(voiceStatus.label||'等待开始')+'</h2><div class="small">'+h((p.microphone==='remote'?'遥控器麦克风':'电脑麦克风')+' → '+(service?service.name:'未设置识别服务'))+'</div><div class="level"><i id="level" style="width:0"></i></div></div>'+
        '<div class="actions" id="captureButtons">'+mediaButtons()+'</div></div>'+
        '<div id="grouping">'+grouping()+'</div>'+
        '<div class="cols">'+field('本次工作流',select('flowSelect',workflowOptions,p.workflow))+field('处理范围',select('boundary',modeNames,p.boundary))+'</div>'+
        (state.private?'<div class="alert">隐私模式已打开。暂停收音、外发、复制和历史记录。</div>':'')+'</section>'+
        '<div id="segments" '+(voiceStatus.rows?.length?'':'hidden')+'>'+mediaRows()+'</div>'+
        '<section class="panel stack"><div class="spread"><h2>编辑草稿</h2><span id="charCount" class="small">'+[...state.draft].length+' 字</span></div>'+
        area('editor',state.draft,'可以在这里手动输入，或接收听写结果…','class="editor" aria-label="编辑草稿" maxlength="16000"')+
        '<p class="small" id="selectionSize"></p>'+
        '<div class="actions">'+(editable?btn('correct','词表纠错','star'):btn('rewrite',workflowOptions[p.workflow],'star','',state.private?'disabled':''))+
        (state.readAloud&&!state.private?btn('read','朗读','play','quiet')+btn('stopRead','停读','stop','quiet'):'')+btn('remember','保存历史','history','quiet',state.private?'disabled':'')+
        '<span class="grow"></span>'+btn('commandOnce','作为口令','bolt','quiet',state.private?'disabled':'')+btn('undoDraft','撤回采用','back','quiet','id="undoDraft"'+(state.undo?'':' hidden disabled'))+btn('clear','清空','','quiet')+btn('copy','复制文字','copy','primary',state.private?'disabled':'')+'</div>'+
        '<div class="small" id="draftHint">'+h(p.history_minutes?'只有手动保存才写入历史。':'未启用历史记录。退出轻遥后将清空本次草稿。')+'</div></section></div>';
}
const serviceKinds={asr:'语音识别',llm:'文字整理',tts:'朗读',agent:'助手'};
function settings(){
    const p=state.preferences;
    const sections={general:'通用',service:'服务',terms:'词表',privacy:'隐私',data:'数据'};
    const menu='<div class="pillbar" role="group" aria-label="设置分类">'+Object.entries(sections).map(([key,label])=>
      btn('tab',label,'','','data-key="'+key+'" aria-pressed="'+(tab===key)+'"')).join('')+'</div>';
    let body='';
    if(tab==='general'){
        body='<section class="panel stack"><h2>外观与音源</h2><div class="cols">'+
          field('外观',select('theme',{system:'跟随系统',light:'浅色',dark:'深色'},p.theme))+
          field('文字大小',select('scale',Object.fromEntries([90,100,110,125,150,175,200].map(n=>[n,n+'%'])),p.scale))+
          field('收音设备',select('mic',{remote:'遥控器麦克风',computer:'电脑麦克风'},p.microphone))+
          '<label class="toggle"><span>减少动态效果</span><input id="motion" type="checkbox" '+(p.reduce_motion?'checked':'')+'></label></div>'+
          '<div class="actions end">'+btn('generalSave','保存偏好','check','primary')+'</div></section>'+
          keySettings()+'<section class="panel"><div class="spread"><h2>权限与设备</h2>'+btn('reload','重新检查','refresh','textbtn')+'</div>'+
          [['bluetooth','蓝牙服务'],['read','读取遥控器'],['accessibility','按窗口定位'],['microphone','电脑麦克风']].map(([key,t])=>
           '<div class="row"><span class="body"><b>'+t+'</b><small>'+h(state.platform==='windows'&&key==='read'?'前台原始输入，需单独核对':state.platform==='windows'&&key==='accessibility'?'普通权限，部分窗口受限':device[key]===true?'可用':device[key]===false?'未获许可或暂不可用':'尚未核对')+'</small></span>'+
           (state.platform==='windows'&&['read','accessibility'].includes(key)?badge('无需设置'):btn('help','系统设置','right','textbtn','data-key="'+key+'"'))+'</div>').join('')+'</section>';
    }else if(tab==='service'){
        body='<section class="panel"><div class="spread"><h2>服务地址</h2>'+btn('serviceEdit','添加服务','plus','primary')+'</div>'+
          p.services.map(s=>'<div class="row">'+tile(s.kind==='asr'?'voice':'bolt')+'<span class="body"><b>'+h(s.name)+'</b><small>'+h(serviceKinds[s.kind]+' · '+modeNames[s.boundary]+' · '+s.url)+'</small></span>'+
          (p.selected[s.kind]===s.id?badge('已选','good'):btn('chooseService','选用','','chip','data-key="'+h(s.id)+'"'))+
          btn('credentials','凭据','','chip','data-key="'+h(s.id)+'"')+
          btn('serviceEdit','','edit','square quiet','aria-label="编辑服务" data-key="'+h(s.id)+'"')+
          btn('serviceRemove','','trash','square quiet','aria-label="移除服务" data-key="'+h(s.id)+'"')+'</div>').join('')+
          '<p class="small spacer">本机地址仅使用数字回环地址。其他服务需要 HTTPS。实际处理范围还受语音页设置限制。</p></section>'+
          '<section class="panel stack"><h2>自定义整理</h2>'+field('提示词',area('customPrompt',p.custom_prompt,'仅改写表达，保留单位和数值。'))+
          '<div class="actions end">'+btn('workflowSave','保存提示词','check','primary')+'</div></section>';
    }else if(tab==='terms'){
        const names=Object.keys(p.dictionaries);
        const terms=p.dictionaries[p.dictionary]||[];
        body='<section class="panel stack"><div class="spread"><h2>项目词表</h2>'+btn('dictNew','新建词表','plus')+'</div>'+
        field('使用中的词表',select('dictionary',Object.fromEntries(names.map(n=>[n,n])),p.dictionary))+
        field('每行一个热词，固定纠错用“原词 => 新词”',area('terms',terms.map(t=>t.source+(t.replacement?' => '+t.replacement:'')).join('\n'),'MoteShift\n轻摇 => 轻遥','rows="8"'))+
        '<p class="small">本地纠错不重复替换。代码和路径保持原样。允许把词表交给识别服务时，工作流会另行说明。</p>'+
        '<div class="actions end">'+btn('termsSave','保存词表','check','primary')+'</div></section>';
    }else if(tab==='privacy'){
        body='<section class="panel stack"><h2>隐私与留存</h2>'+field('本机历史保留',select('retention',{0:'关闭',5:'5 分钟',30:'半小时',1440:'1 天',10080:'7 天'},p.history_minutes))+
        field('私密应用（每行一个应用标识）',area('privateApps',p.private_apps.join('\n'),'应用标识或可执行文件名'))+
        '<p class="small">缩短留存期限、关闭历史或变更私密清单会清空旧记录。备份不转移此授权。</p>'+
        '<div class="actions end">'+btn('privacySave','保存隐私选项','check','primary')+'</div></section>';
    }else{
        body='<section class="panel"><h2>配置与诊断</h2>'+row('backup','download','导出配置','包含词表、模板和可迁移键位，不含设备、凭据与历史')+
        row('import','folder','导入配置','预览后确认，不改变本机授权')+row('rollback','history','恢复上一版','保留最近一次可迁移设置的快照')+
        row('diagnostics','info','诊断摘要','预览系统与权限计数，不含正文、标题或设备地址')+'</section>';
    }
    return title('设置','更改只对当前用户生效。')+'<div class="stack">'+menu+body+'</div>';
}
async function setDraft(text,replace=false){
    const requestVersion=contextVersion,edit=++userEdit;
    if(!replace && state.draft)text=state.draft+'\n'+text;
    const status=await api('draft',{text,before:state.draft,edit:state.edit});
    if(requestVersion!==contextVersion||state.locked||edit!==userEdit)return;
    state.draft=text;state.undo=false;state.edit=status?.edit;
    if(page!=='voice')go('voice');else render();
}
function serviceDialog(id){
    const p=state.preferences;
    const old=p.services.find(s=>s.id===id);
    const s=old||{kind:'asr',id:'service-'+Date.now(),name:'',url:'',model:'',boundary:'local',timeout_secs:45};
    confirmDialog(old?'编辑服务':'添加服务',
        field('名称',input('svcName',s.name,'例如 工作室识别'))+
        '<div class="cols">'+field('用途',select('svcKind',serviceKinds,s.kind,old?'disabled':''))+field('处理位置',select('svcBoundary',modeNames,s.boundary))+'</div>'+
        field('完整接口地址',input('svcURL',s.url,'https://…/v1/audio/transcriptions','type="url"'))+
        field('模型标识（按需）',input('svcModel',s.model))+
        field('超时（秒）',input('svcTime',s.timeout_secs,'','type="number" min="1" max="120"'))+
        '<p class="small">请按实际处理位置选择。中转到云端的服务也应选择外部服务。地址中不要放口令。</p>',
        '保存服务',async()=>{
            const item={id:s.id,name:$('#svcName').value.trim(),kind:$('#svcKind').value,boundary:$('#svcBoundary').value,url:$('#svcURL').value.trim(),model:$('#svcModel').value.trim(),timeout_secs:Number($('#svcTime').value)};
            const services=old?p.services.map(t=>t.id===id?item:t):[...p.services,item];
            await update({services});
        });
}
function promptDialog(index){
    const list=[...state.preferences.prompts];
    const old=list[index];
    confirmDialog(old?'编辑提示词':'新建提示词',field('标题',input('promptTitle',old?.name))+field('正文',area('promptText',old?.text,'可用 {{text}}、{{project}}、{{selection}}')),'保存',async()=>{
        const item={name:$('#promptTitle').value.trim(),text:$('#promptText').value};
        if(old)list[index]=item;else list.push(item);
        await update({prompts:list});
    });
}

const keyMap={ArrowUp:'up',ArrowDown:'down',ArrowLeft:'left',ArrowRight:'right',Enter:'ok',Escape:'back',Home:'home',ContextMenu:'menu',F5:'voice',AudioVolumeUp:'volumeUp',AudioVolumeDown:'volumeDown',Backquote:'tv'};
const actions={
    go:b=>go(b.dataset.page),reload:async()=>{await refresh();notify('已重新检查');},
    dismiss,accept:async b=>{if(!dialogCommit)return;const current=dialogCommit;b.disabled=true;try{await current();if(dialogCommit===current)dismiss();}finally{b.disabled=false;}},
    tab:b=>{tab=b.dataset.key;render();},
    key:b=>{chosen=b.dataset.key;if(page==='home')go('remote');else render();$('#page [data-key="'+chosen+'"]')?.focus({preventScroll:true});},
    ...keyActions(),lock:async()=>{locking=true;cover();try{state=await api('lock');}catch(e){notify('未确认停止，请使用托盘急停',true);return;}finally{locking=false;}go('home');},
    unlock:()=>notify('按住 OK 再松开，轻按左键。也可从托盘解除口袋锁。'),
    private:()=>confirmDialog(state.private?'退出隐私模式':'打开隐私模式','<p>切换模式会立即清空当前草稿，并取消正在进行的收音和识别。已交付的内容不能召回。</p>','清空并切换',async()=>{
        leaveLayer();keySource=null;keyScope='global';peerClear();clearTasks();contextVersion++;voiceStatus={phase:'idle'};state=await api('private',{enabled:!state.private});render();if(page==='agents')await loadBoard();
    },true),
    windows:listWindows,focus:async b=>{const a=await api('focus',{id:b.dataset.key});notify(a.message||'已请求切换');},
    help:b=>api('help',{key:b.dataset.key}),launch:async b=>{await api('launch',{app:b.dataset.key});notify('已请求打开应用');},
    ...layerActions(),
    timing:()=>update({double_ms:Number($('#double').value),hold_ms:Number($('#hold').value)}),
    generalSave:()=>update({theme:$('#theme').value,scale:Number($('#scale').value),microphone:$('#mic').value,reduce_motion:$('#motion').checked}),
    privacySave:()=>confirmDialog('应用隐私设置','<p>修改私密清单或缩短时限将清空原有历史记录。</p>','确认保存',()=>update({history_minutes:Number($('#retention').value),private_apps:$('#privateApps').value.split('\n').map(v=>v.trim()).filter(Boolean)})),
    termsSave:async()=>{
        const p=state.preferences;
        const terms=$('#terms').value.split('\n').map(t=>t.trim()).filter(Boolean).map(t=>{
            const [source,...result]=t.split('=>');
            return {source:source.trim(),replacement:result.join('=>').trim()};
        });
        await update({dictionaries:{...p.dictionaries,[p.dictionary]:terms}});
    },
    dictNew:()=>confirmDialog('新建词表',field('项目名称',input('dictName','')),'创建',async()=>{
        const k=$('#dictName').value.trim();
        if(!k||Object.hasOwn(state.preferences.dictionaries,k))throw Error('请输入唯一的词表名称');
        await update({dictionary:k,dictionaries:{...state.preferences.dictionaries,[k]:[]}});
    }),
    workflowSave:()=>update({custom_prompt:$('#customPrompt').value}),
    services:()=>{tab='service';go('settings');},
    serviceEdit:b=>serviceDialog(b.dataset.key),
    serviceRemove:b=>{
        const p=state.preferences,id=b.dataset.key;
        if(Object.values(p.selected).includes(id))throw Error('这是使用中的服务，请先选择其他服务');
        confirmDialog('移除服务','<p>将从本机配置中移除所选地址。</p>','移除',()=>update({services:p.services.filter(s=>s.id!==id)}),true);
    },
    chooseService:b=>{
        const p=state.preferences,s=p.services.find(s=>s.id===b.dataset.key);
        if(!s)return;
        confirmDialog('选择服务','<p>'+h(s.name)+' · '+h(modeNames[s.boundary])+'</p><p>'+h(s.url)+'</p>','切换',()=>update({selected:{...p.selected,[s.kind]:s.id}}));
    },
    backup:()=>confirmDialog('保存备份','<p>备份内有你编写的词表和提示词。请保存在受信任的位置。</p>','选择位置',async()=>{if(!(await api('backup')).cancelled)notify('配置已导出');}),
    import:async()=>{
        const info=await api('import_preview');if(info.cancelled)return;
        confirmDialog('导入前核对','<p>将应用 '+info.terms+' 个词表、'+info.prompts+' 个提示词和 '+info.bindings+' 项键位。原机服务、授权与历史保留期限不变。</p>','应用配置',async()=>{state=await api('import_apply');render();});
    },
    rollback:()=>confirmDialog('恢复上次配置','<p>只恢复可迁移设置。不会还原旧权限和待提交任务。</p>','恢复',async()=>{state=await api('rollback');render();}),
    diagnostics:async()=>{
        const data=await api('diagnostics');
        confirmDialog('诊断摘要','<p>仅导出以下字段。</p><pre class="limit">'+h(JSON.stringify(data,null,2))+'</pre>','导出摘要',()=>api('diagnostics',{export:true}));
    },
    promptNew:()=>promptDialog(-1),promptEdit:b=>promptDialog(Number(b.dataset.key)),
    promptRemove:b=>confirmDialog('移除提示词','<p>确认从本机删除这条模板？</p>','移除',()=>update({prompts:state.preferences.prompts.filter((_,i)=>i!==Number(b.dataset.key))}),true),
    promptUse:b=>{
        const index=Number(b.dataset.key),p=state.preferences.prompts[index],opening=contextVersion;
        const fields=['text','project','selection'].filter(k=>p.text.match(new RegExp('{{\\s*'+k+'\\s*}}')));
        confirmDialog('放入草稿','<p class="limit">'+h(p.text)+'</p>'+fields.map(k=>field(({text:'正文',project:'项目',selection:'选区'})[k],area('variable-'+k,k==='text'?state.draft:''))).join(''),
            '添加到草稿',async()=>{
                const variables=Object.fromEntries(fields.map(k=>[k,$('#variable-'+k).value]));
                const data=await api('expand',{index,variables});if(opening===contextVersion&&dom.dialog.open&&!state.locked)await setDraft(data.text);
            });
    },
    copy:async()=>{const span=editorSpan();await api('copy',{span});notify(span.selected?'已复制选区，未发送':'已复制全文，未发送');},
    clear:()=>confirmDialog('清空当前草稿','<p>已保存的历史记录不受影响。</p>','清空',()=>setDraft('',true),true),
    remember:async()=>{const span=editorSpan();await api('remember',{span});notify(span.selected?'已将选区保存到本机历史':'已将全文保存到本机历史');},
    history:async()=>{
        const before=focusCycle,view=activeView;
        const rows=await api('history');
        if(!document.hasFocus()||state.private||state.locked||locking||before!==focusCycle||view!==activeView||dom.dialog.open)return;
        const content=rows.length?'<div class="listbox">'+rows.map(([id,stamp,text],i)=>row('restoreText','note',new Date(stamp*1000).toLocaleString(),text.slice(0,80),'data-key="'+i+'"')).join('')+'</div>':
            '<p>暂无记录。可在设置的隐私页面选择保留期限。</p>';
        confirmDialog('本机历史',content+(rows.length?btn('forget','清空全部历史','trash','danger'):'')+btn('privacySettings','设置历史期限'),null,null);
        const historyView=focusCycle;
        actions.restoreText=async b=>{const row=rows[Number(b.dataset.key)];const restored=await api('restore_history',{id:row[0]});if(!dom.dialog.open||historyView!==focusCycle||view!==activeView||!document.hasFocus()||state.private||state.locked||!b.isConnected)return;dismiss();await setDraft(restored.text);};
    },
    privacySettings:()=>{tab='privacy';go('settings');},
    forget:()=>confirmDialog('清空本机历史','<p>删除后无法从历史列表找回。</p>','清空历史',async()=>{await api('clear_history');notify('历史已清空');},true),
    correct:correctRange,
    ...cableActions(),
    ...pointerActions(),
    ...playerActions(),
    ...routineActions(),
    ...peerActions(),
    ...taskActions(),
    ...segmentActions(),
    ...mediaActions()
};
document.addEventListener('click',e=>{
    const b=e.target.closest('button[data-action]');
    if(!b||b.disabled)return;
    const action=actions[b.dataset.action];
    if(typeof action==='function')Promise.resolve().then(()=>action(b)).catch(report);
});
document.addEventListener('input',e=>{
    if(e.target.tagName!=='SELECT')routineChange(e.target);
    if(e.target.id==='query')renderWindows();
    if(e.target.id==='editor'){
        const before=state.draft,edit=state.edit;
        userEdit++;state.draft=e.target.value;selectionHint();
        if(edit)state.edit=String(BigInt(edit)+1n);
        $('#charCount').textContent=[...state.draft].length+' 字';
        state.undo=false;
        if($('#undoDraft')){$('#undoDraft').hidden=true;$('#undoDraft').disabled=true;}
        const v=userEdit,scope=contextVersion;
        const entered=state.draft;
        api('draft',{text:entered,before,edit}).then(info=>{
            if(v===userEdit&&scope===contextVersion){
                state.edit=info?.edit;
                if(voiceStatus.group)api('voice_state').then(voiceEvent).catch(report);
            }
        }).catch(async e=>{
            if(v!==userEdit||scope!==contextVersion||state.locked)return;
            const current=await api('snapshot');
            if(v!==userEdit||scope!==contextVersion||current.locked||state.locked)return;
            state=current;render();
            if(current.private){notify('草稿状态已更新，请重新输入',true);return;}
            confirmDialog('草稿发生冲突','<b>当前保留版本</b><p class="limit">'+h(current.draft)+'</p>'+
                field('尚未保存的输入，可修改后追加',area('pendingText',entered))+'<p class="small">关闭后保留当前版本。不会自动覆盖。</p>',
                '追加到当前版本',()=>setDraft($('#pendingText').value));
            report(e);
        }).catch(report);
    }
});
document.addEventListener('change',e=>{
    if(e.target.tagName==='SELECT')routineChange(e.target);
    const id=e.target.id;
    if(id==='keyScope'){keyScope=e.target.value;render();return;}
    if(id==='pointSpeed')pointSpeed=Number(e.target.value);
    if(id==='flowSelect')update({workflow:e.target.value}).catch(report);
    if(id==='dictionary')update({dictionary:e.target.value}).catch(report);
    if(id==='printsAgree'){const b=$('[data-action="peerTrust"]');if(b)b.disabled=!e.target.checked;}
    if(id==='boundary'){
        const next=e.target.value;e.target.value=state.preferences.boundary;
        confirmDialog('更改处理范围','<p>将改为“'+h(modeNames[next])+'”。仅修改允许范围，不会主动发送内容。</p>','确认更改',()=>update({boundary:next}));
    }
});
let pressed=null,pendingTap=null;
function beginPress(key){
    const previous=pendingTap;
    const double=previous&&previous.key===key&&previous.button===document.activeElement&&performance.now()<=previous.until;
    cancelGestures();
    pressed={cycle:focusCycle,button:document.activeElement,epoch:activeView,modal:dom.dialog.open,page,started:performance.now(),key,double};
}
function cancelGestures(){
    pressed=null;
    if(pendingTap)clearTimeout(pendingTap.timer);
    pendingTap=null;
}
function sameFocus(s){
    return document.hasFocus() && s.button.isConnected && s.epoch===activeView &&
        s.button===document.activeElement && s.modal===dom.dialog.open && page===s.page;
}
function perform(name,s){
    if(!sameFocus(s)||state.locked||dom.dialog.open)return;
    if(Object.hasOwn(pages,name)){go(name);return;}
    if(name==='nextLayer'){const order=Object.keys(layers);changeLayer(order[(order.indexOf(layer)+1)%order.length]);return;}
    if(name==='baseLayer'){changeLayer('base');return;}
    if(name==='lock')actions.lock().catch(report);
    else if(name==='practice')practice();
    else if(name==='back')go('home');
    else if(name==='confirm'&&s.button.matches('button:not(:disabled)'))s.button.click();
    else if(name==='previous'||name==='next'){
        const buttons=$$('#page button:not(:disabled)').filter(b=>b.getClientRects().length);
        const index=buttons.indexOf(s.button);
        buttons[index<0?0:(index+(name==='next'?1:-1)+buttons.length)%buttons.length]?.focus();
    }
}
function resolveGesture(s){
    const elapsed=performance.now()-s.started;
    const hold=binding(s.key,'hold'),double=binding(s.key,'double'),single=binding(s.key,'tap');
    if(hold!=='off'&&elapsed>=state.preferences.hold_ms){cancelGestures();perform(hold,s);return;}
    if(double==='off'){perform(single,s);return;}
    if(s.double){
        cancelGestures();perform(double,s);return;
    }
    cancelGestures();
    pendingTap={key:s.key,button:s.button,until:performance.now()+state.preferences.double_ms,timer:setTimeout(()=>{
        pendingTap=null;if(!pressed)perform(single,s);
    },state.preferences.double_ms)};
}
for(const op of ['copy','cut','dragstart'])document.addEventListener(op,e=>{
    if(state?.private||state?.locked){e.preventDefault();notify('当前状态不允许复制或拖出内容',true);}
},true);
document.addEventListener('contextmenu',e=>{if(state?.private||state?.locked)e.preventDefault();});
document.addEventListener('keydown',e=>{
    if(!state)return;
    if(lockEdge(e,true))return;
    if(e.key==='Enter'&&!e.isComposing&&e.target.matches('button[data-action],input[type="checkbox"],summary')&&(e.shiftKey||e.ctrlKey||e.metaKey||e.altKey)){
        e.preventDefault();cancelGestures();return;
    }
    if(pickerKey(e))return;
    if(e.key==='Tab'){fromPad=false;cancelGestures();}
    if(e.key==='Escape'&&page==='routines'&&runStatus?.active&&!dom.dialog.open){e.preventDefault();if(!e.repeat)actions.routineStop().catch(report);return;}
    if(e.key==='Escape'&&page==='peer'&&peerActive()&&!dom.dialog.open){
        e.preventDefault();if(!e.repeat)actions.peerStop().catch(report);return;
    }
    if(page==='cable'&&patch.active&&e.key==='Escape'&&!dom.dialog.open){
        e.preventDefault();if(!e.repeat)actions.stopCable().catch(report);return;
    }
    if(pointerKey(e,true)||playerKey(e,true)||peerKey(e,true))return;
    const logical=e.key==='Enter'?'ok':keyMap[e.code];
    if((pendingTap&&logical!==pendingTap.key)||(pressed&&pressed.key!==logical))cancelGestures();
    if(!dom.dialog.open&&(e.ctrlKey||e.metaKey)&&e.key===','){e.preventDefault();go('settings');return;}
    if(observePractice(e,true))return;
    if(padFocus(e))return;
    if(e.target.matches('input,textarea,select,[contenteditable]')||e.isComposing||e.metaKey||e.ctrlKey||e.altKey||e.shiftKey){cancelGestures();return;}
    if(e.key==='Enter'){
        e.preventDefault();
        if(!e.repeat && !pressed)beginPress('ok');
        return;
    }
    if(dom.dialog.open||state.locked)return;
    const key=keyMap[e.code];
    if(key&&mapped(key)){
        e.preventDefault();
        if(!e.repeat&&!pressed)beginPress(key);
        return;
    }

    if(e.key==='Escape'){e.preventDefault();go('home');return;}

});
document.addEventListener('keyup',e=>{
    if(lockEdge(e,false))return;
    if(e.key==='Enter'&&(e.metaKey||e.altKey||e.ctrlKey||e.shiftKey)){cancelGestures();return;}
    if(state&&observePractice(e,false))return;
    if(state&&(pointerKey(e,false)||playerKey(e,false)||peerKey(e,false)))return;
    if(pressed && (keyMap[e.code]===pressed.key || (e.key==='Enter'&&pressed.key==='ok'))){
        const saved=pressed;pressed=null;e.preventDefault();
        if(!sameFocus(saved))return;
        if(!dom.dialog.open&&!state.locked&&!saved.button.matches('select,input[type="checkbox"],summary')&&!saved.button.closest('#rail')&&mapped(saved.key))resolveGesture(saved);
        else releaseControl(saved);
        return;
    }

});
window.addEventListener('blur',()=>{
    holdStamp=null;clearTimeout(unlockTimer);endPicker();focusCycle++;contextVersion++;
    if(dom.dialog.open&&!$('#routineSteps')&&!$('#svcName')&&!$('#taskRef')&&!$('#promptTitle')&&!$('#takeBody'))dismiss();
    leaveLayer();keySource=null;keyScope='global';
    peerPress=null;
    deckPress=null;pointPress=null;
    if(page==='pointer'&&dom.dialog.open)dismiss();
    if(page==='players'&&dom.dialog.open)dismiss();
    if(rewritePermit||linkConfirmation||patchConfirmation||routinePreview||peerReview||peerConfirm||peerActive()&&dom.dialog.open){peerConfirm='';dismiss();}
    cancelGestures();
    if(dom.dialog.open&&($('#practice')||taskPreview))dismiss();
    if(page==='agents'&&board?.items.some(t=>t.scope))abortTask();
    if(state?.private){clearRoutines();contextVersion++;dismiss();dom.dialog.replaceChildren();state.draft='';if($('#editor'))$('#editor').value='';api('private_clear').then(v=>{if(state.private)state.edit=v.edit;}).catch(()=>{});}
});
(async()=>{
    const res=await native('snapshot');state=res.data;
    keySource=(await api('key_profile').catch(()=>null))?.profile||null;
    shortcut=(await api('shortcut_state').catch(()=>null))?.value||'off';
    device=await api('device').catch(()=>({}));
    go(res.page||'home');
    const ready=typeof checkLocalView==='function'?await checkLocalView():Boolean($('#rail nav')&&$('h1'));
    window.ipc.postMessage(JSON.stringify({seq:++seq,type:'mounted',ready}));
})().catch(e=>{if(typeof checkLocalView==='function')window.ipc.postMessage(JSON.stringify({seq:++seq,type:'failed_test',step:e.message}));dom.page.innerHTML=empty('warn','未能打开工作区',e.message,btn('reload','重新检查','refresh'));});
