// One request, initiated in the foreground. No discovery timer or permission
// request on page load. UI timers only expire a choice or hide an old value.
let batterySheet=null,batteryTurn=0,batteryClock=null,batteryTimer;
const cancelledReadings=new Set();
function batteryText(){
    const sample=batteryClock;
    if(state?.private||state?.locked)return '电量未知 · 隐私保护中';
    if(batterySheet?.reading)return '正在核对电量…';
    const clock=Date.now();
    if(!sample||!device.matched)return '电量未知'+(sample?.note?' · '+sample.note:'');
    if(sample.value==null)return '电量未知'+(sample.note?' · '+sample.note:'');
    if(clock<sample.at||clock-sample.at>=120000||performance.now()>=sample.until)return '电量未知 · 上次读数已过期';
    return (sample.low?'电量偏低 · ':'电量 ')+sample.value+'% · '+
        new Date(sample.at).toLocaleTimeString([],{hour:'2-digit',minute:'2-digit',second:'2-digit'})+' 读取';
}
function paintBattery(){
    const box=$('#battery');
    if(box){
        box.textContent=batteryText();
        box.classList.toggle('badtext',!!batteryClock?.low&&box.textContent.startsWith('电量偏低'));
    }
    const button=$('[data-action="viewBattery"]');
    if(button)button.disabled=state.private||state.locked||!!batterySheet;
}
function hideBattery(){
    clearTimeout(batteryTimer);batteryClock=null;paintBattery();
}
function batteryLabel(meter){
    const value=meter?.value,age=meter?.age;
    if(!Number.isInteger(value)||value<0||value>100||!Number.isInteger(age)||age<0||age>=120000)return {note:meter?.note||''};
    return {value,low:meter.low===true,at:Date.now()-age,until:performance.now()+120000-age};
}
function batteryNotice(meter){
    if(cancelledReadings.has(meter?.source)||cancelledReadings.has(meter?.active))return;
    if(batterySheet?.reading&&!batterySheet.accepted&&meter?.source===batterySheet.token){
        // A native result may beat the browser reply carrying its HID
        // snapshot. Only use the pair from this exact read.
        batterySheet.early=meter;batterySheet.arrived=performance.now();
        return;
    }
    clearTimeout(batteryTimer);
    batteryClock=(!document.hidden&&document.hasFocus())?batteryLabel(meter):null;
    if(batteryClock?.value!=null)batteryTimer=setTimeout(paintBattery,120001-meter.age);
    const c=batterySheet;
    if(c?.token&&meter?.active!==c.token){
        clearTimeout(c.timer);batterySheet=null;batteryTurn++;
        if($('#powerRead')&&dom.dialog.open)dismiss();
        if(c.sameView()&&meter?.active==null)notify(meter?.note||batteryText(),!batteryClock||batteryClock.value==null);
    }
    paintBattery();
}
function releaseBattery(token){
    if(!token)return;
    cancelledReadings.add(token);
    api('battery_drop',{token}).catch(()=>notify('未收到停止回执，请先核对设备状态',true));
    setTimeout(()=>cancelledReadings.delete(token),125000);
}
function closeBattery(){
    const c=batterySheet;
    if(!c)return;
    clearTimeout(c.timer);batterySheet=null;batteryTurn++;
    releaseBattery(c.token);
    hideBattery();
}
function limitBattery(c){
    clearTimeout(c.timer);
    c.timer=setTimeout(()=>{
        if(c!==batterySheet)return;
        closeBattery();
        if($('#powerRead')&&dom.dialog.open)dismiss();
        notify('电量核对已超时，请重试',true);
    },Math.max(0,c.until-performance.now()));
}
async function viewBattery(){
    const revision=state.revision,view=activeView,context=contextVersion;
    const sameView=()=>page==='remote'&&view===activeView&&contextVersion===context&&revision===state.revision&&
        !state.private&&!state.locked&&!document.hidden&&document.hasFocus();
    if(batterySheet||dom.dialog.open||!sameView())return;
    endInventory();
    const turn=++batteryTurn,c={sameView,until:performance.now()+30000};
    batterySheet=c;hideBattery();limitBattery(c);
    let response;
    try{response=await api('battery_prepare',{revision});}
    catch(e){if(c===batterySheet){closeBattery();throw e;}return;}
    if(turn!==batteryTurn||c!==batterySheet||!sameView()||dom.dialog.open||performance.now()>=c.until){
        releaseBattery(response.token);if(c===batterySheet)closeBattery();return;
    }
    c.token=response.token;
    confirmDialog('读取遥控器电量','<p id="powerRead">仅核对已连接的一只 RC003，读取一次电量。请保持窗口在前台。</p>'+
        '<p class="small">需要已有的蓝牙权限。不会开启麦克风、传送声音或在后台定时读取。读数最多显示两分钟。</p>',
        '读取一次',async()=>{
            if(c!==batterySheet||!sameView()||c.reading||performance.now()>=c.until)throw Error('本次已过期，请重新查看');
            c.reading=true;c.until=performance.now()+30000;limitBattery(c);paintBattery();
            confirmDialog('正在读取电量','<p id="powerRead" role="status">正在核对遥控器身份和电量。关闭可取消本次读取。</p>',null,null,false,'battery');
            try{
                const answer=await api('battery_read',{revision,token:c.token,confirmed:true});
                if(c!==batterySheet||!sameView())return;
                acceptInventory(answer.device);paintInventory();
                if($('#remoteBadge'))$('#remoteBadge').innerHTML=hardwareBadge();
                $('.handset')?.classList.toggle('connected',!!device.matched);
                c.accepted=true;
                voiceEvent(answer.state);
                if(c===batterySheet&&c.early){
                    const age=c.early.age==null?null:c.early.age+Math.ceil(performance.now()-c.arrived);
                    batteryNotice({...c.early,age});
                }
            }catch(e){
                if(c===batterySheet){closeBattery();dismiss();report(e);}
            }
        },false,'battery');
}
document.addEventListener('visibilitychange',()=>{
    if(!document.hidden)return;
    if(batterySheet){closeBattery();if($('#powerRead'))dismiss();}
    hideBattery();
});
