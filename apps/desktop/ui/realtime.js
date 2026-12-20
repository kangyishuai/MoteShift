// Opt-in, one connection per take. The transcript preview is kept out of
// the editor, history, prompts and ordinary file-recognition actions.
const streamMarker='sherpa-onnx-stream-v1';
const realtimeService=s=>s?.kind==='stream'&&s.model===streamMarker;
const liveEndpoints=()=>state.preferences.services.filter(s=>realtimeService(s)&&s.boundary==='local'&&!s.mapping);
const liveOrigin=s=>s.url.replace(/\/?$/,'/');
let liveIntent=0,livePrompt=null,liveConfirming=null,liveOwner=null,liveTimer;
function closeLivePrompt(){
    clearTimeout(liveTimer);
    const token=livePrompt;livePrompt=null;
    if(token)api('live_drop',{token}).catch(()=>{});
}
function concealLive(){
    clearTimeout(liveOwner?.expiry);liveOwner=null;liveConfirming=null;
    if(voiceStatus.live)voiceStatus.live.preview='';
    const section=$('#liveExcerpt');
    if(section){section.replaceChildren();section.hidden=true;}
}
function leaveLive(){
    liveIntent++;closeLivePrompt();
    const token=liveOwner?.token||liveConfirming;
    concealLive();
    if(token)api('live_drop',{token}).catch(()=>notify('请在菜单栏或托盘确认停止',true));
}
function watchLive(o){
    clearTimeout(o.expiry);
    o.until=performance.now()+500;
    o.expiry=setTimeout(()=>expireLive(o),500);
}
function expireLive(o){
    if(o!==liveOwner)return;
    leaveLive();
    const current=liveIntent,view=activeView;
    if(page!=='voice'||state.private||state.locked)return;
    if($('#captureState'))$('#captureState').textContent='实时听写失联，正在核对停止状态';
    api('voice_state').then(event=>{
        if(liveIntent===current&&view===activeView&&page==='voice')voiceEvent(event);
    }).catch(()=>notify('请在菜单栏或托盘确认停止',true));
}
function liveHeartbeat(pulse){
    const o=liveOwner;
    if(!o||o.token!==pulse.token||!Number.isSafeInteger(pulse.challenge)||pulse.challenge<=o.last||
        !pulse.job||(o.job&&o.job!==pulse.job))return;
    if(performance.now()>=o.until){expireLive(o);return;}
    if(!o.valid()||dom.dialog.open){leaveLive();return;}
    // A bare heartbeat is not authority to open the mic. The original
    // job and a working cancel control must already be on screen.
    const stop=$('#captureButtons [data-action=cancelAudio]:not(:disabled)');
    if(!o.job||voiceStatus.live?.job!==o.job||voiceStatus.live.owner!==o.token||
        voiceStatus.job!==o.job||!stop?.getClientRects().length){expireLive(o);return;}
    o.last=pulse.challenge;watchLive(o);
    api('live_pulse',{token:o.token,job:pulse.job,challenge:o.last,revision:state.revision})
        .catch(()=>{if(o===liveOwner)leaveLive();});
}
function observeLive(event){
    const o=liveOwner,live=event.live;
    if(!live){
        if(o?.job)concealLive();
        return;
    }
    if(!o||o.token!==live.owner||live.job!==event.job||(o.job&&o.job!==live.job)){
        event.live=null;return false;
    }
    if(performance.now()>=o.until){event.live=null;expireLive(o);return false;}
    if(!o.valid()){event.live=null;leaveLive();return false;}
    o.job=live.job;
}
function registerRealtime(id,copy=false){
    if(state.locked||state.private)return;
    const p=state.preferences,revision=state.revision;
    const src=p.services.find(s=>s.id===id&&realtimeService(s));
    if(id&&!src)throw Error('请重新选择本机实时服务');
    const old=copy?null:src;
    const key='data-key="'+h(id)+'"';
    confirmDialog(old?'管理实时识别':'添加实时识别',
        '<p>请先在这台电脑上部署可信的 sherpa-onnx 实时识别服务。支持 C++ 版的分段结果和整段完成回执。</p>'+
        field('名称',input('liveName',src?src.name+(copy?' 副本':''):'本机实时识别','','maxlength="64"'))+
        field('本机 WebSocket 地址',input('liveEndpoint',src?liveOrigin(src):'','ws://127.0.0.1:6006/','autocomplete="off" spellcheck="false"'))+
        '<p class="small">只用本机 127.0.0.1 或 [::1] 的独立端口。无需密钥。保存不联网，不替换原来的整段识别服务。</p>'+
        (old?'<div class="actions">'+btn('serviceCopy','复制配置','copy','chip',key)+btn('serviceRemove','移除服务','trash','danger chip',key)+'</div>':''),
        '保存到本机',async()=>{
            if(state.revision!==revision||state.private||state.locked)throw Error('设置已变化，请重新核对');
            const name=$('#liveName').value.trim(),uri=$('#liveEndpoint').value.trim();
            const match=/^ws:\/\/(127\.0\.0\.1|\[::1\]):([1-9][0-9]{3,4})\/?$/.exec(uri);
            if(!name||!match||Number(match[2])<1024||Number(match[2])>65535)throw Error('请填写名称和本机地址，端口为 1024 至 65535');
            const service={name,id:old?.id||newServiceId().replace('service-','live-'),kind:'stream',model:streamMarker,boundary:'local',
                url:'ws://'+match[1]+':'+match[2]+'/',timeout_secs:12};
            await update({services:old?p.services.map(v=>v.id===id?service:v):[...p.services,service]});
        });
}
function liveControls(){
    if(voiceStatus.live||!state.capture||state.private||state.locked||state.preferences.microphone!=='remote'||!liveEndpoints().length)return '';
    const allowed=!segmentLimit()&&state.monitored&&!voiceStatus.group&&!voiceStatus.destination?.bound&&voiceStatus.phase==='idle'&&!peerActive();
    const reason=segmentLimit()||(!state.monitored?'请先在通用设置里核对系统会话保护。':allowed?'仅用遥控器，边说边传给本机服务。':'请先结束听写、连续口述、双机和返回窗口。');
    return '<div class="spread">'+btn('chooseLive','实时听写','wave','chip',allowed?'':'disabled')+'<small>'+h(reason)+'</small></div>';
}
function liveView(){
    const live=voiceStatus.live;
    if(state.locked||state.private||!live||!liveOwner||live.job!==liveOwner.job||live.owner!==liveOwner.token||live.job!==voiceStatus.job)return '';
    return '<section class="panel live-sheet"><div class="spread"><h3>临时预览 · '+h(live.service)+'</h3>'+badge('未定稿')+'</div>'+
        '<p class="limit" id="liveText" dir="auto">'+h(live.preview||'尚未收到临时文字')+'</p>'+
        '<small>'+(live.finishing?'正在核对结束回执。':'边说边传，临时文字可能变化。')+'只有整段确认后才可采用。已传出的声音无法收回。</small></section>';
}
function refreshLive(previous){
    const controls=$('#liveControls');
    if(controls&&(segmentLimit(previous)!==segmentLimit()||!!previous.live!==!!voiceStatus.live||previous.phase!==voiceStatus.phase||previous.group!==voiceStatus.group||previous.destination?.bound!==voiceStatus.destination?.bound)){
        controls.innerHTML=liveControls();controls.hidden=!controls.firstElementChild;
    }
    if(JSON.stringify(previous.live)===JSON.stringify(voiceStatus.live))return;
    const section=$('#liveExcerpt');
    if(section){section.innerHTML=liveView();section.hidden=!section.firstElementChild;}
}
function chooseLive(){
    requireSegmentSpace();
    const hosts=liveEndpoints(),view=activeView,ctx=contextVersion,dirty=userEdit,edit=state.edit,revision=state.revision,seq=++liveIntent;
    const valid=()=>page==='voice'&&seq===liveIntent&&!state.private&&!state.locked&&state.monitored&&
        state.preferences.microphone==='remote'&&ctx===contextVersion&&dirty===userEdit&&view===activeView&&edit===state.edit&&
        revision===state.revision&&!document.hidden&&document.hasFocus()&&!voiceStatus.group&&!voiceStatus.destination?.bound&&!peerActive();
    if(!valid()||!hosts.length||voiceStatus.phase!=='idle'||liveConfirming||liveOwner)throw Error('请在本机结束其他操作，再准备实时听写');
    const items=Object.fromEntries(hosts.map(s=>[s.id,s.name+' · '+liveOrigin(s)]));
    confirmDialog('选择实时识别服务',field('只使用这台电脑上的服务',select('chooseStream',{'':'请选择一个已登记的地址',...items},''))+
        '<p>先核对本次传输。不会启动服务或连到其他电脑。普通整段听写设置保持不变。</p>',
        '核对范围',async()=>{
            const pick=$('#chooseStream');
            const service=hosts.find(s=>s.id===pick.value);
            if(!valid()||!service)throw Error('请重新选择本机实时服务');
            const options={revision,service:service.id,endpoint:liveOrigin(service)};
            const start=performance.now();
            const v=await api('live_prepare',options);
            if(!valid()||!pick.isConnected||pick.value!==service.id||!dom.dialog.open||
                v.service!==options.service||v.endpoint!==options.endpoint||v.name!==service.name){
                await api('live_drop',{token:v.token});return;
            }
            livePrompt=v.token;
            confirmDialog('确认本次实时听写',
                '<div class="tip"><b>'+h(v.name)+'</b><p class="small">'+h(v.endpoint)+'</p></div>'+
                '<p>确认后先连接服务，再准备遥控器。等到可说话提示后按住语音键。每次只收一段，最多 65 秒。松手前就会传送声音。</p>'+
                '<p class="alert">本机程序也可能保存或转发声音。只使用可信的本地服务。取消无法撤回已交付的部分。</p>'+
                '<p class="small">不使用电脑麦克风、密钥、词表、草稿或远端设备。临时文字不用于自动提交。断开时不重试，不改用整段上传。</p>',
                '连接并准备',async()=>{
                    if(!valid()||!dom.dialog.open||livePrompt!==v.token||liveConfirming||voiceStatus.phase!=='idle')throw Error('确认已失效');
                    livePrompt=null;clearTimeout(liveTimer);liveConfirming=v.token;
                    liveOwner={token:v.token,valid,last:0,job:null};watchLive(liveOwner);
                    const reply=api('live_confirm',{...options,token:v.token,confirmed:true});
                    dismiss();
                    try{
                        const result=await reply;
                        if(!valid()||liveConfirming!==v.token){
                            if(result.job)await api('voice_cancel',{job:result.job}).catch(()=>{});return;
                        }
                        voiceEvent(result);
                        if(liveOwner?.token===v.token&&!liveOwner.job)leaveLive();
                    }catch(error){
                        if(liveOwner?.token===v.token)leaveLive();
                        throw error;
                    }finally{if(liveConfirming===v.token)liveConfirming=null;}
                },true,'stream');
            liveTimer=setTimeout(()=>{
                if(livePrompt===v.token){closeLivePrompt();dismiss();notify('实时听写授权已过期');}
            },Math.max(0,60000-(performance.now()-start)));
        });
}
document.addEventListener('visibilitychange',()=>{
    if(document.hidden&&page==='voice'&&(liveOwner||livePrompt||liveConfirming)){leaveLive();dismiss();}
});
