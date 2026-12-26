// Drafts remain local. A model reply is a suggestion, never an instruction.
function audioRoute(){
    const p=state.preferences;
    const live=voiceStatus.job&&voiceStatus.rows?.find(s=>s.job===voiceStatus.job);
    const selected=p.services.find(s=>s.id===p.selected.asr);
    const destination=live?live.service:(selected?'默认用'+selected.name:'未设置识别服务');
    return (p.microphone==='remote'?'遥控器麦克风':'电脑麦克风')+' → '+destination;
}
function mediaButtons(){
    const live=voiceStatus.phase!=='idle',mic=state.preferences.microphone;
    const unavailable=state.private||!live&&!!segmentLimit(voiceStatus,true);
    const wait=!live&&mic==='remote'&&state.capture&&!voiceStatus.destination?.bound?btn('standby','等下一句','','quiet',unavailable?'disabled':''):'';
    return wait+btn(live?'cancelAudio':'record',live?'取消':state.capture?'准备听写':'音源未就绪',live?'stop':'voice',live?'danger':'primary',unavailable||!state.capture?'disabled':'');
}
const visibleSegment=s=>!s.realtime||!s.capturing;
const hasSegments=()=>voiceStatus.rows?.some(visibleSegment);
function takeRow(s){
    const data='data-key="'+h(s.job)+'"';
    const body=s.deferred?'<p class="tip">'+h(s.error)+'</p>':s.error?'<p class="badtext">'+h(s.error)+'</p>':s.text?'<p class="limit" dir="auto">'+markedText(s.text)+'</p>':'<p class="small">'+(s.capturing?'收音中':'处理中…')+'</p>';
    const before=s.original?'<details><summary>处理前</summary><p class="limit" dir="auto">'+markedText(s.original)+'</p></details>':'';
    const risk=s.risk?.length?'<div class="alert">'+h((s.risk||[]).join('、'))+'</div>':'';
    const locate=s.original&&!s.adopted&&s.span?btn('findSource',s.span.selected?'定位原选区':'回到全文','note','quiet chip',data):'';
    const adopt=s.text&&!s.adopted&&!s.group?btn('adopt',s.moved?'核对去向':s.original?'核对改写':'添加到草稿','plus','chip',data):s.adopted?badge('已采用','good'):'';
    return (s.group?groupActions(s):'')+'<article class="panel inset stack" data-job="'+h(s.job)+'" data-attempt="'+s.attempt+'"><div class="spread"><strong>第 '+h(s.order)+' 段</strong><small>'+h(s.service)+'</small></div>'+
        (s.moved&&!s.adopted?'<p class="alert">原去向 · '+h(s.intended)+'，当前去向已变。</p>':'')+before+body+risk+timeInfo(s.time)+'<div class="actions">'+adopt+savePointButton(s)+locate+takeControls(s,data)+(s.retry?btn('retryAudio',s.deferred?'确认识别':'重新识别','refresh','chip',data):'')+
        btn(s.retaking?'cancelRetake':'discardAudio',s.retaking?'取消重说':s.text||s.error?'移除':'取消此段','close','quiet chip',data)+'</div></article>';
}
let lastVoiceObservation=0n;
function voiceEvent(event){
    if(!state||state.private||state.locked||!event)return false;
    if(event.observation!=null){
        const n=BigInt(event.observation);
        if(n<=lastVoiceObservation)return false;
        lastVoiceObservation=n;
    }
    if(observeLive(event)===false)return false;
    const previous=voiceStatus;voiceStatus=event;
    reflectMic(event);
    if(previous.phase!==event.phase||previous.group!==event.group||previous.destination?.tag!==event.destination?.tag||
        JSON.stringify(previous.speech)!==JSON.stringify(event.speech))speechUpdate();
    checkDestination(previous.destination,event.destination,previous.phase!==event.phase);
    if($('#probeStatus'))$('#probeStatus').innerHTML=probeResult();
    if(page==='voice'&&$('#captureState')){
        $('#captureRoute').textContent=audioRoute();
        $('#captureState').textContent=event.label||'等待开始';
        $('#level').style.width=Math.min(100,Math.max(0,event.level||0))+'%';
        // Keep the same stop button between down and up, including the
        // listening -> finishing transition. A new job must replace it.
        const space=JSON.stringify(previous.capacity)!==JSON.stringify(event.capacity);
        if(previous.job!==event.job||(previous.phase==='idle')!==(event.phase==='idle')||
            (event.phase==='idle'&&(space||previous.destination?.tag!==event.destination?.tag)))$('#captureButtons').innerHTML=mediaButtons();
        if($('#grouping')&&(space||previous.group!==event.group||previous.phase!==event.phase||previous.rows?.length!==event.rows?.length))$('#grouping').innerHTML=grouping();
        if(space||previous.speech?.phase!==event.speech?.phase||previous.group!==event.group||previous.phase!==event.phase||JSON.stringify(previous.rows)!==JSON.stringify(event.rows))$('#segments').innerHTML=mediaRows();
        $('#segments').hidden=!!cleanupRead||!hasSegments();
        if(space&&$('#flowAction')?.dataset.action==='rewrite')$('#flowAction').disabled=state.private||!!segmentLimit();
        refreshLive(previous);
        paintReading();updateCleanup();
    }
    batteryNotice(event.meter);
    return true;
}
function sourceSummary(kind){
    const p=state.preferences;
    const item=p.services.find(v=>v.id===p.selected[kind]);
    if(!item)throw Error('请先在服务设置中添加并选用对应接口');
    return serviceSummary(item);
}
function voicePlanForeground(){return document.hasFocus()&&!document.hidden;}
async function transferPrompt(kind,job){
    if(kind==='voice_start')requireSegmentSpace(true);
    const rev=state.revision,context=contextVersion,view=activeView;
    const remoteVersion=inventoryVersion;
    const retry=kind==='voice_retry',retake=kind==='voice_retake';
    const assigned=voiceStatus.destination;
    if(!assigned)throw Error('请等待去向核对完成');
    const p=state.preferences,slot=job&&voiceStatus.rows?.find(s=>s.job===job);
    if(job&&(!slot||!slot.serviceId||slot.adopted))throw Error('片段已变化，请重新选择');
    const current=p.services.find(s=>s.kind==='asr'&&s.id===(slot?slot.serviceId:p.selected.asr));
    if(!current)throw Error('请在设置中选用一项识别服务');
    const order=['local','lan','cloud'];
    const scope=Math.min(order.indexOf(p.boundary),order.indexOf(current.boundary));
    const available=p.services.filter(s=>s.kind==='asr'&&order.indexOf(s.boundary)<=scope&&(retry||s.id===current.id));
    if(!available.includes(current))throw Error('所选服务超出当前处理范围');
    const computer=!retry&&p.microphone==='computer';
    const source=p.microphone==='remote'?'遥控器':'电脑麦克风';
    const action=computer?(retake?'准备重说':'准备按键录音'):retry?(slot?.deferred?'确认识别':'重新识别'):retake?'仅重说这段':'开始听写';
    const hint=retry&&slot?.deferred?'第 '+slot.order+' 段声音仍在这台电脑的内存中。确认后才发送给下方选定的服务。':retry?'只重试第 '+slot.order+' 段。可切到同范围或更小范围的服务。上一次可能已计费，请先核对。':
        source==='遥控器'?'请等准备完成，再按住遥控器语音键，说完松开。只在轻遥前台收音。':
        '先选择这次使用的电脑麦克风。确认后等待按键，不会立即录音。轻按 OK 开始，再轻按一次完成并送去识别。';
    let sources='',menu=null;
    const generation=++micSequence,frame=focusCycle;
    const stale=()=>(!computer&&!retry&&remoteVersion!==inventoryVersion)||voiceStatus.destination?.tag!==assigned.tag||state.revision!==rev||contextVersion!==context||activeView!==view||state.private||state.locked||page!=='voice'||!voicePlanForeground();
    if(computer){
        if(micSheet||computerPanel||voiceStatus.phase!=='idle'||dom.dialog.open)throw Error('请先结束当前操作');
        const start=performance.now();
        menu=await api('inputs',{revision:rev});
        if(!menu.list||!menu.items?.length)throw Error('没有可核对的电脑麦克风');
        if(stale()||generation!==micSequence||frame!==focusCycle||dom.dialog.open){
            await api('voice_unlist',{list:menu.list});return;
        }
        micSheet=menu.list;
        sources=field('输入设备',select('inputDevice',{'':'请选择这次的麦克风',...Object.fromEntries(menu.items.map(x=>['m'+x.id,x.name]))},''));
        micTimer=setTimeout(()=>{
            if(micSheet===menu.list){closeComputer();dismiss();notify('麦克风选择已过期，请重新核对');}
        },Math.max(0,90000-(performance.now()-start)));
    }
    if(stale())return;
    const destination=s=>'<div id="takeService">'+serviceSummary(s)+'</div>'+hotwordOption(s);
    const picker=available.length>1?field('本次识别服务',select('retryService',Object.fromEntries(available.map(s=>[s.id,s.name+' · '+modeNames[s.boundary]])),current.id)):'';
    let chosenService=current,submitted=false;
    const take=()=>{
        if(submitted||stale()||($('#retryService')&&$('#retryService').value!==chosenService.id))
            throw Error('设置已变化，请重新确认');
        const mic=menu?.items.find(x=>'m'+x.id===$('#inputDevice')?.value);
        if(computer&&(!mic||micSheet!==menu.list))throw Error('请先选择本次使用的麦克风');
        return {type:kind,revision:rev,job,destination:assigned.tag,attempt:slot?.attempt,service:chosenService.id,
            ...(computer?{input:mic.id,inputName:mic.name,list:menu.list,tap:true}:{})};
    };
    const target=slot?.moved?'原去向 · '+slot.intended:assigned.bound?assigned.bound.app+' · '+assigned.bound.title:'仅留在轻遥';
    const samples=canCompareReading(kind,current)?readingPicker():'';
    confirmDialog(action,'<p class="small">最终去向 · '+h(target)+'。识别后仍留在本机草稿。</p>'+(retake?'<p class="alert">这段新录音将替换选中片段，原有文字可以恢复。</p>':'')+'<p>'+hint+'</p>'+picker+
        (!retry&&!computer?'<span id="remoteAudioPlan" hidden></span>':'')+'<div id="destination" class="stack">'+destination(current)+'</div>'+sources+samples+
        '<p class="small">本次仅授权所选服务。收费由服务方决定。已交付的内容无法承诺召回。</p>',action,async()=>{
            const target=take();
            if($('#takeService')?.innerHTML!==address)throw Error('服务信息有变化，请重新核对');
            const index=chosenReading(reading,kind,chosenService);
            const consent=approveHotwords(target);
            submitted=true;
            for(const field of $$('#inputDevice,#retryService,#readingChoice,#destination input,#destination button'))field.disabled=true;
            await launchVoice(target,consent,panel,chosenService,()=>stale()||generation!==micSequence||
                (computer&&micSheet!==menu.list)||$('#takeService')?.innerHTML!==address||
                !readingCurrent(reading,index,kind,chosenService),index);
        },false,computer?'mic':null);
    const panel=$('#destination'),reading=$('#readingChoice');
    let address=$('#takeService').innerHTML;
    const setup=()=>{
        if(submitted)return;
        panel.innerHTML=destination(chosenService);
        address=$('#takeService').innerHTML;
        bindHotwords(chosenService,take,()=>chosenService.id,stale);
    };
    bindHotwords(chosenService,take,()=>chosenService.id,stale);
    $('#retryService')?.addEventListener('change',e=>{
        const next=available.find(s=>s.id===e.target.value);
        if(next&&!submitted){chosenService=next;setup();}
    });
    $('#inputDevice')?.addEventListener('change',setup);
}
function manageKey(id){
    const s=state.preferences.services.find(v=>v.id===id);
    if(!s)return;
    const rev=state.revision;
    confirmDialog('服务凭据','<p>'+h(s.name)+' · '+h(s.url)+'</p>'+
        field(isModelHost(s)?'本机服务密码（用户名 opencode）':'访问密钥（只写入系统凭据库）',input('apiSecret','','输入新密钥','type="password" autocomplete="new-password" maxlength="2048"'))+
        '<p class="small">仅供这项服务和这个地址使用。不会显示已有密钥。</p>'+
        btn('forgetKey','移除当前地址的凭据','trash','danger','data-key="'+h(id)+'"'),
        '保存凭据',async()=>{
            const secret=$('#apiSecret').value;$('#apiSecret').value='';
            if(!secret)throw Error('请输入新密钥');
            voiceEvent(await api('vault_save',{confirmed:true,id,revision:rev,value:secret}));
            notify('已交给系统凭据库');
        });
}
function mediaActions(){return {
    cleanSegments,reloadSegments:checkCleanup,
    record:()=>transferPrompt('voice_start'),
    standby:()=>{
        requireSegmentSpace();
        const revision=state.revision;
        if(state.private||state.locked||state.preferences.microphone!=='remote'||!state.capture)throw Error('请回到前台并选择遥控器麦克风');
        if(!state.monitored)throw Error('请在设置里重新检查系统休眠和会话通知');
        if(!state.preferences.selected.asr)throw Error('请先选用一项识别服务');
        const choice=field('最多等待',select('standbyDuration',{900:'15 分钟',3600:'1 小时',90000:'25 小时（隔夜验证）'},900));
        confirmDialog('等下一句','<p>轻面板会替代主窗口。请在面板内再确认一次，看到「等待语音键」后再按住说话。</p>'+choice+
            '<div class="tip"><b>只等一段，松开后先留在本机</b><p class="small">不启用电脑麦克风。录音只在内存中保留 5 分钟，只有再次确认才交给识别服务。</p></div>'+
            '<p class="small">需要保持前台。失焦、休眠、断连、关闭或按 Esc 都会停止等待。不会主动唤醒遥控器，长时间保持蓝牙连接可能额外耗电。</p>',
            '前往轻面板',()=>api('standby_open',{confirmed:true,revision,seconds:Number($('#standbyDuration').value)}));
    },
    cancelAudio:async()=>{
        const job=voiceStatus.job;
        if(readingTrial?.job===job)clearReading();
        if(liveOwner){liveIntent++;concealLive();}
        voiceEvent(await api('voice_cancel',{job}));
    },
    retryAudio:b=>transferPrompt('voice_retry',b.dataset.key),
    cancelRetake:async b=>{
        try{voiceEvent(await api('voice_cancel',{job:b.dataset.key}));}
        catch(e){voiceEvent(await api('voice_state'));throw e;}
    },
    discardAudio:async b=>{
        const card=b.closest('article[data-job]');
        const target=voiceStatus.rows.find(t=>t.job===b.dataset.key);
        if(!target||!b.isConnected||target.retaking||dom.dialog.open||cleanupRead||
            card?.dataset.job!==target.job||card.dataset.attempt!==String(target.attempt))return;
        if(target.text||target.error)return cleanSegments(b,target.job);
        if(readingTrial?.job===target.job)clearReading();
        const command=target.capturing?'voice_cancel':'voice_discard';
        try{voiceEvent(await api(command,{job:target.job,attempt:target.attempt}));}
        catch(e){
            if(!draftVisible())return;
            voiceEvent(await api('voice_state').catch(()=>null));
            if(draftVisible()&&!dom.dialog.open)notify(e.message,true);
        }
    },
    rewrite:rewriteRange,
    read:async()=>{const span=editorSpan();await api('speak',{span});notify(span.selected?'已请求朗读选区':'已请求朗读全文');},
    credentials:b=>manageKey(b.dataset.key),
    forgetKey:b=>confirmDialog('移除服务凭据','<p>将停止这项服务的请求并清除相关失败片段的录音。再次请求可能需要重新输入密钥。</p>','移除',async()=>{
        voiceEvent(await api('vault_remove',{confirmed:true,id:b.dataset.key,revision:state.revision}));notify('凭据已移除');
    },true),
    findSource:b=>{
        const item=voiceStatus.rows?.find(s=>s.job===b.dataset.key);
        const input=$('#editor'),range=item?.span;
        if(!input||!range||!item.original||item.adopted||state.private||state.locked||range.edit!==state.edit||
            range.revision!==state.revision||input.value.slice(range.start,range.end)!==item.original.replace(/\r\n?/g,'\n'))
            throw Error('草稿或设置已变化，请用当前文字重新整理');
        input.focus();input.setSelectionRange(range.start,range.selected?range.end:range.start);selectionHint();
        input.scrollIntoView({block:'nearest'});
        notify(range.selected?'已选中原来那一段。核对后再采用':'本次建议针对全文，请核对后再采用');
    },
    adopt:async b=>{
        const s=voiceStatus.rows.find(v=>v.job===b.dataset.key);
        if(!s||s.adopted)return;
        draftReady();
        const revision=userEdit,scope=contextVersion,route=voiceStatus.destination?.tag,prior=state.edit;
        const anchor=voiceStatus.destination?.bound;
        const to=anchor?anchor.app+' · '+anchor.title:'轻遥草稿';
        const span=s.original?editorSpan():null;
        if(span&&(!s.span||s.span.edit!==span.edit||s.span.revision!==span.revision||s.span.start!==span.start||s.span.end!==span.end||
            s.span.selected!==span.selected||s.original.replace(/\r\n?/g,'\n')!==span.text))throw Error('请点「定位原选区」或「回到全文」，重新核对原文');
        const take=async(reviewed=[])=>{
            if(span&&!sameSpan(span))throw Error('原选区已变化，请重新核对');
            if(scope!==contextVersion||revision!==userEdit||state.locked||state.private||voiceStatus.destination?.tag!==route)throw Error('草稿已变化，请重新核对');
            const replace=!!s.original;
            const text=(replace||!state.draft?'':state.draft+'\n')+s.text;
            if(new TextEncoder().encode(text).length>65536)throw Error('草稿过长，请先另存内容');
            await changeDraft('voice_adopt',{job:s.job,attempt:s.attempt,span,reviewed,expected:s.text,edit:prior,
                move:!!s.moved,move_edit:prior,from:s.from,to:route});
        };
        if(s.original||s.risk?.length||s.moved){
            const label=s.span?.selected?'替换原选区':'替换草稿';
            const body='<b>待采用文字</b><p class="limit">'+markedText(s.text)+'</p><p class="alert">'+h((s.risk||[]).join('、'))+'</p>';
            const change=s.moved?'<p class="alert">原去向「'+h(s.intended)+' · '+h(s.from)+'」已解除。确认把这一段改到「'+h(to)+' · '+h(route)+'」的本机草稿吗？不会切窗或写入外部应用。</p>':'';
            const title=s.moved?'核对改投':s.span?.selected?'核对选区修改':'核对后采用';
            if(s.original)reviewDialog(title,change,s.original,s.text,s.changes,label,take);
            else confirmDialog(title,change+body,'添加到草稿',()=>take());

        }else await take();
    }
};}
