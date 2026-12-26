// Versioned local HID snapshots. A notification invalidates earlier reads;
// it never implies that a key arrived or that speech is ready.
let inventoryVersion=0n,inventoryTurn=0n,inventoryFollow=null;
function numberStamp(raw){
    return typeof raw==='string'&&/^(0|[1-9][0-9]{0,19})$/.test(raw)?BigInt(raw):null;
}
function updateDeviceSnapshot(value){
    device=value;
    if(readingTrial&&deviceKind(device)!=='single')clearReading();
    // The platform can return a newer count without a change notification.
    const help=$('#pairingHelp');
    if(help&&dom.dialog.open&&help.dataset.kind!==deviceKind(device))dismiss();
}
function acceptInventory(next){
    const generation=numberStamp(next?.generation),turn=numberStamp(next?.turn);
    if(generation==null||turn==null){
        if(generation==null&&turn==null&&!next?.matched)updateDeviceSnapshot({});
        return false;
    }
    if(generation<inventoryVersion||turn<=inventoryTurn)return false;
    if(generation>inventoryVersion)inventoryChanged(next,true);
    inventoryVersion=generation;inventoryTurn=turn;
    updateDeviceSnapshot({...next,checkedAt:Date.now()});
    return true;
}
function connectionLabel(){
    if(device.changed)return device.watching?'设备列表有变，请重新核对。':'系统通知不可用，请手动核对。';
    if(!device.checkedAt)return '尚未取得设备列表。';
    const at=new Date(device.checkedAt).toLocaleTimeString([],{hour:'2-digit',minute:'2-digit',second:'2-digit'});
    return at+' 核对 · '+(device.watching?'已接入设备变化提醒':'仅本次快照，请手动复查');
}
function inventoryPanel(){
    return '<div id="inventoryPanel" class="inset stack">'+
        '<div class="spread"><b>连接状态</b>'+btn('checkInventory','核对连接','refresh','chip')+'</div>'+
        '<small id="inventoryLabel" role="status">'+h(connectionLabel())+'</small>'+
        '<div class="spread"><small id="followLabel"></small>'+btn('followInventory','临时复查','','chip')+'</div>'+
        '<div class="actions" id="pairHelpOptions"></div></div>';
}
function paintInventory(){
    if(!state||state.locked)return;
    const button=$('[data-action="followInventory"]');
    if(button){
        button.disabled=!inventoryFollow&&(!device.watching||!state.monitored||state.private);
        button.textContent=inventoryFollow?'停止复查':'临时复查';
        $('#inventoryLabel').textContent=connectionLabel();
        $('#followLabel').textContent=inventoryFollow?'本页内 · 还可复查 '+inventoryFollow.left+' 次':
            '按键与收音需分别核对';
    }
    const help=$('#pairHelpOptions');
    if(help){
        const body=pairHelpButton();
        if(help.querySelector('button')?.dataset.kind!==deviceKind(device)||!body)help.innerHTML=body;
        help.hidden=!body;
    }
    if($('#remoteBadge'))$('#remoteBadge').innerHTML=hardwareBadge();
    if($('#pairStatus'))$('#pairStatus').textContent=guideLabels[deviceKind(device)];
    if(checkRun&&$('#practice'))refreshPractice();
    paintBattery();
}
function endInventory(){
    const c=inventoryFollow;
    if(!c)return;
    inventoryFollow=null;
    clearTimeout(c.timer);clearTimeout(c.expiry);
    if(c.token)api('inventory_drop',{token:c.token}).catch(()=>{});
    paintInventory();
}
function canFollow(c){
    return c===inventoryFollow&&page==='remote'&&activeView===c.view&&contextVersion===c.ctx&&
        state.revision===c.revision&&!state.private&&!state.locked&&document.hasFocus()&&!document.hidden&&
        c.left>0&&performance.now()<c.until&&Date.now()<c.wall;
}
function followInventory(){
    if(inventoryFollow){endInventory();return;}
    const ctx=contextVersion,view=activeView,revision=state.revision;
    confirmDialog('临时复查设备列表','<p>只在遥控器页保持前台时，收到系统的设备变化通知后再核对。两分钟内最多四次。离开本页、失焦或打开其他操作会结束。</p>'+
        '<p class="small">仅检查本机设备列表。不会扫描蓝牙、配对、读取按键、开麦或自动恢复操作。Windows 接入其他输入设备也可能触发复查。</p>',
        '开启两分钟',async()=>{
            if(inventoryFollow||view!==activeView||ctx!==contextVersion||revision!==state.revision||page!=='remote'||!document.hasFocus())return;
            const c={ctx,view,revision,left:4,until:performance.now()+120000,wall:Date.now()+120000,next:0};
            inventoryFollow=c;
            try{
                const answer=await api('inventory_follow',{confirmed:true,revision});
                if(!canFollow(c)||!dom.dialog.open){
                    api('inventory_drop',{token:answer.token}).catch(()=>{});
                    if(c===inventoryFollow)endInventory();
                    return;
                }
                c.token=answer.token;
                c.expiry=setTimeout(()=>{if(c===inventoryFollow)endInventory();},Math.max(0,c.until-performance.now()));
                paintInventory();
                if(numberStamp(answer.generation)<inventoryVersion)scheduleInventory();
            }catch(e){if(c===inventoryFollow){endInventory();throw e;}}
        },false,'inventory');
}
function scheduleInventory(){
    const c=inventoryFollow;
    if(!c?.token)return;
    clearTimeout(c.timer);
    c.timer=setTimeout(async()=>{
        if(c!==inventoryFollow)return;
        if(!canFollow(c)||dom.dialog.open){endInventory();return;}
        const generation=inventoryVersion;
        c.next=performance.now()+2200;
        try{
            const answer=await api('inventory_refresh',{revision:c.revision,token:c.token});
            if(c!==inventoryFollow)return;
            if(!canFollow(c)){endInventory();return;}
            c.left=answer.left;
            if(generation===inventoryVersion)acceptInventory(answer.device);
            paintInventory();
            if(!c.left)endInventory();
        }catch{
            if(c===inventoryFollow){endInventory();notify('自动复查已结束，请手动核对连接',true);}
        }
    },Math.max(750,c.next-performance.now()));
}
async function checkInventory(){
    const view=activeView,ctx=contextVersion;
    endInventory();
    const answer=await api('device');
    if(page!=='remote'||view!==activeView||ctx!==contextVersion||state.locked||!document.hasFocus())return;
    if(!acceptInventory(answer))return;
    paintInventory();notify(guideLabels[deviceKind(device)]);
}
function inventoryChanged(change,ready=false){
    const generation=numberStamp(change.generation);
    if(generation==null||generation<=inventoryVersion)return;
    inventoryVersion=generation;updateDeviceSnapshot({generation:change.generation,changed:true,watching:change.watching===true});
    if(!state)return;
    if(!device.watching)endInventory();
    clearReading();
    if(page==='windows')endWindowList('设备已变化，请重新读取本机窗口。');
    closeEquipment();onHintInventoryChange();
    if(soundPanel)soundInventoryChanged();
    if(rehearsal||$('#keyReportPreview')){dropReport();dismiss();}
    if(taskWindow)rejectWindowTask(taskWindow);
    cancelGestures();endPicker();pointPress=null;deckPress=null;
    if(computerPanel)computerPanel.key=null;
    holdStamp=null;clearTimeout(unlockTimer);
    if(state.locked){if($('#unlockNote'))$('#unlockNote').textContent='设备已变化，请从头解锁。';return;}
    if(batterySheet||livePrompt||liveOwner||liveConfirming||$('#standbyDuration')||$('#remoteAudioPlan')){
        closeBattery();leaveLive();if(dom.dialog.open)dismiss();
    }
    hideBattery();
    if(checkRun&&$('#practice')){
        clearTimeout(checkRun.expiry);clearTimeout(checkRun.timeout);
        checkRun={id:++checkSerial,generation:null,window:{},hint:'设备已变化，计数已清除。请先核对连接。'};
        refreshPractice();
    }
    if(ready)return;
    if($('#guide')&&dom.dialog.open)showGuide();
    if(page==='home')render();
    paintInventory();
    if(!state.private&&document.hasFocus()&&!document.hidden)notify('设备列表已变化，按键和收音需要重新核对');
    scheduleInventory();
}
document.addEventListener('visibilitychange',()=>{if(document.hidden)endInventory();});
