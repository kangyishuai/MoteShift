// This dialog owns one remote-only check. It never receives sound samples,
// the active dictation model, or text from the user's editor.
let soundPanel=null,soundSerial=0;
// The host never clears uncertainty in this process. Retain only one bit
// in this page, without the trial's identity or reading.
let soundStopUnknown=false;
function soundWarningBanner(){
    return soundStopUnknown&&state&&!locking&&!state.locked&&!state.private&&!privacySwitch&&!clearingPreferences()?
        '<p id="soundStopWarning" role="alert" class="alert">未确认上次试音已停止。请松开语音键，从菜单栏或托盘选择「停止当前操作」，再退出轻遥。</p>':'';
}
function rememberSoundWarning(){
    soundStopUnknown=true;
    const html=soundWarningBanner();
    if(html&&!$('#soundStopWarning'))$('#page .wrap')?.insertAdjacentHTML('afterbegin',html);
}
function soundForeground(){return !document.hidden&&document.hasFocus();}
function soundAllowed(){
    return state&&!state.private&&!state.locked&&!locking&&state.monitored&&
        soundForeground()&&!peerActive();
}
function soundView(c){
    return c&&soundPanel===c&&soundAllowed()&&c.view===activeView&&c.page===page&&c.ctx===contextVersion&&
        c.revision===state.revision&&c.editorView===state.editorView&&soundInTime(c)&&
        dom.dialog.open&&!!$('#soundPanel');
}
function soundHere(c){
    return soundView(c)&&!c.closed&&c.generation===inventoryVersion;
}
function soundVisible(c){
    return soundView(c)&&(c.generation===inventoryVersion||c.closed&&!!$('#soundStopStatus'));
}
function dropSound(c,token=c.token){
    if(!token)return;
    api('soundcheck_drop',{token}).catch(()=>null).then(v=>{
        if(c.turn!==soundSerial||state.locked||state.private)return;
        if(v?.stop==='inactive'||v?.stop==='retired')return;
        if(v?.stop==='unknown')rememberSoundWarning();
        const note=v?.stop==='requested'?'已请求停止，请松开语音键。若迟迟未确认，请急停并退出轻遥。':
            '本次结果已作废，但未确认设备停止。请松开语音键，从托盘急停并退出轻遥。';
        if(c===soundPanel&&$('#soundStopStatus'))$('#soundStopStatus').textContent=note;
        else notify(note,true);
    });
}
function closeSound(){
    const c=soundPanel;
    if(!c)return;
    soundPanel=null;clearTimeout(c.timer);
    if(!c.closed)dropSound(c);
}
const radioOnly=c=>c?.permissionOnly===true||c?.permission===true;
function soundTimeoutText(c){
    if(radioOnly(c))return c.closed?'蓝牙申请提示已关闭。':'蓝牙申请已到期。本次未收音，请重新核对权限。';
    return c.closed?'本次试音结果已清除。':'试音已到期。请松开语音键，没有自动重试。';
}
function soundDeadline(c,ms){
    clearTimeout(c.timer);
    c.until=performance.now()+ms;
    c.wall=Date.now()+ms;
    c.timer=setTimeout(()=>{
        if(c!==soundPanel)return;
        const finished=c.closed;
        closeSound();if($('#soundPanel'))dismiss();
        notify(soundTimeoutText(c),!finished);
    },ms);
}
const soundInTime=c=>performance.now()<c.until&&Date.now()<c.wall;
function soundDialog(body,accept=null,run=null){
    confirmDialog(radioOnly(soundPanel)?'申请蓝牙访问':'遥控器本地试音','<section id="soundPanel" class="stack" tabindex="-1" aria-labelledby="dialogTitle">'+
        body+'</section>',accept,run,false,'soundcheck');
    // The status is inert. A remote key must not land on Close or Confirm.
    // Tab, pointer controls and Escape remain available.
    $('#soundPanel').focus({preventScroll:true});
}
function soundVoiceHint(down){
    const c=soundPanel,note=$('#earlyVoice');
    if(!c||c.closed||radioOnly(c))return;
    if(!down){
        c.earlyPress=false;
        if(!note)return;
        note.hidden=true;
        if(c.phase==='ready')$('#soundPhase').textContent='现在可以按住语音键';
        return;
    }
    if(!c.confirmed||c.phase==='connecting'){
        c.earlyPress=true;
        if(!note)return;
        note.hidden=false;
        note.textContent=c.confirmed?'请先松开。等显示可以按住语音键后再按。':
            '请先松开。还没开始，请点「准备试音」。';
    }
}
function soundInterruption(v,phase){
    if(v.stop==='unknown')return '未确认设备已停止。请松开语音键，从托盘急停并退出轻遥。';
    if(v.stop==='requested')return '已请求停止，设备仍在收尾。请先松开语音键。';
    const points={
        group:'按键与蓝牙设备组核对',access:'连接和蓝牙权限核对',open:'打开蓝牙设备',
        profile:'遥控器型号核对',channels:'语音服务核对',control:'开启控制通知',
        format:'语音格式协商',audio:'开启音频通知',wait:'等待按住语音键',stream:'接收声音或等待松键'
    };
    const formats={
        formatWrite:'系统没有确认已发出格式请求。',
        formatTimeout:'在时限内没有等到格式回复。',
        formatEarly:'格式回复到达得太早，无法确认是否属于本轮。',
        formatShort:'格式回复不完整，无法核对声音格式。',
        formatVersion:'遥控器回复的语音协议版本不受支持。',
        formatZero:'遥控器回复的编码标记为 0，未确认可用编码。',
        formatCodec:'遥控器回复的声音编码不受支持。',
        formatMode:'遥控器没有确认按住说话模式。',
        formatSize:'遥控器回复的音频包长度不符合要求。',
        formatConflict:'准备期间收到的格式回复互相矛盾。'
    };
    const key=v.checkpoint;
    if(v.stop==='retired'&&v.phase==='stopped'&&typeof key==='string'){
        if(phase==='connecting'&&Object.hasOwn(formats,key))
            return formats[key]+'轻遥本轮未进入就绪状态。请先核对连接。';
        if(Object.hasOwn(points,key)&&(key!=='format'||phase==='connecting'))
            return '试音中断时正在进行「'+points[key]+'」。请先核对连接。';
    }
    return '连接、格式、时间或前台状态发生变化。未确认正常收尾。';
}
function interruptSoundOnChange(c){
    if(!c||c!==soundPanel||c.closed)return;
    const when=!c.confirmed?'准备前':c.phase==='measuring'?'接收声音时':c.phase==='ready'?'等待按键时':'核对遥控器时';
    soundStopped(c,when+'，设备列表发生了变化，本轮已作废。关闭提示后，请在「遥控器」页点「核对连接」。');
}
function soundInventoryChanged(){
    const c=soundPanel;
    if(!c)return;
    // Never retain a reading, reopen a dismissed dialog or extend a
    // warning's deadline on a later notification.
    if(soundView(c)&&(!c.closed||$('#soundStopStatus'))){
        interruptSoundOnChange(c);
        return;
    }
    closeSound();if($('#soundPanel'))dismiss();
}
function soundStopped(c,reason){
    if(c!==soundPanel||c.closed)return;
    if(!c.closed)dropSound(c);
    c.closed=true;
    const heading=radioOnly(c)?'请核对蓝牙权限':'本次没有可用结果';
    const note=radioOnly(c)?'本轮只核对蓝牙访问，未收音。请返回「使用前检查」重新查看。':
        '请松开语音键。不会自动重新开始，也不会改用电脑麦克风。';
    soundDialog('<h3>'+heading+'</h3><p>'+h(reason)+'</p>'+
        '<p class="small" id="soundStopStatus" role="alert">'+note+'</p>');
    soundDeadline(c,60000);
}
function soundReading(r){
    if(!r||r.released!==true||Object.keys(r).length!==9)return false;
    const n=v=>Number.isSafeInteger(v)&&v>=0;
    if(!n(r.packets)||r.packets>400||r.samples!==240*r.packets||
        !n(r.peak)||r.peak>32768||!n(r.clipped)||r.clipped>r.samples||
        (r.clipped>0)!==(r.peak>=32767)||!n(r.held_us)||r.held_us>=6000000)return false;
    if(!r.packets)return !r.peak&&r.first_us===null&&r.last_us===null&&r.max_gap_us===null;
    return packetTimeline(r,6000000);
}
// For a nonempty, count-checked sequence. Meter and dictation keep separate cutoffs.
function packetTimeline(r,limit){
    const n=v=>Number.isSafeInteger(v)&&v>=0;
    if(!n(r.held_us)||r.held_us>=limit)return false;
    if(!n(r.first_us)||!n(r.last_us)||r.first_us>r.last_us||
        r.last_us>=Math.min(limit,r.held_us+80000))return false;
    const span=r.last_us-r.first_us;
    if(r.packets===1)return span===0&&r.max_gap_us===null;
    return n(r.max_gap_us)&&r.max_gap_us<=span&&span<=r.max_gap_us*(r.packets-1);
}
function soundMillis(us){
    // Keep the reported microsecond boundary: 79.999 must not display as 80.
    return (us/1000).toFixed(3).replace(/0{1,2}$/,'')+' 毫秒';
}
function lastPacket(r){
    if(r.last_us===null)return '未收到';
    const delta=r.last_us-r.held_us;
    if(!delta)return '与松键通知同一微秒';
    return (delta>0?'松键通知后 ':'松键通知前 ')+soundMillis(Math.abs(delta));
}
function soundDurations(r){
    if(!r.packets)return '';
    const delta=r.held_us-r.packets*15000;
    if(!delta)return '两段时长相同。';
    return '控制时长比解码时长'+(delta>0?'多 ':'少 ')+soundMillis(Math.abs(delta))+'。';
}
function soundResult(r){
    const label=!r.packets?'未收到音频包':!r.peak?'收到了静音信号':'收到遥控器声音';
    const advice=!r.packets?'确认遥控器仍连接，再单独试一次。':!r.peak?
        '遥控器回传了音频包，但没有测到非零信号。':r.clipped?
        '有采样达到满幅。若多次出现，可稍微离远一些再说话。':'';
    const row=(name,value)=>'<div><dt>'+name+'</dt><dd>'+h(value)+'</dd></div>';
    return '<div class="spread"><h3>'+label+'</h3>'+badge('已确认松键','good')+'</div><dl class="sound-numbers">'+
        row('解码时长',(r.samples/16000).toFixed(3)+' 秒')+
        row('按住时长（控制通知）',(r.held_us/1000000).toFixed(6).replace(/0{1,3}$/,'')+' 秒')+
        row('起流到首包',r.first_us===null?'未收到':soundMillis(r.first_us))+
        row('最后一包',lastPacket(r))+
        row('最长收包间隔',r.max_gap_us===null?(r.packets?'仅一包':'未收到'):soundMillis(r.max_gap_us))+
        row('完整包数',r.packets+' 包')+row('峰值',r.peak+' / 32768')+row('满幅样本',r.clipped+' 个')+'</dl>'+
        '<p>'+advice+h(soundDurations(r))+'</p><p class="small">时间按本机收到通知的时刻计算。无法据此判断是否丢包或漏字。</p>'+
        '<p class="tip">没有保存、播放或上传声音。关闭或离开窗口即清除此结果。</p>';
}
function soundEvent(v){
    const c=soundPanel;
    if(!c||c.closed||!c.confirmed&&v?.phase!=='stopped'||!c.token||v?.token!==c.token||v.type!=='soundcheck'||
       !Number.isSafeInteger(v.sequence)||v.sequence<=c.sequence)return;
    if(!soundHere(c)||!soundInTime(c)){
        closeSound();if($('#soundPanel'))dismiss();return;
    }
    const previous=c.phase;c.sequence=v.sequence;
    if(v.stop==='unknown'||v.stop==='requested'){
        if(v.stop==='unknown')rememberSoundWarning();
        soundStopped(c,soundInterruption(v,previous));return;
    }
    if(v.permission!==c.permission||v.phase==='stopped'||c.permission&&v.phase!=='connecting'||
        Object.hasOwn(v,'checkpoint')||Object.hasOwn(v,'stop')){
        const confirmed=c.confirmed&&c.permission===false&&v.permission===false&&v.phase==='stopped';
        const note=confirmed?soundInterruption(v,previous):c.permission&&v.permission===true?
            '请先核对系统蓝牙授权，再单独准备试音。':'本轮信息未确认，请重新核对。';
        soundStopped(c,note);return;
    }
    if(v.phase==='complete'){
        if(previous!=='measuring'||!soundReading(v.reading)){soundStopped(c,'计数不完整，不能确认本次结果。');return;}
        c.closed=true;
        soundDialog(soundResult(v.reading));soundDeadline(c,60000);return;
    }
    const phase=v.phase;
    if(!Number.isInteger(v.level)||v.level<0||v.level>100||
        !(phase==='connecting'&&previous==='connecting'||phase==='ready'&&previous==='connecting'||
          phase==='measuring'&&['ready','measuring'].includes(previous))){
        soundStopped(c,'收到的试音顺序不完整。');return;
    }
    c.phase=phase;
    if(phase!==previous){
        const waitRelease=phase==='ready'&&c.earlyPress;
        if($('#earlyVoice'))$('#earlyVoice').hidden=!waitRelease;
        soundDeadline(c,phase==='ready'?45000:15000);
        $('#soundPhase').textContent=waitRelease?'先松开语音键':phase==='ready'?'现在可以按住语音键':'请说一句短话，然后松开';
        $('#soundDetail').textContent=phase==='ready'?'例如“今天阳光很好”。说 2 至 3 秒，最长 6 秒。':
            '只统计音量和数据包。松开后等待遥控器确认结束。';
    }
    if($('#soundLevel'))$('#soundLevel').value=v.level;
}
async function startSound(c){
    if(!soundHere(c)||c.confirmed||!c.token||!soundInTime(c)){
        throw Error('本次确认已失效，请重新核对');
    }
    c.confirmed=true;c.phase='connecting';
    const lead=c.permission?'请按系统提示确认蓝牙权限':'正在核对遥控器，请先别按键';
    showSoundProgress(c,lead);
    soundDeadline(c,40000);
    try{
        const result=await api('soundcheck_confirm',{token:c.token,revision:c.revision,editorView:c.editorView,
            confirmed:true,permission:c.permission});
        if(c!==soundPanel||c.closed||c.sequence>=2)return;
        if(result?.token!==c.token||result.type!=='soundcheck'||result.phase!=='connecting'||result.sequence!==1){
            soundStopped(c,'没有收到本轮的启动确认。');return;
        }
        soundEvent(result);
    }catch{
        if(c===soundPanel&&!c.closed&&c.sequence<2)soundStopped(c,'启动结果未确认。请检查蓝牙权限和连接。');
    }
}
function showSoundProgress(c,lead){
    const gauge='<div class="sound-gauge"><div class="spread"><span>遥控器音量</span>'+badge('仅本机')+
        '</div><meter id="soundLevel" min="0" max="100" value="0" aria-label="本次试音音量"></meter></div>';
    soundDialog('<h3 role="status" id="soundPhase">'+h(lead)+'</h3>'+(c.permission?'':gauge)+
        '<p id="earlyVoice" role="status" hidden></p>'+
        '<p id="soundDetail">'+(c.permission?'这次仅申请权限。允许后请回来重新开始。':'确认这只遥控器支持按住说话后，才会显示开始提示。')+'</p>');
    if(c.earlyPress)soundVoiceHint(true);
    const stop=dom.dialog.querySelector('.dialog-body>.actions [data-action=dismiss]');
    stop.classList.add('danger');stop.textContent=c.permission?'取消':'停止并清除';
}
async function offerSound(mode){
    const permissionOnly=mode==='permission';
    if(permissionOnly&&!needsRadio(state,device))throw Error('蓝牙权限或设备已变化，请重新检查');
    if(soundPanel||!soundAllowed())throw Error('请在轻遥前台操作，先结束其他任务、确认休眠保护并退出隐私模式。');
    if(deviceKind(device)!=='single')throw Error('请先核对连接，只保留一只可确认的遥控器。');
    const c={turn:++soundSerial,ctx:contextVersion,page,view:activeView,editorView:state.editorView,revision:state.revision,
        generation:inventoryVersion,sequence:0,confirmed:false,closed:false,token:null,permissionOnly};
    soundPanel=c;
    soundDialog(permissionOnly?'<p role="status">正在核对蓝牙权限，不会收音。</p>':
        '<p role="status">正在检查本机条件，尚未开始试音。</p>');
    soundDeadline(c,30000);
    if(state.platform==='macos'&&['denied','restricted'].includes(device.radioAccess)){
        // Query existing permission only. Returning from Settings does not
        // necessarily generate a device-change notification.
        const current=await api('device').catch(()=>null);
        if(!soundHere(c))return;
        if(!current||!acceptInventory(current)||deviceKind(device)!=='single'){
            if(soundHere(c))soundStopped(c,'无法确认最新权限和设备状态。请重新检查。');
            return;
        }
        if(!soundHere(c))return;
        paintInventory();
        if(['denied','restricted'].includes(device.radioAccess)){
            c.closed=true;
            soundDialog('<p>需允许当前轻遥使用蓝牙。配对和蓝牙访问是两项设置。返回后再点本地试音，会重新检查权限。</p>'+
                btn('help','打开蓝牙权限','right','chip','data-key="bluetooth"'));return;
        }
    }
    let v;
    try{v=await api('soundcheck_prepare',{editorView:c.editorView,revision:c.revision});}
    catch(e){if(soundHere(c))soundStopped(c,e.message);else if(c===soundPanel&&!c.closed)closeSound();return;}
    if(!soundHere(c)||!soundInTime(c)||v?.type!=='soundcheck'||v.phase!=='preview'||v.sequence!==0||
        typeof v.permission!=='boolean'||!/^meter-[0-9a-f]{32}$/.test(v.token||'')){
        if(typeof v?.token==='string'&&/^meter-[0-9a-f]{32}$/.test(v.token))dropSound(c,v.token);
        if(c===soundPanel)soundStopped(c,'本次条件已经改变。请重新核对。');
        return;
    }
    c.token=v.token;c.permission=v.permission;
    if(permissionOnly&&!c.permission){
        soundStopped(c,'蓝牙权限已变化，请回到使用前检查重新核对。本次不会改为试音。');return;
    }
    showSoundPreview(c);
}
function showSoundPreview(c){
    const preview=c.permission?
        '<h3>先允许轻遥使用蓝牙</h3><p>系统可能弹出授权窗口。本次只申请蓝牙权限，不开始试音。允许后请回来重新操作。</p>':
        '<div class="spread"><h3>先点「准备试音」</h3>'+badge('尚未收音')+'</div>'+
        '<p>先别按键。看到「现在可以按住语音键」后，再按住遥控器的麦克风键说话。松开即结束，最长 6 秒。切出窗口或取消会作废。</p>'+
        '<p id="earlyVoice" role="status" hidden></p>';
    soundDialog(preview+'<p class="tip">不打开电脑麦克风，不保存或上传录音。不调用识别服务，不改草稿和默认音源。</p>',
        c.permission?'申请蓝牙权限':'准备试音',()=>startSound(c));
    if(c.earlyPress)soundVoiceHint(true);
}
window.addEventListener('blur',()=>{if(soundPanel){closeSound();if($('#soundPanel'))dismiss();}});
document.addEventListener('visibilitychange',()=>{if(document.hidden&&soundPanel){closeSound();if($('#soundPanel'))dismiss();}});
