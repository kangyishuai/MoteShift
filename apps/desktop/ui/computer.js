// A focused button shared by start and finish. The stage at key-down
// must still be the same at release. A level update never replaces it.
let micSheet=null,computerPanel=null,micSequence=0,micTimer;
function closeComputer(){
    micSequence++;clearTimeout(micTimer);
    const list=micSheet,active=computerPanel;
    micSheet=null;computerPanel=null;
    const failed=()=>{if(!state.locked&&!state.private)notify('未确认停止。请用系统托盘或菜单栏急停，并检查麦克风状态。',true);};
    if(list)api('voice_unlist',{list}).catch(failed);
    if(active)api('voice_cancel',{job:active.job}).then(event=>{
        if(page==='voice'&&!state.locked&&!state.private&&!computerPanel&&active.view===activeView&&active.ctx===contextVersion)voiceEvent(event);
    }).catch(async()=>{
        failed();
        if(page==='voice'&&!state.locked&&!state.private&&!computerPanel)await speechRefresh().catch(()=>{});
    });
}
function micCurrent(p){
    return !!p&&p===computerPanel&&p.view===activeView&&p.ctx===contextVersion&&p.revision===state.revision&&
        p.focus===focusCycle&&page==='voice'&&dom.dialog.open&&document.hasFocus()&&!document.hidden&&
        !state.private&&!state.locked&&voiceStatus.destination?.tag===p.destination;
}
// Suppress browser button activation. Both edges must belong to the
// same key, device choice, stage and focused control. An unavailable key
// press stays unavailable even if opening finishes while it is held.
function computerKey(e,down){
    const p=computerPanel,b=e.target;
    if(!p)return false;
    const key=e.key==='Enter'||e.key===' '||e.code==='Space'?(e.code||e.key):'';
    if(!key||b?.id!=='tapMic'){
        p.key=null;return false;
    }
    e.preventDefault();
    cancelGestures();
    const ready=()=>micCurrent(p)&&!p.busy&&b.isConnected&&document.activeElement===b&&
        !e.altKey&&!e.ctrlKey&&!e.metaKey&&!e.shiftKey&&!e.isComposing&&e.keyCode!==229&&
        b.getAttribute('aria-disabled')!=='true'&&['armed','live'].includes(b.dataset.step);
    if(down){
        if(e.repeat)return true;
        if(p.key){p.key=null;return true;}
        if(ready())p.key={button:b,key,step:b.dataset.step};
    }else{
        const prior=p.key;p.key=null;
        if(prior?.key===key&&prior.button===b&&prior.step===b.dataset.step&&ready())b.click();
    }
    return true;
}
function micCaption(step){
    return ({armed:'按 OK 开始',opening:'正在打开麦克风…',live:'再按 OK 完成并识别',finishing:'正在收尾…'})[step];
}
function reflectMic(event){
    const p=computerPanel;
    if(!p)return;
    const c=event.computer;
    if(!c||c.job!==p.job||event.job!==p.job){
        computerPanel=null;
        if(p.focus===focusCycle&&$('#tapMic'))dismiss();
        return;
    }
    const b=$('#tapMic');
    if(!b||p.focus!==focusCycle||!micCaption(c.step)||c.name!==p.name){
        closeComputer();return;
    }
    const before=b.dataset.step;
    b.dataset.step=c.step;
    b.textContent=micCaption(c.step);
    b.setAttribute('aria-disabled',String(p.busy||!['armed','live'].includes(c.step)));
    if(before!==c.step){cancelGestures();p.key=null;p.pointer=null;}
    const caption=c.step==='armed'?'尚未开麦 · 请在 45 秒内开始':c.step==='opening'?'等到显示正在听再说话':
        c.step==='live'?'正在听 · 从按键开始最多 90 秒':'正在保留尾音，仍可取消';
    if($('#tapStatus').textContent!==caption)$('#tapStatus').textContent=caption;
    $('#tapLevel').style.width=Math.max(0,Math.min(100,event.level||0))+'%';
}
function showComputer(event,service,terms){
    micSheet=null;clearTimeout(micTimer);
    const c=event.computer;
    if(!c||c.step!=='armed'||event.job!==c.job)throw Error('未能核对本次收音，请重新开始');
    const p={job:c.job,name:c.name,view:activeView,ctx:contextVersion,revision:state.revision,busy:false,destination:event.destination.tag};
    computerPanel=p;
    confirmDialog('电脑麦克风',
        '<div class="panel inset stack tap-status"><div class="line">'+tile('voice')+'<div><b>'+h(p.name)+'</b><p id="tapStatus" class="small" role="status"></p></div></div>'+
        '<div class="level"><i id="tapLevel" style="width:0"></i></div>'+
        btn('tapMic','按 OK 开始','voice','primary','id="tapMic" aria-disabled="true"')+'</div>'+
        '<p class="small">轻按一次开始，等到显示正在听再说。再次轻按完成后会把本段声音'+(terms?'和所选热词':'')+'送给「'+h(service.name)+'」。不自动写入其他应用。</p>'+
        '<p class="small">可用遥控器 OK、键盘回车，也可点按钮。关闭或失焦立即取消，已交付的内容无法收回。</p>',
        null,null,false,'mic');
    p.focus=focusCycle;
    const b=$('#tapMic');
    b.addEventListener('pointerdown',()=>{p.key=null;p.pointer=p.busy||b.getAttribute('aria-disabled')==='true'?null:b.dataset.step;});
    b.addEventListener('blur',()=>{p.key=null;p.pointer=null;});
    b.addEventListener('click',event=>{
        if(event.detail>0&&p.pointer!==b.dataset.step){event.preventDefault();event.stopPropagation();}
        p.pointer=null;
    });
    reflectMic(event);
    b.focus();
}
async function tapMic(b){
    const p=computerPanel,step=b.dataset.step;
    if(!micCurrent(p)||p.busy||!b.isConnected||b.getAttribute('aria-disabled')==='true'||
        p.job!==voiceStatus.job||step!==voiceStatus.computer?.step||!['armed','live'].includes(step))return;
    p.busy=true;p.key=null;b.setAttribute('aria-disabled','true');
    try{
        const event=await api(step==='armed'?'voice_begin':'voice_finish',{job:p.job,revision:p.revision,confirmed:true});
        if(micCurrent(p)){
            // A native sample can arrive before the initiating IPC reply.
            if(voiceStatus.computer?.step==='live'&&event.computer?.step==='opening')return;
            voiceEvent(event);
        }
    }catch(error){
        if(computerPanel===p){closeComputer();dismiss();notify(error.message,true);}
    }finally{
        p.busy=false;
        if(computerPanel===p)reflectMic(voiceStatus);
    }
}
document.addEventListener('visibilitychange',()=>{
    if(document.hidden&&(computerPanel||micSheet)){closeComputer();dismiss();}
});
