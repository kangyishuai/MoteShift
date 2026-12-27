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
let state=null,device={},page='home',chosen='ok',tab='general',installed={},activeView=0,seq=0,noticeTimer,queuedDraft;
let contextVersion=0,userEdit=0,locking=false;
let voiceStatus={phase:'idle'},lastFocus=null,dialogCommit=null;
// Keep the visible message. Only the synthetic checks use the category.
class BridgeFailure extends Error {
    constructor(kind,id,message){super(message);this.kind=kind;this.id=id;}
}
const calls=new Map();
const urgentAudio=new Map();
function native(type,data={}){
    const key=type==='peer_letter_drop'?data.approval:type==='voice_unlist'?data.list:type==='voice_cancel'?data.job:['live_drop','editor_drop','battery_drop','soundcheck_drop','equipment_drop','dictionary_drop','hotwords_drop','voice_offer_drop','restore_drop','switch_drop','peer_decline','segments_drop','history_drop','prompt_drop'].includes(type)?data.token:['task_command_drop','task_window_drop','task_open_drop'].includes(type)?data.owner:null;
    if(!key)return postNative(type,data,false);
    const id=type+'-'+key;
    if(urgentAudio.has(id))return urgentAudio.get(id);
    const reply=postNative(type,data,true);
    urgentAudio.set(id,reply);
    const release=()=>urgentAudio.delete(id);
    reply.then(release,release);
    return reply;
}
const postNative=(type,data,retire)=>new Promise((resolve,reject)=>{
    if(!window.ipc){reject(new Error('请在轻遥客户端中打开'));return;}
    const urgent=['lock','private','emergency','voice_unlist','live_drop','editor_drop','battery_drop','soundcheck_drop','equipment_drop','dictionary_drop','hotwords_drop','voice_offer_drop','restore_drop','switch_drop','peer_decline','segments_drop','history_drop','prompt_drop','tts_unlist','tts_drop','ime_drop','voice_cancel','voice_discard','destination_cancel','diagnostic_drop','update_drop','speech_stop','service_stop','vault_remove','cable_stop','pointer_stop','player_stop','routine_stop','practice_stop','task_command_drop','task_window_drop','task_open_drop','task_abort','task_watch_cancel','task_watch_stop','task_watch_end','peer_stop_letter','peer_letter_drop','peer_stop'].includes(type);
    if(!retire&&!['practice_stop','routine_stop','player_stop','speech_stop','emergency','lock','task_abort'].includes(type)&&calls.size>=(urgent?32:24)){reject(new Error('正在处理之前的操作，请稍后重试'));return;}
    const id=++seq,timeout=setTimeout(()=>{calls.delete(id);reject(new BridgeFailure('timeout',id,'请求未收到回执，请核对状态。'));},retire?3500:['practice_summary','soundcheck_prepare','soundcheck_confirm','voice_adopt','voice_group_adopt','undo_draft','clear_draft','private_erase','correct_apply','draft_check','draft','save','private','resident_save','resident_status','task_open_prepare','task_open_confirm','segments_review','segments_apply','voice_state','peer_letter_review','peer_adopt','peer_discard','peer_state','peer_stop_letter','peer_preview','peer_confirm','peer_review','peer_receive','peer_select','peer_stop','peer_forget','peer_record','peer_prepare','peer_pair','peer_invite','peer_exchange','peer_trust','peer_offer','peer_collect','cable_plan','cable_state','cable_start','cable_link','cable_list','cable_network','cable_stop','cable_dismiss'].includes(type)?6000:type.startsWith('history_')||type.startsWith('prompt_')?8000:['pointer_list','pointer_action','pointer_stop'].includes(type)?5500:type==='backup_export'?195000:['switch_list','switch_focus','restore_preview','restore_page','restore_review','restore_apply','recognizer_point'].includes(type)?8000:['voice_offer','voice_handoff','voice_start','voice_retry','voice_retake'].includes(type)?12000:120000);
    calls.set(id,{resolve,reject,timeout});
    window.ipc.postMessage(JSON.stringify({...data,inventory:inventoryVersion.toString(),type,seq:id}));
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
        if(payload.soundStopUnknown===true&&payload.data?.locked===false&&payload.data.private===false)
            rememberSoundWarning();
        if(payload.error)call.reject(new BridgeFailure('refused',payload.seq,payload.error));
        else{
            if(payload.data?.locked===true){
                const version=numberStamp(payload.data.inventory);
                if(version!=null&&version>inventoryVersion)inventoryChanged({generation:payload.data.inventory},true);
            }
            call.resolve({data:payload.data,page:payload.page});
        }
        return;
    }
    if(payload.type==='historyEnded'||payload.type==='historyChecked'){historyNotice(payload);return;}
    if(payload.type==='inventoryChange'){inventoryChanged(payload);return;}
    if(payload.type==='editorReview'||payload.type==='editorDone'){editorNotice(payload);return;}
    if(payload.type==='soundStopUnknown'){rememberSoundWarning();return;}
    if(payload.type==='soundcheck'){soundEvent(payload);return;}
    if(payload.type==='audioReport'){equipmentReply(payload);return;}
    if(payload.type==='checked'){checkReply(payload);return;}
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
        acceptWipe(payload);return;
    }
    if(payload.type==='peer')peerState(payload);
    if(payload.type==='peerStep')peerNavigate(payload.token).catch(report);
    if(payload.type==='livePulse'){liveHeartbeat(payload);return;}
    if(payload.type==='voice')voiceEvent(payload);
    if(payload.type==='tasksRefresh'&&state&&!state.locked&&!state.private){
        if(payload.message)notify(payload.message);
        if(commandPanel?.stage==='waiting')fetchCommandReview(commandPanel);
        loadBoard().catch(report);
        if(page!=='agents')api('snapshot').then(d=>{if(!state.locked&&!state.private){state.blocked=d.blocked;renderRail();}}).catch(report);
    }
};
async function api(type,data){
    if(type==='draft')data={...data,editorView:state.editorView,wipe:state.wipe,turn:String(++draftTurn)};
    const sheetAtStart=type==='snapshot'?templateSheet:null,turnAtStart=sheetAtStart?.serial;
    const value=(await native(type,data)).data;
    if(type==='snapshot'&&(templateSheet||templateSync)){
        if(protectHistory(value))return value;
        const sheet=templateSheet;
        if(sheet&&sheet===sheetAtStart&&sheet.serial===turnAtStart&&!sheet.writing&&sheet.step!=='paused'&&
            (!value||value.revision!==sheet.revision||value.edit!==sheet.edit)){
            dismiss();notify('输入或配置已变化，请重新核对模板。',true);
        }
    }
    if(type==='snapshot'&&historySheet&&!protectHistory(value)&&
        (!value||value.edit!==historySheet.edit||value.revision!==historySheet.revision))expireHistory(historySheet);
    return value;
}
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
function confirmDialog(name,body,accept,run,destructive=false,owner=null){
    if(windowMenu?.review)dropWindowPrompt();
    if(templateSheet&&owner!=='prompts')closeTemplate();
    if(historySheet&&owner!=='history')closeHistory();
    if(restoreView&&owner!=='restore')dropRestore();
    cancelPendingVoice();clearWordConsent();
    if(rehearsal&&owner!=='rehearsal')endRehearsal();
    if(outgoingView&&owner!=='outbound')cancelTransfer();
    if(letterView&&owner!=='letter')closeLetter();
    if(cleanupView&&owner!=='cleanup')closeCleanup();
    if(appOpening&&owner!=='open-app')cancelOpening();
    if(taskWindow&&owner!=='task-window')forgetTaskWindow();
    if(inventoryFollow&&owner!=='inventory')endInventory();
    if(batterySheet&&owner!=='battery')closeBattery();
    if(soundPanel&&owner!=='soundcheck')closeSound();
    if(editorShare&&owner!=='editor')clearEditorShare();
    if(commandPanel&&owner!=='command')closeCommand();
    if(correctionPermit)dropCorrection();
    if((livePrompt||liveOwner)&&owner!=='stream')leaveLive();
    if(inputSession&&inputSession!==owner)endInput();
    if((computerPanel||micSheet)&&owner!=='mic')closeComputer();
    if((outputJob||speechPreview)&&owner!=='speech')dropSpeech();
    cancelGestures();if(!dom.dialog.open)lastFocus=document.activeElement;
    dialogCommit=run;
    dom.dialog.innerHTML='<div class="dialog-body"><div class="spread"><h2 id="dialogTitle">'+h(name)+'</h2>'+btn('dismiss','','close','square quiet','aria-label="关闭"')+'</div><div class="stack">'+body+'<p role="alert" class="badtext" id="modalError"></p></div><div class="actions end">'+btn('dismiss',accept?'取消':'关闭')+(accept?btn('accept',accept,'',destructive?'danger':'primary'):'')+'</div></div>';
    dom.dialog.setAttribute('aria-labelledby','dialogTitle');
    if(!dom.dialog.open)dom.dialog.showModal();
    newDialogFocus();
}
function dismiss(){closeTemplate();closeHistory();dropWindowPrompt();dropRestore();cancelPendingVoice();clearWordConsent();discardWords();dropEquipment();if(rehearsal)endRehearsal();if(outgoingView)cancelTransfer();if(letterView)closeLetter();if(cleanupView)closeCleanup();if(appOpening)cancelOpening();if(taskWindow)forgetTaskWindow();if(batterySheet)closeBattery();if(soundPanel)closeSound();if(editorShare)clearEditorShare();if(commandPanel)closeCommand();if(correctionPermit)dropCorrection();if(livePrompt)closeLivePrompt();if(computerPanel||micSheet)closeComputer();if(outputJob||speechPreview)dropSpeech();if(inputSession)endInput();if(dom.dialog.open)dom.dialog.close();dialogCommit=null;}
dom.dialog.addEventListener('cancel',()=>{closeTemplate();closeHistory();dropWindowPrompt();dropRestore();cancelPendingVoice();clearWordConsent();discardWords();dropEquipment();if(rehearsal)endRehearsal();if(outgoingView)cancelTransfer();if(letterView)closeLetter();if(cleanupView)closeCleanup();if(appOpening)cancelOpening();if(taskWindow)forgetTaskWindow();if(batterySheet)closeBattery();if(soundPanel)closeSound();if(editorShare)clearEditorShare();if(commandPanel)closeCommand();if(correctionPermit)dropCorrection();if(livePrompt)closeLivePrompt();if(computerPanel||micSheet)closeComputer();if(outputJob||speechPreview)dropSpeech();if(inputSession)endInput();});
dom.dialog.addEventListener('close',()=>{
    if(dom.dialog.open)return;
    closeTemplate();closeHistory();dropWindowPrompt();dropRestore();cancelPendingVoice();clearWordConsent();discardWords();forgetFlowSheet();dropEquipment();
    if(rehearsal)endRehearsal();if(outgoingView)cancelTransfer();if(letterView)closeLetter();if(cleanupView)closeCleanup();if(appOpening)cancelOpening();if(taskWindow)forgetTaskWindow();if(batterySheet)closeBattery();if(soundPanel)closeSound();if(editorShare)clearEditorShare();
    if(commandPanel)closeCommand();
    if(livePrompt)closeLivePrompt();
    focusCycle++;cancelGestures();
    if(computerPanel||micSheet)closeComputer();
    dropCorrection();dropSpeech();endInput();discardQuestions();dropRewrite();dropReport();stopVersionCheck();patchConfirmation=false;
    if(linkConfirmation){const grant=linkConfirmation;linkConfirmation=null;api('cable_dismiss',{grant}).catch(()=>{});}
    routineEdit=null;
    if(routinePreview){routinePreview=null;api('routine_stop').catch(()=>{});}
    if(taskPreview)abortTask();
    releaseWindowList();clearDestinationReview();cancelWatch();
    taskLinkCloseDialog();
    if(peerReview){const grant=peerReview;peerReview='';peerApi('cancel_review',{grant}).catch(()=>{});}
    closePractice();dom.dialog.replaceChildren();dialogCommit=null;
    if(letterPending)queueMicrotask(checkLetter);
    if(cleanupRead)queueMicrotask(checkCleanup);
    if(templateSync)queueMicrotask(syncTemplate);
    if(pendingRecall)queueMicrotask(syncRecalled);
    if(reconciliation)queueMicrotask(reconcileEditor);
    if(privateDraftCheck)queueMicrotask(checkPrivateInput);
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
    discardKeyEdits();endInventory();clearReading();
    lastBindings=null;rememberedRange=null;manualCaret=null;badSelection=null;forgetDraftRecovery();leaveLive();contextVersion++;dismiss();cancelGestures();
    templateSync=null;pendingRecall=null;restorePending=null;restoreAttempt++;wordBrowser=null;pendingWords=null;activeView++;endWindowList();voiceStatus={phase:'idle'};hideBattery();delete actions.restoreText;
    leaveCable();leavePointer();leavePlayers();clearRoutines();leaveLayer();keySource=null;peerClear();clearTasks();state.locked=true;state.draft='';
    render();
}
function render(){
    trimKeyChanges();
    if($('#keyEditSheet')&&dom.dialog.open&&(state.locked||state.private||!keyChanges.size))dismiss();
    if(soundPanel&&!soundVisible(soundPanel)){closeSound();if($('#soundPanel'))dismiss();}
    if(state?.private||state?.locked){closeCleanup();cleanupRead=null;if(reconciliation)forgetDraftRecovery();pendingRecall=null;restorePending=null;restoreReload=false;}
    if(templateSheet&&(state.private||state.locked||state.revision!==templateSheet.revision||state.edit!==templateSheet.edit))dismiss();
    if(historySheet&&!historyCurrent(historySheet))dismiss();
    if(restoreView&&!restoreLive(restoreView))dismiss();
    if(equipment&&!equipmentCurrent(equipment))closeEquipment();
    if(wordSheet&&!validSheet(wordSheet))dismiss();
    if(flowLibrary&&!workflowValid(flowLibrary))dismiss();
    if(rehearsal&&!trialValid())dismiss();
    endPicker();
    const routeEdit=rememberRoute();
    const oldField=$('#editor'),previous=oldField?{value:oldField.value,start:oldField.selectionStart,end:oldField.selectionEnd}:null;
    cancelGestures();appearance();renderRail();
    if(privacySwitch||clearingPreferences()&&page!=='settings'){
        dom.page.innerHTML='<div id="waitingPrivacy" class="wrap" role="status">'+empty('lock','正在核对隐私设置','完成后会在这里显示最新内容。现在仍可以返回设置。')+'</div>';
        return;
    }
    let inner=locking?empty('lock','正在请求停止','等待本机确认，请勿继续操作。'):state.locked?empty('lock','轻遥已锁定','自定义动作和录音已暂停。系统仍可能响应遥控器原键。',lockedHelp()):
        ({home,remote,windows,agents,voice,settings,peer,routines,players,pointer,cable})[page]();
    dom.page.innerHTML='<div class="wrap">'+soundWarningBanner()+peerBanner()+layerMark()+inner+'</div>';
    if(!state.locked&&page==='agents'){paintTasks();bindLaunchRows();}
    if(!state.locked&&page==='pointer')bindWindowRows($$('#page [data-action=pointChoose]'),pointing.windows,'id');
    if(!state.locked&&page==='peer'){
        bindWindowRows($$('#page [data-action=chooseWindow]'),peers.choices,'pos',true);
        restoreRoute(routeEdit);
    }
    if(!state.locked&&page==='home')bindHomeHints();
    if(!state.locked&&page==='remote'){paintInventory();paintKeyChanges(true);freezeKeyInputs();}
    if(!state.locked && page==='windows')renderWindows();
    if(!state.locked&&page==='voice'){paintReading();restoreEditor(previous);if(cleanupRead)paintCleanupCheck();}
}
function go(key){
    if(!Object.hasOwn(pages,key))return;
    if(key!==page)wordBrowser=null;
    leaveTaskLink(key);
    endInventory();
    if(inputSession)endInput();
    if(page==='voice'){clearReading();rememberRange();leaveFlowPage();leaveLive();}
    if(page==='cable')leaveCable();
    if(page==='pointer')leavePointer();
    if(page==='players')leavePlayers();
    if(page==='routines')routineExit();
    if(page==='voice'&&key!=='voice'){
        dropSpeech();api('speech_stop').catch(()=>{});
    }
    if(page==='voice'&&key!=='voice'&&(voiceStatus.group||voiceStatus.destination?.bound||destinationReview))api('voice_leave').then(voiceEvent).catch(report);
    if(page==='voice'&&key!=='voice'&&!voiceStatus.live&&voiceStatus.phase!=='idle'){api('voice_cancel',{job:voiceStatus.job}).then(voiceEvent).catch(report);}
    if(page==='windows')endWindowList();
    if(page==='peer'&&key!=='peer')leavePeerHandshake();
    if(page==='agents'){if(key!==page)abortTask();clearTasks(true);}
    cancelGestures();
    dismiss();page=key;activeView++;
    if(page==='agents')installed={};
    render();dom.page.scrollTop=0;dom.page.focus({preventScroll:true});
    if(state.locked||privacySwitch||clearingPreferences())return;
    if(page==='voice'||page==='agents')syncTemplate();
    if(page==='voice'&&state.private)void checkPrivateInput();
    if(page==='voice'&&!state.private){syncRecalled();void reconcileEditor();if(cleanupRead)void checkCleanup();else api('voice_state').then(voiceEvent).catch(report);}
    if(page==='remote'&&!state.private)api('voice_state').then(voiceEvent).catch(report);
    if(page==='windows')listWindows().catch(report);
    if(page==='peer'&&peerReady()&&!connectionPending){
        if(letterPending)void checkLetter();else peerDo('state').catch(report);
        if(reconciliation?.query.operation==='peer_adopt')void reconcileEditor();
    }
    if(page==='cable')resumeCable();
    if(page==='routines')listRoutines().catch(report);
    if(page==='agents'&&!state.private){apps().catch(report);loadBoard().catch(report);remindOpening();}
}
let refreshCycle=0;
async function refresh(){
    const cycle=++refreshCycle,ctx=contextVersion,edit=userEdit,view=activeView,route=page,section=tab;
    const next=await api('snapshot');
    const protectedView=next.locked||next.private&&!state?.private;
    const current=()=>cycle===refreshCycle&&!locking&&ctx===contextVersion&&
        (protectedView||edit===userEdit&&view===activeView&&route===page&&(route!=='settings'||section===tab));
    if(!current())return false;
    const checked=protectedView?{}:await api('device').catch(()=>({}));
    if(!current())return false;
    if((privacySwitch||clearingPreferences())&&!protectedView)return false;
    const same=state&&state.editorView===next.editorView&&state.private===next.private&&!next.locked&&!state.locked;
    const fields=same&&!next.private?settingsEdits(state.preferences):null;
    if(!same)forgetDraftRecovery();
    restoreReload=false;state=next;acceptInventory(checked);
    render();restoreSettingsEdits(fields);
    return true;
}
function hardwareBadge(){
    if(deviceKind(device)==='changed')return page==='remote'&&!state.private&&!state.locked?
        btn('checkInventory','核对连接','refresh','chip')+badge('需要复查','warn'):badge('需要复查','warn');
    if(deviceKind(device)==='single')return badge('已检测到设备','good');
    return badge(deviceKind(device)==='multiple'?'有多个候选':deviceKind(device)==='absent'?'未连接':'等待核对',deviceKind(device)==='multiple'?'warn':'');
}
function home(){
    const p=state.preferences;
    const kind=deviceKind(device);
    const heading=guideLabels[kind];
    const tagline=guideTips[kind];
    return title('主页','当前控制 '+hostName(),btn('reload','重新检查','refresh','quiet')+btn(state.enforced?'privacySettings':'private',state.enforced?'私密清单生效中':state.private?'退出隐私模式':'隐私模式','lock',state.private?'primary':''))+
        (state.monitored===false&&state.capture?'<p class="alert">会话保护未就绪。离开前请手动锁定轻遥，点「重新检查」可再试。</p>':'')+
        '<div class="gridhome"><div class="stack"><section class="panel hero"><svg aria-hidden="true" class="wash" viewBox="0 0 240 240" fill="none" stroke="currentColor"><circle cx="119" cy="119" r="115"/><circle cx="119" cy="119" r="83"/><circle cx="119" cy="119" r="53"/><path d="M119 0v23m0 194v23M0 119h23m194 0h23"/></svg>'+
        badge('RC003  ·  '+(kind==='single'?'已检测到':'蓝牙设备'),kind==='single'?'good':'')+'<h2>'+heading+'</h2><p>'+tagline+'</p><div class="actions">'+
        (kind==='changed'?btn('reload','核对连接','refresh','primary'):kind==='single'?btn('practice','练习按键','remote','primary'):btn('help','蓝牙配对','bluetooth','primary','data-key="pairing"'))+
        pairHelpButton()+btn('guide','使用前检查','info')+btn('compact','轻面板','windows','quiet',state.private?'disabled':'')+'</div></section>'+
        '<section class="panel"><h2>常用操作</h2>'+row('go','windows','切换窗口','浏览本机运行中的应用和窗口','data-page="windows"','blue')+
        row('go','voice','语音草稿',workflowOptions[p.workflow]+' · '+modeNames[p.boundary],'data-page="voice"')+
        row('go','agents','助手待办',state.blocked.length?state.blocked.length+' 项待核对':'打开常用助手或整理提示词','data-page="agents"','violet')+'</section>'+
        '<section class="panel"><div class="spread"><h2>当前草稿</h2>'+jump('voice',state.draft?'继续编辑':'新建草稿')+'</div><p class="small">'+
        h(state.private?'隐私模式下不显示摘要':reconciliation?.query.operation==='clear_draft'?'清空结果待核对，请回语音草稿查看。':state.draft?state.draft.slice(0,92):'这里会保留本次使用中的文字。')+'</p></section></div>'+
        '<section class="panel"><div class="spread"><h2>遥控器</h2>'+hardwareBadge()+'</div>'+handset()+
        '<div class="keyhelp" id="homeKeyHelp"><h3></h3><p></p>'+jump('remote','编辑键位')+'</div></section></div>';
}
function remote(){
    const p=state.preferences;
    return title('遥控器','轻按图上的位置查看键位。系统原键可能仍有作用。',btn('soundCheck','本地试音','voice','',state.private||!state.monitored?'disabled':'')+btn('rehearse','屏幕演练','remote','',state.private?'disabled':'')+btn('practice','练习按键','play','primary'))+
    '<div class="cols remote-detail"><section class="panel stack"><div class="spread"><h2 id="currentPosition">'+h(positionNames[chosen])+'</h2>'+badge('前台面板')+'</div>'+
    '<div id="keyChanges" class="key-changes" hidden></div>'+keyEditor()+
    '<div class="split"></div><div class="line">'+field('双击间隔（毫秒）',input('double',p.double_ms,'','type="number" min="150" max="500"'))+field('长按阈值（毫秒）',input('hold',p.hold_ms,'','type="number" min="300" max="1500"'))+'</div>'+
    btn('timing','保存按压时长','','',state.private?'disabled':'')+'</section><section class="panel"><div class="spread"><h2>RC003</h2><span id="remoteBadge">'+hardwareBadge()+'</span></div>'+handset()+
    '<div class="keyhelp"><p id="battery" role="status" class="small">'+h(batteryText())+'</p><div class="actions">'+
        btn('viewBattery','查看电量','refresh','',state.private||batterySheet?'disabled':'')+jump('settings','检查权限')+'</div></div>'+inventoryPanel()+'</section></div>';
}
async function apps(){
    const gen=activeView,turn=++appRead,ctx=contextVersion,rev=state.revision;
    if(page!=='agents'||state.locked||state.private)return;
    const data=await api('apps').catch(()=>null);
    if(turn!==appRead||gen!==activeView||ctx!==contextVersion||rev!==state.revision||state.private||state.locked||page!=='agents')return;
    installed=data?.installed||{};
    if($('#agentLaunchers')){$('#agentLaunchers').innerHTML=agentLaunchers();bindLaunchRows();}
    if(dom.dialog.open&&$('#openIdentity')){
        const b=dom.dialog.querySelector('[data-action=taskOpen]');
        const source=launchRows.get(b);
        if(source)b.disabled=installed[source.choice.app]!==true;
    }
}
function agentLaunchers(){
    if(state.private)return '<p>隐私模式暂停查看和打开助手。</p>';
    return Object.entries(openNames()).map(([k,v])=>
        row('launch','agents',v,installed[k]?'核对并打开应用':'未找到或不可用','data-key="'+k+'" '+(installed[k]?'':'disabled'),'violet')).join('');
}

function agents(){
    return title('助手','先找到正在等你的会话，再决定下一步。',btn('promptNew','新建提示词','plus','',state.private?'disabled':''))+
        '<p role="status" class="'+(appUncertain?'alert':'tip')+'" id="openOutcome" '+(appOutcome&&!state.private?'':'hidden')+'>'+h(state.private?'':appOutcome)+'</p>'+
        '<section id="taskArea" class="panel">'+taskRows()+'</section><div class="spacer"></div>'+
        '<div class="cols"><section class="panel"><div class="spread"><h2>本机应用</h2>'+
        btn('reloadApps','刷新','refresh','quiet chip',state.private?'disabled':'')+'</div>'+
        '<div id="agentLaunchers">'+agentLaunchers()+'</div></section>'+
        '<div class="stack">'+promptPanel()+'</div></div>';
}
function voice(){
    const p=state.preferences;
    const live=liveControls(),excerpt=liveView();
    return title('语音草稿','确认内容后再复制或改投。听写不会执行命令。',jump('cable','声音转接')+btn('history','历史','history','',state.private?'disabled':'')+btn('services','服务','settings'))+
        '<div class="stack"><section class="panel stack"><div class="voicebar">'+tile('wave')+'<div class="body"><h2 id="captureState">'+
        h(voiceStatus.label||'等待开始')+'</h2><div class="small" id="captureRoute">'+h(audioRoute())+'</div><div class="level"><i id="level" style="width:0"></i></div></div>'+
        '<div class="actions" id="captureButtons">'+mediaButtons()+'</div></div>'+
        '<div id="readingCheck" role="status" hidden></div>'+
        '<div id="liveControls" '+(live?'':'hidden')+'>'+live+'</div>'+
        '<div id="liveExcerpt" '+(excerpt?'':'hidden')+'>'+excerpt+'</div>'+
        '<div id="returnTarget">'+destinationTile()+'</div>'+
        '<div id="grouping">'+grouping()+'</div>'+
        '<div class="cols">'+workflowPicker()+field('处理范围',select('boundary',modeNames,p.boundary))+'</div>'+
        (state.private?'<div class="alert">隐私模式已打开。暂停收音、外发、复制和历史记录。</div>':'')+'</section>'+
        '<div id="segmentCheck" role="status" hidden></div>'+
        '<div id="segments" '+(hasSegments()?'':'hidden')+'>'+mediaRows()+'</div>'+
        '<section class="panel stack"><div class="spread"><h2>编辑草稿</h2><div class="actions"><span id="charCount" class="small">'+[...pendingText()].length+' 字</span>'+btn('startInput','用已有输入法','edit','chip',state.private?'disabled':'')+'</div></div>'+
        '<div id="draftStatus" role="status" '+(reconciliation||privateCheckNotice()?'':'hidden')+'>'+draftNotice()+'</div>'+
        area('editor',pendingText(),'可以在这里手动输入，或接收听写结果…','class="editor" aria-label="编辑草稿"')+
        '<p class="small" id="selectionSize"></p>'+
        '<div class="actions">'+workflowControl()+
        btn('promptLibrary','提示词','note','quiet',state.private?'disabled':'')+
        btn('remember','保存历史','history','quiet',state.private?'disabled':'')+
        '<span class="grow"></span>'+btn('commandOnce','作为口令','bolt','quiet',state.private?'disabled':'')+btn('undoDraft','撤回采用','back','quiet','id="undoDraft"'+(state.undo?'':' hidden disabled'))+btn('clear','清空','','quiet')+btn('copy','复制文字','copy','primary',state.private?'disabled':'')+'</div>'+
        '<div id="narration">'+narrationControls()+'</div>'+
        '<div class="small" id="draftHint">'+h(p.history_minutes?'只有手动保存才写入历史。':'未启用历史记录。退出轻遥后将清空本次草稿。')+'</div></section></div>';
}
function residentSetting(){
    const next=state.nextLight;
    const label=state.single?'单进程运行':state.light?'轻量常驻':'普通常驻';
    const note=typeof next!=='boolean'?'启动标记无法识别，请核对设置。原文件已保留。':
        next!==state.light||state.single?'完全退出后正常打开，将使用'+(next?'轻量':'普通')+'常驻。':
        (state.light?'空闲时立即释放工作区进程。下次打开会多等一会儿。':
            '空闲时保留工作区进程 3 秒，方便马上返回。之后仅保留菜单栏或托盘。')+
        '有草稿、录音片段或已启用的快捷键时会保留工作区。';
    return '<section id="residentSetting" class="panel"><div class="spread"><h2>关窗后</h2>'+badge(label)+'</div>'+
      '<p class="small">'+h(note)+'</p>'+
      (typeof next==='boolean'?'<div class="actions end">'+btn('residence',next?'下次用普通模式':'下次用轻量模式','','chip',state.private?'disabled':'')+'</div>':'')+
      '<div class="row"><span class="body"><b>结束本次使用</b><small>退出前请处理没有保存的草稿。</small></span>'+btn('quitDesktop','退出轻遥','','chip')+'</div></section>';
}
function settings(){
    settingsRender++;settingsRevision=state.revision;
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
          residentSetting()+keySettings()+'<section class="panel"><div class="spread"><h2>权限与设备</h2><div class="actions">'+btn('guide','使用前检查','info','chip')+btn('reload','重新检查','refresh','textbtn')+'</div></div>'+runningBuild()+
          '<p class="small">'+(state.monitored?'已接入系统休眠和会话切换通知。收到通知将停止操作并锁定轻遥。':'未确认系统休眠通知。离开前请手动锁定轻遥。')+'</p>'+
          [['pairing','设备配对'],...(state.platform==='macos'?[['bluetooth','蓝牙服务']]:[]),['read','读取遥控器'],['accessibility','按窗口定位'],['microphone','电脑麦克风']].map(([key,t])=>
           '<div class="row"><span class="body"><b>'+t+'</b><small'+(key==='pairing'?' id="pairStatus"':'')+'>'+h(key==='pairing'?guideLabels[deviceKind(device)]:state.platform==='windows'&&key==='read'?'前台原始输入，需单独核对':state.platform==='windows'&&key==='accessibility'?'权限级别未检测，部分窗口受限':deviceAccessLabel(device,key))+'</small></span>'+
           (state.platform==='windows'&&['read','accessibility'].includes(key)?badge('无需设置'):btn('help','系统设置','right','textbtn','data-key="'+key+'"'))+'</div>').join('')+
          (state.platform==='macos'&&!state.private?'<div class="row"><span class="body"><b>找不到这份轻遥？</b><small>在访达中选中当前运行的应用。可把它拖入系统输入监控列表，授权由你确认。</small></span>'+
              btn('help','在访达中显示','folder','textbtn','data-key="show_app"')+'</div>':'')+'</section>';
    }else if(tab==='service'){
        body=serviceList(p)+
          '<section class="panel stack"><h2>自定义整理</h2>'+field('提示词',area('customPrompt',p.custom_prompt,'仅改写表达，保留单位和数值。'))+
          '<div class="actions end">'+btn('workflowSave','保存提示词','check','primary')+'</div></section>';
    }else if(tab==='terms'){
        body=wordPanel();
    }else if(tab==='privacy'){
        body='<section class="panel stack"><h2>隐私与留存</h2>'+field('本机历史保留',select('retention',{0:'关闭',5:'5 分钟',30:'半小时',1440:'1 天',10080:'7 天'},p.history_minutes))+
        field('私密应用（每行一个应用标识）',area('privateApps',p.private_apps.join('\n'),'应用标识或可执行文件名'))+
        '<p class="small">变更私密清单会清空草稿、片段和历史。缩短或关闭留存会清空旧记录。备份不转移此授权。</p>'+
        '<div class="actions end">'+btn('privacySave','保存隐私选项','check','primary')+'</div></section>';
    }else{
        body='<div id="restoreRecovery"'+(restoreReload?'':' hidden')+'>'+restoreRecoveryPanel()+'</div>'+
        '<section class="panel"><h2>配置与诊断</h2>'+row('backup','download','导出配置','含词表、提示词和可迁移键位，请保存在可信位置',state.private?'disabled':'')+
        row('import','folder','导入配置','从 JSON 文件预览差异，只恢复选中的组',state.private?'disabled':'')+
        row('rollback','history','恢复上一版','查看最近快照与本机的差异，可按组恢复',state.private?'disabled':'')+
        row('diagnostics','info','诊断摘要',state.private?'隐私模式下暂停诊断':'查看收音、服务和草稿用时，预览后再保存',state.private?'disabled':'')+'</section>'+versionPanel();
    }
    return title('设置','更改只对当前用户生效。')+'<div class="stack">'+menu+body+'</div>';
}
const keyMap={ArrowUp:'up',ArrowDown:'down',ArrowLeft:'left',ArrowRight:'right',Enter:'ok',Escape:'back',Home:'home',ContextMenu:'menu',F5:'voice',AudioVolumeUp:'volumeUp',AudioVolumeDown:'volumeDown',Backquote:'tv'};
const actions={
    go:b=>go(b.dataset.page),reload:async()=>{if(await refresh())notify('已重新检查');},
    quitDesktop:()=>{
        const revision=state.revision;
        confirmDialog('退出轻遥','<p>未保存的草稿和录音会丢失。本次互联将结束，已发送的请求无法收回。</p>','停止并退出',()=>api('desktop_quit',{confirmed:true,revision}),true);
    },
    residence:chooseResidence,
    compact:()=>{
        const revision=state.revision;
        confirmDialog('打开前台轻面板','<p>收起主窗口，保留本机草稿。用方向键选择功能，松开 OK 后打开。</p><p class="small">离开面板后，原按键可能作用于别的窗口。关闭面板后可从菜单栏或托盘重新打开。</p>','打开轻面板',()=>api('compact_open',{confirmed:true,revision}));
    },
    dismiss,accept:async b=>{if(!dialogCommit||!b.isConnected||b.disabled||!dom.dialog.open)return;const current=dialogCommit;b.disabled=true;try{await current();if(dialogCommit===current)dismiss();}finally{if(b.isConnected&&dialogCommit===current)b.disabled=false;}},
    tab:b=>{tab=b.dataset.key;render();},
    key:b=>{
        if(!b.isConnected||b.disabled||savingKeyForm||!Object.hasOwn(positionNames,b.dataset.key))return;
        if(page==='remote'&&chosen===b.dataset.key)return;
        chosen=b.dataset.key;
        if(page==='home')go('remote');else render();
        $('#page .handset [data-key="'+chosen+'"]')?.focus({preventScroll:true});
    },
    reviewKeysPending:reviewKeyChanges,
    ...keyActions(),...rehearsalActions(),lock:async()=>{locking=true;cover();try{state=await api('lock');}catch(e){notify('未确认停止，请使用托盘急停',true);return;}finally{locking=false;}go('home');},
    unlock:()=>notify('按住 OK 再松开，轻按左键。也可从托盘解除口袋锁。'),
    private:choosePrivacy,
    ...switchActions(),
    equipmentSource:()=>audioSettings('general'),equipmentService:()=>audioSettings('service'),equipmentCable:()=>audioSettings('cable'),
    soundCheck:offerSound,guide:inspectGuide,guideNext,pairingHelp,help:b=>openSystemSetting(b.dataset.key),launch:openAssistant,reloadApps:apps,
    ...layerActions(),
    timing:()=>submitKeyChange('timing',()=>{
        const {double,hold}=keyTimings();
        return saveKeyPart('timing',()=>update({double_ms:double,hold_ms:hold}));
    }),
    generalSave:()=>update({theme:$('#theme').value,scale:Number($('#scale').value),microphone:$('#mic').value,reduce_motion:$('#motion').checked}),
    privacySave:()=>{
        const prefs=state.preferences,original=prefStamp();
        const history_minutes=Number($('#retention').value);
        const private_apps=$('#privateApps').value.split('\n').map(v=>v.trim()).filter(Boolean);
        const clear=JSON.stringify(prefs.private_apps)!==JSON.stringify(private_apps);
        const changes=clear?'更改私密应用清单会清空未保存的草稿、片段、待处理录音和历史，解除窗口绑定。需要保留的内容请先处理。':
            history_minutes<prefs.history_minutes?'缩短留存期限会清空原有历史记录。':'只调整今后的留存时限。';
        confirmDialog('应用隐私设置','<p>'+changes+'</p>',clear?'清空并保存':'确认保存',()=>{
            if(!prefCurrent(original)||!samePrefPage(original)||!prefDraftCurrent(original))throw Error('设置或草稿已变化，请重新确认');
            return save({...prefs,history_minutes,private_apps},clear);
        },clear);
    },
    ...hintActions(),...wordActions(),
    workflowSave:()=>update({custom_prompt:$('#customPrompt').value}),
    services:()=>{tab='service';go('settings');},
    ...flowActions(),...serviceActions(),addLive:()=>registerRealtime(),chooseLive,
    ...backupActions(),
    diagnostics:reviewReport,
    ...templateActions(),
    copy:async()=>{const span=editorSpan();await api('copy',{span});notify(span.selected?'已复制选区，未发送':'已复制全文，未发送');},
    clear:reviewClearDraft,checkPrivateDraft:checkPrivateInput,
    ...historyActions(),
    privacySettings:()=>{tab='privacy';go('settings');},
    correct:correctRange,reviewUp:()=>reviewPage(-1),reviewDown:()=>reviewPage(1),
    startInput,tapMic,offerEditor,viewBattery,checkInventory,followInventory,
    ...versionActions(),
    ...cableActions(),
    ...pointerActions(),
    ...playerActions(),
    ...routineActions(),
    ...peerActions(),
    ...modelActions(),
    ...formActions(),
    ...narrationActions(),
    ...taskActions(),
    ...segmentActions(),
    ...destinationActions(),...mediaActions()
};
document.addEventListener('click',e=>{
    const b=e.target.closest('button[data-action]');
    if(!b||b.disabled||shiftedTake(e,b))return;
    if(liveOwner&&b.dataset.action!=='cancelAudio')leaveLive();
    if((reconciliation||queuedDraft)&&['cleanSegments','compact','standby','promptLibrary','startInput','history','remember','clear','undoDraft','adopt','mergeGroup','peerPreview',
        'peerAdopt','offerEditor','commandOnce','correct','rewrite','destinationCopy','copy','read'].includes(b.dataset.action)){
        notify(queuedDraft?'正在保存输入，请稍后再操作。':'请先在语音草稿里核对上次修改。',true);return;
    }
    const action=actions[b.dataset.action];
    if(typeof action==='function')Promise.resolve().then(()=>action(b)).catch(report);
});
document.addEventListener('input',e=>{
    if(e.target.id==='double'||e.target.id==='hold')rememberKeyChoice(e.target);
    if(e.target.tagName!=='SELECT')routineChange(e.target);
    if(e.target.id==='query')renderWindows();
    if(page==='peer'&&e.target.id==='peerAddress')resetRouteGrants();
    if(e.target.id==='editor'){
        if(state.private&&(e.target.readOnly||privateDraftCheck?.wiping)){
            e.target.value=state.draft;return;
        }
        if(!fitsDraft(e.target.value)){
            const pos=e.target.selectionStart;
            e.target.value=draftText(pendingText());
            e.target.setSelectionRange(pos,pos);
            notify('草稿最多 64 KiB，不能含空字符。本次修改未保存，请缩短后重试。',true);
            return;
        }
        if(liveOwner)leaveLive();
        if(keepTyping(e.target))return;
        const before=state.draft,edit=state.edit;
        userEdit++;state.draft=e.target.value;selectionHint();
        if(edit)state.edit=String(BigInt(edit)+1n);
        $('#charCount').textContent=[...state.draft].length+' 字';
        state.undo=false;
        if($('#undoDraft')){$('#undoDraft').hidden=true;$('#undoDraft').disabled=true;}
        const v=userEdit,scope=contextVersion;
        const wasPrivate=state.private,life=draftLife,view=state.editorView,entered=wasPrivate?null:state.draft;
        // Keep only the newest private input number. A late failure must
        // never overwrite a later read or the independent focus-loss wipe.
        const pending=wasPrivate?beginPrivateEdit(v,life,view):trackInput(v);
        const current=()=>life===draftLife&&v===userEdit&&!state.locked&&state.editorView===view&&state.private===wasPrivate&&
            (!wasPrivate||privateDraftCheck===pending);
        const lost=()=>{
            if(!current()){finishInput(pending,v);return;}
            if(wasPrivate){
                pending.sending=false;paintDraftNotice();void checkPrivateInput();
                return;
            }
            lostInput(entered,edit,pending);
        };
        api('draft',{text:state.draft,before,edit}).then(info=>{
            if(!current()){finishInput(pending,v);return;}
            if(info?.edit!==String(BigInt(edit)+1n)){lost();return;}
            if(wasPrivate)privateDraftCheck=null;
            else finishInput(pending,v);
            if(scope===contextVersion&&voiceStatus.group)api('voice_state').then(voiceEvent).catch(report);
        }).catch(lost);
    }
});
document.addEventListener('change',e=>{
    if(e.target.tagName==='SELECT')routineChange(e.target);
    const id=e.target.id;
    if(id?.startsWith('bind-'))rememberKeyChoice(e.target);
    if(id==='keyScope'&&e.target.isConnected&&!e.target.disabled&&page==='remote'&&!savingKeyForm&&Object.hasOwn(scopes(),e.target.value)){
        keyScope=e.target.value;render();$('#keyScope')?.focus({preventScroll:true});return;
    }
    if(id==='pointSpeed')pointSpeed=Number(e.target.value);
    if(page==='peer'&&id==='peerLocal')resetRouteGrants();
    if(page==='cable'&&(id==='audioInitiator'||id==='remoteAudioOutput'))updateAudioRoute();
    if(id==='readingChoice'&&e.target===$('#readingChoice'))showReadingChoice(e.target);
    if(id==='dictionary'&&e.target.isConnected){paintWords(e.target.value);$('#dictionary')?.focus({preventScroll:true});}
    if(id==='printsAgree'){const b=$('[data-action="peerTrust"]');if(b)b.disabled=!e.target.checked;}
    if(id==='boundary'){
        const next=e.target.value;e.target.value=state.preferences.boundary;
        confirmDialog('更改处理范围','<p>将改为“'+h(modeNames[next])+'”。仅修改允许范围，不会主动发送内容。</p>','确认更改',()=>update({boundary:next}));
    }
});
let pressed=null,pendingTap=null,voiceHeld=false;
// One push-to-talk press may also produce F5 in this foreground view.
// Keep its release here even when capture ends between the two edges.
function voiceKey(e,down){
    if(e.code!=='F5'&&e.key!=='F5')return false;
    const captured=soundPanel||liveOwner||livePrompt||page==='cable'&&patch.active||
        page==='voice'&&voiceStatus.phase!=='idle'&&state?.preferences?.microphone==='remote';
    if(!captured&&(!voiceHeld||down&&!e.repeat)){voiceHeld=false;return false;}
    if(soundPanel&&!e.repeat)soundVoiceHint(down);
    voiceHeld=down;
    e.preventDefault();if(pressed?.key==='voice'||pendingTap?.key==='voice')cancelGestures();
    return true;
}
function beginPress(key,code=key){
    const previous=pendingTap;
    const double=previous&&previous.key===key&&previous.first.code===code&&sameFocus(previous.first)&&performance.now()<=previous.until;
    cancelGestures();
    const plan=pressPlan(key);
    pressed={cycle:focusCycle,button:document.activeElement,epoch:activeView,modal:dom.dialog.open,page,started:performance.now(),key,code,double,
        source:keySource?.activation,layer,revision:state.revision,hasHold:plan.hasHold,factoryTap:plan.factoryTap,intent:plan.intent};
}
function cancelGestures(){
    pressed=null;
    if(pendingTap)clearTimeout(pendingTap.timer);
    pendingTap=null;
}
function sameFocus(s){
    return document.hasFocus() && s.button.isConnected && s.epoch===activeView && s.cycle===focusCycle&&
        keySource?.activation===s.source&&layer===s.layer&&s.revision===state.revision&&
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
        moveWithin([...foregroundControls(),...visibleActions('#rail [aria-current=page]')],name==='next'?1:-1);
    }
}
function performGesture(s,gesture){
    if(!sameFocus(s)||state.locked||dom.dialog.open)return;
    if(gesture==='tap'&&s.factoryTap&&moveInPage(s.key))return;
    if(s.intent[gesture]!=='off')perform(s.intent[gesture],s);
}
function resolveGesture(s){
    const elapsed=performance.now()-s.started;
    const result=classifyRelease(s,elapsed,s.double,state.preferences.hold_ms);
    cancelGestures();
    if(result!=='wait'){performGesture(s,result);return;}
    const waiting={key:s.key,first:s,until:performance.now()+state.preferences.double_ms};
    pendingTap=waiting;
    waiting.timer=setTimeout(()=>{
        if(pendingTap!==waiting)return;
        pendingTap=null;
        if(!pressed)performGesture(s,'tap');
    },state.preferences.double_ms);
}
for(const op of ['copy','cut','dragstart'])document.addEventListener(op,e=>{
    if(state?.private||state?.locked){e.preventDefault();notify('当前状态不允许复制或拖出内容',true);}
},true);
// A menu key can open WebKit's Reload menu even if no DOM key pair
// arrives. A context-menu request alone never identifies an input source.
function keyTestDialog(){
    return dom.dialog.open&&!!dom.dialog.querySelector('#practice,#layoutTrial,#keyReportPreview');
}
// A contradictory logical key and physical code must not reach a button
// as Enter, or become an unrelated direction in the window column.
function rejectMenuConflict(e){
    const menu=e.code==='ContextMenu'||e.key==='ContextMenu';
    const shortcut=e.shiftKey&&(e.code==='F10'||e.key==='F10');
    if(!(menu||shortcut)||!keyTestDialog())return false;
    e.preventDefault();
    const compatible=value=>!value||value==='Unidentified'||value==='ContextMenu';
    if(!shortcut&&compatible(e.code)&&compatible(e.key))return false;
    if(e.type==='keyup')discardPracticeRelease(e.code);
    cancelGestures();
    return true;
}
function menuOnSelectedText(target,e){
    const selection=window.getSelection();
    if(!selection||selection.isCollapsed||!selection.containsNode(target,true))return false;
    if(!e.button&&!e.clientX&&!e.clientY){
        // A keyboard request has no pointer hit. A page containing the
        // selection is not itself a focused block of selected text.
        const anchor=selection.focusNode;
        const owner=anchor?.nodeType===Node.TEXT_NODE?anchor.parentElement:anchor;
        return target!==dom.page&&target===document.activeElement&&target===owner;
    }
    for(let i=0;i<selection.rangeCount;i++){
        const rects=selection.getRangeAt(i).getClientRects();
        for(const rect of rects)
            if(e.clientX>=rect.left&&e.clientX<rect.right&&e.clientY>=rect.top&&e.clientY<rect.bottom)return true;
    }
    return false;
}
document.addEventListener('contextmenu',e=>{
    if(state?.private||state?.locked){e.preventDefault();return;}
    if(keyTestDialog()){
        e.preventDefault();
        explainPracticeMenu();
        return;
    }
    // The remote's menu key may arrive solely as a context-menu request.
    // Preserve editing and selected text. An empty workspace menu can only
    // offer browser actions, including reload, not a remote command.
    const target=e.target;
    if(target instanceof Element){
        if(target.closest('textarea,input:not([type="checkbox"]),select,[contenteditable]'))return;
        if(menuOnSelectedText(target,e))return;
    }
    e.preventDefault();
},true);
document.addEventListener('keydown',e=>{
    if(!state)return;
    if(rejectMenuConflict(e))return;
    if(e.key==='Escape'&&e.repeat){e.preventDefault();cancelGestures();return;}
    if(rehearsal&&dom.dialog.open&&['F5','Home','ContextMenu','Backquote','AudioVolumeUp','AudioVolumeDown'].includes(e.code)){
        e.preventDefault();cancelGestures();return;
    }
    if(voiceKey(e,true)||lockEdge(e,true)||computerKey(e,true)||composingEdge(e))return;
    if(e.key==='Enter'&&!e.isComposing&&e.target.matches('button[data-action],input[type="checkbox"],summary,a.skip')&&(e.shiftKey||e.ctrlKey||e.metaKey||e.altKey)){
        e.preventDefault();cancelGestures();return;
    }
    if(pickerKey(e))return;
    if(e.key==='Tab'){fromPad=false;cancelGestures();}
    if(e.key==='Escape'&&page==='routines'&&runStatus?.active&&!dom.dialog.open){e.preventDefault();if(!e.repeat)actions.routineStop().catch(report);return;}
    if(e.key==='Escape'&&page==='peer'&&peerActive()&&!dom.dialog.open){
        e.preventDefault();if(!e.repeat)actions.peerStop().catch(report);return;
    }
    if(page==='cable'&&(patch.active||cableAction||cableUncertain)&&e.key==='Escape'&&!dom.dialog.open){
        e.preventDefault();if(!e.repeat)actions.stopCable().catch(report);return;
    }
    if(pointerKey(e,true)||playerKey(e,true))return;
    const logical=pageKey(e),code=pressCode(e);
    if((pendingTap&&(logical!==pendingTap.key||code!==pendingTap.first.code))||
        (pressed&&(pressed.key!==logical||code!==pressed.code)))cancelGestures();
    if(!dom.dialog.open&&(e.ctrlKey||e.metaKey)&&e.key===','){e.preventDefault();go('settings');return;}
    if(observePractice(e,true))return;
    if(padFocus(e))return;
    if(e.target.matches('input,textarea,select,[contenteditable]')||e.isComposing||e.metaKey||e.ctrlKey||e.altKey||e.shiftKey){cancelGestures();return;}
    if(e.key==='Enter'){
        e.preventDefault();
        if(!e.repeat && !pressed)beginPress('ok',code);
        return;
    }
    if(dom.dialog.open||state.locked)return;
    const key=logical;
    if(key&&mapped(key)){
        e.preventDefault();
        if(!e.repeat&&!pressed)beginPress(key,code);
        return;
    }

    if(e.key==='Escape'){e.preventDefault();go('home');return;}

});
document.addEventListener('keyup',e=>{
    if(rejectMenuConflict(e))return;
    if(voiceKey(e,false)||lockEdge(e,false)||computerKey(e,false)||composingEdge(e))return;
    if(e.key==='Enter'&&(e.metaKey||e.altKey||e.ctrlKey||e.shiftKey)){cancelGestures();return;}
    if(state&&observePractice(e,false))return;
    if(state&&(pointerKey(e,false)||playerKey(e,false)))return;
    if(pressed&&(pageKey(e)===pressed.key||pressCode(e)===pressed.code)){
        if(pressCode(e)!==pressed.code||pageKey(e)!==pressed.key){cancelGestures();return;}
        const saved=pressed;pressed=null;e.preventDefault();
        if(!sameFocus(saved))return;
        if(!dom.dialog.open&&!state.locked&&saved.key==='ok'&&saved.button.matches('button[data-action=cancelAudio],a.skip'))releaseControl(saved);
        else if(!dom.dialog.open&&!state.locked&&!saved.button.matches('select,input[type="checkbox"],summary')&&!saved.button.closest('#rail')&&mapped(saved.key))resolveGesture(saved);
        else releaseControl(saved);
        return;
    }

});
window.addEventListener('blur',()=>{
    closeHintPanel();leaveFlowPage();forgetAttemptProofs();closeEquipment();stopTaskLink();endInventory();closeBattery();hideBattery();
    leaveLive();revokePageReception();dropSpeech();
    if(computerPanel||micSheet)closeComputer();
    if(inputSession)stopInput('临时输入已清空。请在输入法中单独停录');
    holdStamp=null;clearTimeout(unlockTimer);endPicker();focusCycle++;contextVersion++;
    if(dom.dialog.open&&!$('#routineSteps')&&!$('#svcName')&&!$('#taskRef')&&!$('#wordEntry')&&!$('#promptTitle')&&!$('#promptPaused')&&!$('#takeBody'))dismiss();
    const clearProfile=!!keySource||layer!=='base'||keyScope!=='global';
    leaveLayer();keySource=null;keyScope='global';lastBindings=null;sourceChange++;
    trimKeyChanges();
    if(clearProfile&&page==='remote'&&!state.locked)render();
    if(page==='home')refreshHomeHints(true);
    deckPress=null;pointPress=null;
    if(page==='pointer'&&dom.dialog.open)dismiss();
    if(page==='players'&&dom.dialog.open)dismiss();
    if(rewritePermit||linkConfirmation||patchConfirmation||routinePreview||peerReview||outgoingView||peerActive()&&dom.dialog.open)dismiss();
    cancelGestures();
    if(dom.dialog.open&&($('#practice')||taskPreview||watchReview))dismiss();
    if(page==='agents'){coverTaskView();abortTask();}
    if(state?.private){
        forgetDraftRecovery();clearRoutines();contextVersion++;userEdit++;dismiss();dom.dialog.replaceChildren();
        state.draft='';if($('#editor'))$('#editor').value='';
        const life=draftLife,editorView=state.editorView,wipe=state.wipe;
        privateDraftCheck={life,v:userEdit,view:editorView,wiping:true};
        if($('#editor'))$('#editor').readOnly=true;
        api('private_clear',{editorView,wipe}).then(v=>{
            if(life===draftLife&&state.private)acceptWipe(v);
        }).catch(()=>{if(life===draftLife)void checkPrivateInput();});
    }
});
(async()=>{
    const res=await native('snapshot');state=res.data;
    const signal=sourceChange,from=(await api('key_profile').catch(()=>null))?.profile;
    if(signal===sourceChange)keySource=from?.id&&!state.private&&!state.locked?from:null;
    shortcut=(await api('shortcut_state').catch(()=>null))?.value||'off';
    acceptInventory(state.locked?{}:await api('device').catch(()=>({})));
    go(res.page||'home');
    const ready=typeof checkLocalView==='function'?await checkLocalView():Boolean($('#rail nav')&&$('h1'));
    window.ipc.postMessage(JSON.stringify({seq:++seq,type:'mounted',ready}));
})().catch(e=>{if(typeof checkLocalView==='function')window.ipc.postMessage(JSON.stringify({seq:++seq,type:'failed_test',step:offlineReason(e)}));dom.page.innerHTML=empty('warn','未能打开工作区',e.message,btn('reload','重新检查','refresh'));});
