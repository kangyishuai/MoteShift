// A single dialog owns the gap between pressing confirm and receiving
// the new job. Retiring it must not cancel a later attempt on that job.
let pendingVoice=null,voiceLaunchTurn=0;
function retireOffer(token,owner){
    if(!token)return;
    api('voice_offer_drop',{token}).catch(()=>{
        if(owner.turn===voiceLaunchTurn&&!state.locked&&!state.private&&!pendingVoice)
            notify('先前的听写启动未确认停止，请检查收音状态或从托盘急停。',true);
    });
}
function cancelPendingVoice(){
    const a=pendingVoice;
    if(!a)return;
    pendingVoice=null;
    clearTimeout(a.timer);
    retireOffer(a.token,a);
}
function onHintInventoryChange(){
    const c=hotwordMenu;
    if(!c||!$('#sendTerms')?.checked)return;
    if(c.sent){dismiss();return;}
    if(c.picks.size||c.proof||c.waiting){
        c.picks.clear();c.filter='';c.offset=0;
        showHintSelector(c);
    }
}
function voiceReceipt(take,token,event){
    const a=event?.handoff;
    const retry=take.type==='voice_retry';
    if(!a||a.token!==token||!a.job||typeof a.job!=='string'||
        (retry?(a.job!==take.job||a.attempt!==take.attempt+1):a.job!==event.job||a.attempt!==1))return false;
    const row=event.rows?.find(v=>v.job===a.job);
    if(row?.serviceId!==take.service||row.attempt!==a.attempt||event.destination?.tag!==take.destination)return false;
    return !take.tap||event.computer?.job===a.job&&event.computer?.step==='armed'&&event.computer.name===take.inputName;
}
function liveVoiceReceipt(take,a,current){
    if(current.destination?.tag!==take.destination||
        !current.rows?.some(v=>v.job===a.job&&v.attempt===a.attempt&&v.serviceId===take.service))return false;
    if(take.tap)return current.job===a.job&&current.computer?.job===a.job&&
        current.computer.step==='armed'&&current.computer.name===take.inputName;
    return take.type==='voice_retry'||current.job===a.job||!current.job;
}
async function launchVoice(take,consent,panel,service,stale,index=null){
    if(pendingVoice)throw Error('请先等上次启动结束');
    const began=performance.now(),wordToken=consent.wordReview?.token??null;
    const a={turn:++voiceLaunchTurn,view:activeView,context:contextVersion,focus:focusCycle};
    pendingVoice=a;
    const current=()=>pendingVoice===a&&panel.isConnected&&dom.dialog.open&&focusCycle===a.focus&&!stale();
    const error='启动信息有变化，请检查当前片段。不会自动重试。';
    a.timer=setTimeout(()=>{
        if(pendingVoice!==a)return;
        dismiss();
        if(!state.private&&!state.locked)notify('未收到启动回执，已请求停止。请核对收音状态，已交付的内容无法收回。',true);
    },10000);
    try{
        const offer=await api('voice_offer',{take,wordToken});
        if(pendingVoice!==a){retireOffer(offer?.token,a);return;}
        a.token=offer?.token;
        if(!current()||typeof a.token!=='string'||!/^[0-9a-f]{32}$/.test(a.token)||!matchesTake(take,offer.take)||
            offer.wordToken!==wordToken||!Number.isInteger(offer.remaining)||offer.remaining>12000||
            performance.now()-began>=Math.min(offer.remaining,10000))throw Error(error);
        const event=await api(take.type,{...take,confirmed:true,...consent,launch:a.token});
        if(pendingVoice!==a)return;
        if(!current()||!voiceReceipt(take,a.token,event)||performance.now()-began>=Math.min(offer.remaining,10000))throw Error(error);
        const receipt=event.handoff;
        voiceEvent(event);
        if(!current()||!liveVoiceReceipt(take,receipt,voiceStatus))throw Error(error);
        // Replace the confirmation synchronously. From here the visible
        // controls belong to this exact job, not to the pending offer.
        clearTimeout(a.timer);pendingVoice=null;
        try{
            clearWordConsent();
            if(take.tap)showComputer(voiceStatus,service,consent.terms);
            else dismiss();
        }catch(e){
            retireOffer(a.token,a);
            if(dom.dialog.open)dismiss();
            if(!state.locked&&!state.private)notify(e.message||error,true);
            return;
        }
        const trial=beginReading(index,take,receipt);
        api('voice_handoff',{token:receipt.token,job:receipt.job,attempt:receipt.attempt}).then(
            reply=>finishReading(trial,reply===null),()=>{
            finishReading(trial,false);
            retireOffer(a.token,a);
            if(state.locked||state.private||activeView!==a.view||contextVersion!==a.context)return;
            // A lost acknowledgement is not evidence that the job ended.
            // Only a newer host state retires its controls.
            // Only an error belonging to this launch may label the current
            // take. Still retire the old token and query state, without retry.
            if(a.turn===voiceLaunchTurn)notify('本次听写启动交接未确认，请核对原片段。不会自动重试。',true);
            if(!pendingVoice)api('voice_state').then(voiceEvent).catch(()=>{});
        });
    }catch(e){
        if(pendingVoice!==a)return;
        const show=panel.isConnected&&dom.dialog.open&&!state.private&&!state.locked;
        cancelPendingVoice();
        if(show){
            dismiss();
            api('voice_state').then(voiceEvent).catch(()=>{});
            throw e;
        }
    }
}
document.addEventListener('visibilitychange',()=>{if(document.hidden&&pendingVoice)dismiss();});
