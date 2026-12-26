// This dialog owns one remote-only check. It never receives sound samples,
// the active dictation model, or text from the user's editor.
let soundPanel=null,soundSerial=0;
function soundAllowed(){
    return state&&!state.private&&!state.locked&&!locking&&state.monitored&&
        !document.hidden&&document.hasFocus()&&!peerActive();
}
function soundHere(c){
    return c&&soundPanel===c&&soundAllowed()&&c.view===activeView&&c.page===page&&c.ctx===contextVersion&&
        c.revision===state.revision&&c.editorView===state.editorView&&c.generation===inventoryVersion&&
        dom.dialog.open&&!!$('#soundPanel');
}
function dropSound(c,token=c.token){
    if(!token)return;
    api('soundcheck_drop',{token}).catch(()=>null).then(v=>{
        if(c.turn!==soundSerial||state.locked||state.private)return;
        if(v?.stop==='inactive'||v?.stop==='retired')return;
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
function soundDeadline(c,ms){
    clearTimeout(c.timer);
    c.until=performance.now()+ms;
    c.wall=Date.now()+ms;
    c.timer=setTimeout(()=>{
        if(c!==soundPanel)return;
        const finished=c.closed;
        closeSound();if($('#soundPanel'))dismiss();
        notify(finished?'本次试音结果已清除。':'试音已到期。请松开语音键，没有自动重试。',!finished);
    },ms);
}
const soundInTime=c=>performance.now()<c.until&&Date.now()<c.wall;
function soundDialog(body,accept=null,run=null){
    confirmDialog('遥控器本地试音','<section id="soundPanel" class="stack">'+body+'</section>',accept,run,false,'soundcheck');
}
function soundStopped(c,reason){
    if(c!==soundPanel)return;
    if(!c.closed)dropSound(c);
    c.closed=true;
    soundDialog('<h3>本次没有可用结果</h3><p>'+h(reason)+'</p>'+
        '<p class="small" id="soundStopStatus" role="alert">请松开语音键。不会自动重新开始，也不会改用电脑麦克风。</p>');
    soundDeadline(c,60000);
}
function soundReading(r){
    if(!r||r.released!==true||Object.keys(r).length!==7)return false;
    const n=v=>Number.isSafeInteger(v)&&v>=0;
    return n(r.packets)&&r.packets<=400&&r.samples===240*r.packets&&
        n(r.peak)&&r.peak<=32768&&n(r.clipped)&&r.clipped<=r.samples&&
        (r.clipped>0)===(r.peak>=32767)&&n(r.held_us)&&r.held_us<6000000&&
        (r.packets?n(r.first_us)&&r.first_us<Math.min(6000000,r.held_us+80000):
            r.first_us===null&&!r.peak);
}
function soundResult(r){
    const label=!r.packets?'未收到音频包':!r.peak?'收到了静音信号':'收到遥控器声音';
    const advice=!r.packets?'确认遥控器仍连接，再单独试一次。':!r.peak?
        '遥控器回传了音频包，但没有测到非零信号。':r.clipped?
        '有采样达到满幅。若多次出现，可稍微离远一些再说话。':'已收到非零信号。';
    const row=(name,value)=>'<div><dt>'+name+'</dt><dd>'+h(value)+'</dd></div>';
    return '<div class="spread"><h3>'+label+'</h3>'+badge('已确认松键','good')+'</div><dl class="sound-numbers">'+
        row('有效音频', (r.samples/16000).toFixed(3)+' 秒')+
        row('起流到首包',r.first_us==null?'未收到':(r.first_us/1000).toFixed(1)+' 毫秒')+
        row('按住时长（控制通知）',(r.held_us/1000000).toFixed(3)+' 秒')+
        row('完整包数',r.packets+' 包')+row('峰值',r.peak+' / 32768')+row('满幅样本',r.clipped+' 个')+'</dl>'+
        '<p>'+advice+'</p><p class="small">首包从起流通知算起。这里只看信号，无法判断首尾字是否完整。</p>'+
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
    if(v.permission!==c.permission||v.phase==='stopped'||c.permission&&v.phase!=='connecting'){
        soundStopped(c,c.permission?'请先核对系统蓝牙授权，再单独准备试音。':'连接、格式、时间或前台状态发生变化。未确认正常收尾。');return;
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
        soundDeadline(c,phase==='ready'?45000:15000);
        $('#soundPhase').textContent=phase==='ready'?'现在可以按住语音键':'请说一句短话，然后松开';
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
    const gauge='<div class="sound-gauge"><div class="spread"><span>遥控器音量</span>'+badge('仅本机')+
        '</div><meter id="soundLevel" min="0" max="100" value="0" aria-label="本次试音音量"></meter></div>';
    soundDialog('<h3 role="status" id="soundPhase">'+lead+'</h3>'+(c.permission?'':gauge)+
        '<p id="soundDetail">'+(c.permission?'这次仅申请权限。允许后请回来重新开始。':'确认这只遥控器支持按住说话后，才会显示开始提示。')+'</p>');
    const stop=dom.dialog.querySelector('.dialog-body>.actions [data-action=dismiss]');
    stop.classList.add('danger');stop.textContent=c.permission?'取消':'停止并清除';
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
async function offerSound(){
    if(soundPanel||!soundAllowed())throw Error('请在轻遥前台操作，先结束其他任务、确认休眠保护并退出隐私模式。');
    if(deviceKind(device)!=='single')throw Error('请先核对连接，只保留一只可确认的遥控器。');
    const c={turn:++soundSerial,ctx:contextVersion,page,view:activeView,editorView:state.editorView,revision:state.revision,
        generation:inventoryVersion,sequence:0,confirmed:false,closed:false,token:null};
    soundPanel=c;
    soundDialog('<p role="status">正在检查本机条件，尚未开始试音。</p>');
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
    catch(e){if(soundHere(c))soundStopped(c,e.message);else if(c===soundPanel)closeSound();return;}
    if(!soundHere(c)||!soundInTime(c)||v?.type!=='soundcheck'||v.phase!=='preview'||v.sequence!==0||
        typeof v.permission!=='boolean'||!/^meter-[0-9a-f]{32}$/.test(v.token||'')){
        if(typeof v?.token==='string'&&/^meter-[0-9a-f]{32}$/.test(v.token))dropSound(c,v.token);
        if(c===soundPanel)soundStopped(c,'本次条件已经改变。请重新核对。');
        return;
    }
    c.token=v.token;c.permission=v.permission;
    const preview=c.permission?
        '<h3>先允许轻遥使用蓝牙</h3><p>系统可能弹出授权窗口。本次只申请蓝牙权限，不开始试音。允许后请回来重新操作。</p>':
        '<div class="spread"><h3>只试遥控器的麦克风</h3>'+badge('本机计数')+'</div>'+
        '<p>点击准备后，等出现“现在可以按住语音键”再说话。松开即结束，最长 6 秒。切出窗口或取消会作废。</p>';
    soundDialog(preview+'<p class="tip">不打开电脑麦克风，不保存或上传录音。不调用识别服务，不改草稿和默认音源。</p>',
        c.permission?'申请蓝牙权限':'准备试音',()=>startSound(c));
}
window.addEventListener('blur',()=>{if(soundPanel){closeSound();if($('#soundPanel'))dismiss();}});
document.addEventListener('visibilitychange',()=>{if(document.hidden&&soundPanel){closeSound();if($('#soundPanel'))dismiss();}});
