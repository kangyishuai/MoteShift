// This guide only interprets existing local observations. It never opens
// audio, checks a credential or probes an endpoint.
function deviceKind(d){
    if(d.changed)return 'changed';
    if(d.count>1)return 'multiple';
    if(d.inventory_complete===false||d.identity==='uncertain')return 'uncertain';
    if(d.matched===true&&d.count===1)return 'single';
    return d.count===0&&d.matched===false?'absent':'uncertain';
}
const guideLabels={changed:'设备列表已变化',single:'检测到一只 RC003',multiple:'检测到多个候选设备',absent:'连接你的遥控器',uncertain:'还不能确认遥控器'};
const guideTips={
    changed:'请重新核对连接。按键观察、遥控器收音和转接不会自行恢复。',
    single:'按键和语音需要分别核对。轻遥只在前台处理导航，系统仍可能响应原键。',
    multiple:'只保留要使用的 RC003 处于连接状态，再重新检查。轻遥不会猜测你要用哪一只。',
    absent:'先到系统蓝牙设置配对 RC003。也可以跳过配对，先试试草稿和窗口切换。',
    uncertain:'设备列表或身份不完整。请检查蓝牙连接并重新检查，暂时可以用键盘和鼠标。'
};
function pairHelpButton(){
    const kind=deviceKind(device);
    if(!state||state.locked||state.private||!['absent','multiple','uncertain'].includes(kind))return '';
    return btn('pairingHelp',kind==='absent'?'配对图解':'连接帮助','','textbtn','data-kind="'+kind+'"');
}
function pairingHelp(button){
    if(!button?.isConnected||state.locked||state.private||button.dataset.kind!==deviceKind(device)||
        !['absent','multiple','uncertain'].includes(button.dataset.kind))return;
    if(!button.closest(dom.dialog.open?'#guide':'#page'))return;
    endInventory();
    const mac=state.platform==='macos',kind=button.dataset.kind;
    const settings=mac?'系统设置 → 蓝牙':'设置 → 蓝牙和设备';
    const open=btn('help','打开系统蓝牙','bluetooth','primary','data-key="pairing"');
    const next='<div class="actions">'+open+'</div><p class="small">连好后回到轻遥，点「核对连接」或「重新检查」。按键与语音需分别核对。</p>';
    let content;
    if(kind!=='absent'){
        const info=kind==='multiple'?'检测到多只候选。请只保留要使用的遥控器连接，再重新检查。':'设备列表或身份尚未核实。请先在系统里确认连接，再回到轻遥检查。';
        content='<p>'+info+'</p><p class="tip">不确定是哪一只时，请保留现有配对。仅凭设备名不能确认身份。</p>'+next;
    }else{
        const find=mac?'在「附近的设备」中找到小米遥控器，点「连接」。':'点「添加设备 → 蓝牙」，等小米遥控器出现，选择一次。';
        const stale=mac?'<details class="pair-options"><summary>旧设备还在，却没有「连接」按钮</summary>'+
            '<p>先把指针停在旧条目上。若没有新设备出现且仍无法连接，确认是这只小米遥控器，并且愿意重新配对，再点右侧的 ⓘ →「忽略此设备」。也可以按住 Control 点旧条目，选择「忽略」。</p>'+
            '<p class="small">这会移除这只遥控器在 Mac 上的蓝牙记录。随后重新长按图示两键，再从附近设备连接。切回另一台电脑时也可能需要重配。</p></details>':
            '<details class="pair-options"><summary>能搜到，但连接失败</summary>'+
            '<p>把遥控器靠近电脑的蓝牙天线。关闭后重新打开「添加设备」，再次按住图示两键。只选这只遥控器，不要先卸载驱动。</p></details>';
        content='<div class="pair-steps"><div class="pair-figure">'+handset(false,null,true)+'</div>'+
            '<div class="stack"><h3>同时按住房子键和三横线键</h3><ol class="steps">'+
            '<li>如果遥控器还连着另一台电脑，先只断开它。保留键鼠连接。</li>'+
            '<li>打开「'+settings+'」。将遥控器靠近电脑，同时长按左侧的房子键和三横线键。</li>'+
            '<li>'+find+'</li></ol>'+next+'</div></div>'+stale;
    }
    confirmDialog('连接小米遥控器','<div class="stack" id="pairingHelp" data-kind="'+kind+'">'+content+
        '<small>重新连接遥控器，无需移除「双机互联」的电脑配对。</small></div>',null,null);
}
function deviceAccessLabel(d,key){
    const detail={microphone:d.microphoneAccess,read:d.eventAccess,bluetooth:d.radioAccess}[key];
    return detail?accessLabel(detail):d[key]===true?'可用':d[key]===false?'未获许可或暂不可用':'尚未核对';
}
function needsRadio(data,d){
    return data.platform==='macos'&&data.monitored&&!data.private&&!data.locked&&
        deviceKind(d)==='single'&&d.bluetooth===false&&d.radioAccess==='undecided';
}
function checklist(data,d){
    const p=data.preferences,mac=data.platform==='macos',single=deviceKind(d)==='single',pc=p.microphone==='computer';
    const list=[];
    const add=(title,flag,explain,button,action,ready=false)=>list.push({title,flag,explain,button,action,ready});
    if(data.locked)return [];
    if(data.private){
        add('隐私模式','已暂停','当前不接收任务提示、不收音，也不导出内容。退出前先检查草稿。','查看隐私设置','privacy');
        return list;
    }
    if(!data.monitored)add('离开电脑时','手动锁定','休眠或会话通知不可用。离开时请用口袋锁，托盘也可锁定。','重新检查','refresh');
    const kind=deviceKind(d);
    add('遥控器',({changed:'重新核对',single:'已找到',multiple:'需要选择',absent:'未连接',uncertain:'待核对'})[kind],
        single?'只读练习会单独核对来源。练习时不要按电源和音量键。':guideTips[kind],
        single?'查看键位':kind==='changed'?'重新检查':'蓝牙配对',single?'remote':kind==='changed'?'refresh':'pairing',single);
    if(single){
        const readMissing=mac&&d.read!==true;
        add(readMissing?'按键来源':'前台按键',readMissing?'输入监控 · '+accessLabel(d.eventAccess):'待练习',
            readMissing?'要核对按键来源，先在访达中找到正在运行的轻遥，再把它拖入「输入监控」列表，手动打开开关。':'练习时分开统计窗口和遥控器。能收到按键不代表可以拦截原动作。',
            readMissing?'打开输入监控':'去练习',readMissing?'read':'practice');
    }
    const request=needsRadio(data,d);
    if(pc&&!mac)add('电脑麦克风','权限未检测',
        '在语音草稿中准备听写时再列出可选设备。没有合适的输入时，可在系统的麦克风隐私设置中核对。','去语音草稿','voice');
    else if(pc)add('电脑麦克风',d.microphone===true?'权限可用':accessLabel(d.microphoneAccess),
        '听写前选择具体的输入设备。未选定时不打开麦克风，不自动切换音源。',
        d.microphone===true?'查看音源':'麦克风设置',d.microphone===true?'general':'microphone',d.microphone===true);
    else if(!request){
        const permission=single&&mac&&d.bluetooth!==true;
        add('遥控器麦克风',!single?'等待连接':permission?'蓝牙 · '+accessLabel(d.radioAccess):'待试用',
            !single?'连接后再试，或在设置中手动改为电脑麦克风。':permission?
            '配对后还需要允许蓝牙访问。'+(data.monitored?'可从本地试音单独申请。':'请先核对会话保护。'):
            '听写前请先核对识别服务。'+(data.monitored?'只想确认遥控器有没有声音，可以单独做本地试音。':''),
            permission?'蓝牙权限':'查看音源',permission?'bluetooth':'general');
    }
    if(request)add('遥控器麦克风','蓝牙 · 尚未决定',
        '系统已连接遥控器。当前轻遥还要单独申请蓝牙访问。下一步只核对申请，不会收音。','查看蓝牙申请','requestRadio');
    else if(single&&data.monitored)add('只试遥控器','可选检查',
        '用一小段话检查按住收音和松键。无需配置识别服务，不会使用电脑麦克风。','本地试音','soundCheck');
    if(data.monitored)add('电脑音频设备','可选检查','单独确认后查看系统列出的输入和输出及默认格式。不打开录音或播放流。','核对设备','equipment');
    const service=p.services.find(v=>v.kind==='asr'&&v.id===p.selected.asr);
    if(!service||data.asrStatus==='missing')add('语音识别','未选择','选择一个识别服务。没有服务时仍可在本机手动编辑。','选择服务','services');
    else if(data.asrStatus==='blocked')add('语音识别','设置不匹配','核对服务地址、字段映射和处理范围。不会自动改用另一项服务。','检查设置','services');
    else add('语音识别','已配置',service.name+' · '+modeNames[service.boundary]+'。未检查当前连接。服务测试需要另行确认，可能收费。','核对服务','services');
    const saved=data.recognizerPoint;
    if(saved?.id&&saved.id!==service?.id){
        const previous=p.services.find(v=>v.kind==='asr'&&v.id===saved.id);
        if(previous)add('记住的识别服务',saved.allowed?'可核对':'范围受限',
            previous.name+' · 只在确认后切换，不补发旧录音。','查看记录','services');
    }
    if(mac&&d.accessibility!==true)add('窗口定位','可选权限','可以先浏览应用。要定位到具体窗口，需在系统设置里允许辅助功能。','辅助功能','accessibility');
    return list;
}
async function guideObservations(){
    const [fresh,checked]=await Promise.all([api('snapshot'),api('device').catch(()=>({}))]);
    if(fresh.locked||fresh.private!==state.private||fresh.revision!==state.revision)throw Error('工作区已改变，请返回主页重新检查');
    return {fresh,checked};
}
function updateGuideState({fresh,checked}){
    acceptInventory(checked);
    state.monitored=fresh.monitored;state.asrStatus=fresh.asrStatus;state.recognizerPoint=fresh.recognizerPoint;
    if(page==='home')render();else paintInventory();
}
async function inspectGuide(button){
    if(!button?.isConnected||state.locked||!document.hasFocus())return;
    const view=activeView,ctx=contextVersion,cycle=focusCycle,rev=state.revision;
    const observations=await guideObservations();
    if(!button.isConnected||dom.dialog.open||!document.hasFocus()||view!==activeView||
        ctx!==contextVersion||cycle!==focusCycle||state.locked||rev!==state.revision)return;
    // Keep unsaved settings controls intact if this came from the settings tab.
    updateGuideState(observations);
    showGuide();
}
const inputGuideLinks=new WeakMap(),radioGuideLinks=new WeakMap();
function guideCard(card){
    const lead='<div class="line"><b>'+h(card.title)+'</b>'+badge(card.flag,card.ready?'good':'')+
        '</div><small>'+h(card.explain)+'</small>';
    const open=btn('guideNext',card.button,'right','chip','data-key="'+h(card.action)+'"');
    if(card.action==='pairing')return '<section class="check-item"><div>'+lead+'</div><div class="actions">'+open+pairHelpButton()+'</div></section>';
    if(card.action!=='read')return '<section class="check-item"><div>'+lead+'</div>'+open+'</section>';
    return '<section class="check-item" id="guideInput"><div>'+lead+runningBuild()+
        '<div class="actions">'+btn('guideNext','在访达中显示轻遥','folder','chip','data-key="show_app"')+open+'</div>'+
        '<small>返回后可再开「使用前检查」。不授权也能练习，普通键盘同样计入窗口一列。</small>'+
        btn('guideNext','先练窗口按键','remote','chip','data-key="windowPractice"')+'</div></section>';
}
function showGuide(){
    const cards=checklist(state,device);
    if(!cards.length)return;
    const body='<div id="guide" class="stack"><p class="small">这里只看本机状态和已保存的设置，不录音，不发送测试请求。系统权限由你决定。</p>'+
        cards.map(guideCard).join('')+'</div>';
    confirmDialog('使用前检查',body,'重新检查',async()=>{
        const view=activeView,context=contextVersion;
        const cycle=focusCycle;
        const observations=await guideObservations();
        if(cycle===focusCycle&&document.hasFocus()&&dom.dialog.open&&$('#guide')&&activeView===view&&contextVersion===context&&!state.locked){
            updateGuideState(observations);
            showGuide();notify('已更新本机状态');
        }
    });
    const radio=$('#guide [data-key=requestRadio]');
    if(radio)radioGuideLinks.set(radio,{label:radio.textContent,view:activeView,ctx:contextVersion,
        revision:state.revision,generation:inventoryVersion});
    for(const b of $$('#guideInput button')){
        inputGuideLinks.set(b,{key:b.dataset.key,label:b.textContent,view:activeView,ctx:contextVersion,
            revision:state.revision,device:inventoryVersion});
    }
}
function validGuideInput(b){
    const prior=inputGuideLinks.get(b);
    return !!prior&&b.isConnected&&!!$('#guideInput')?.contains(b)&&prior.key===b.dataset.key&&prior.label===b.textContent&&
        prior.view===activeView&&prior.ctx===contextVersion&&prior.revision===state.revision&&prior.device===inventoryVersion&&
        !state.locked&&!state.private&&state.platform==='macos'&&deviceKind(device)==='single'&&device.read!==true;
}
function validRadioGuide(b){
    const record=radioGuideLinks.get(b);
    return !!record&&b.isConnected&&$('#guide')?.contains(b)&&b.dataset.key==='requestRadio'&&record.label===b.textContent&&
        record.view===activeView&&record.ctx===contextVersion&&record.generation===inventoryVersion&&
        record.revision===state.revision&&needsRadio(state,device);
}
async function guideNext(b){
    if(!b.isConnected||b.disabled||state.locked||!$('#guide')?.contains(b)||!dom.dialog.open||
        !document.hasFocus()||document.hidden)return;
    const k=b.dataset.key;
    if(radioGuideLinks.has(b)||k==='requestRadio'){
        if(!validRadioGuide(b))throw Error('蓝牙权限或设备已变化，请重新检查');
        await offerSound('permission');return;
    }
    if(inputGuideLinks.has(b)||['windowPractice','show_app','read'].includes(k)){
        if(!validGuideInput(b))throw Error('条件已经变化，请重新检查');
        if(k==='windowPractice'){practice();return;}
        if(k!=='show_app'&&k!=='read')return;
        const buttons=$$('#guideInput button');
        for(const item of buttons)item.disabled=true;
        try{await openSystemSetting(k);}
        catch(error){if(validGuideInput(b)&&dom.dialog.open)throw error;}
        finally{for(const item of buttons)if(item.isConnected)item.disabled=false;}
        return;
    }
    if(!checklist(state,device).some(c=>c.action===k))throw Error('条件已经变化，请重新检查');
    if(k==='refresh'){
        dom.dialog.querySelector('[data-action="accept"]')?.click();return;
    }
    if(k==='equipment'){await offerAudioCheck();return;}
    if(k==='practice'){practice();return;}
    if(k==='soundCheck'){await offerSound();return;}
    if(['privacy','general','services','remote','voice'].includes(k)){
        guideLocation(k==='services'?'service':k);return;
    }
    await openSystemSetting(k);
}
function guideLocation(k){
    const general=page==='settings'&&tab==='general'&&$('#mic');
    if(general&&k==='general'){
        lastFocus=general;dismiss();return;
    }
    const navigate=()=>{
        if(['remote','voice','cable'].includes(k)){go(k);return;}
        tab=k;go('settings');
    };
    const p=state.preferences;
    if(general&&(general.value!==p.microphone||$('#theme').value!==p.theme||Number($('#scale').value)!==p.scale||$('#motion').checked!==p.reduce_motion)){
        dropEquipment();
        confirmDialog('离开通用设置','<p>当前音源或外观有未保存的修改。取消后可先保存，再打开其他页面。</p>',
            '放弃更改并前往',navigate,true);
    }else navigate();
}
async function openSystemSetting(key){
    if(!document.hasFocus()||state.locked)throw Error('请回到轻遥前台');
    const mac=state.platform==='macos';
    if(mac&&key==='show_app'){
        if(state.private)throw Error('请先退出隐私模式');
        try{await api('help',{key});}
        catch{throw Error('未能在访达中定位。请核对是否从 MoteShift.app 启动，再回到轻遥重试。');}
        return;
    }
    const destinations=mac?{pairing:'系统设置 → 蓝牙',bluetooth:'隐私与安全性 → 蓝牙',accessibility:'隐私与安全性 → 辅助功能',
        microphone:'隐私与安全性 → 麦克风',read:'隐私与安全性 → 输入监控'}:
        {pairing:'设置 → 蓝牙和设备',bluetooth:'设置 → 蓝牙和设备',microphone:'设置 → 隐私和安全性 → 麦克风'};
    if(!Object.hasOwn(destinations,key))throw Error('当前平台没有对应的设置页');
    try{
        await api('help',{key});
        notify('请核对「'+destinations[key]+'」，返回后点重新检查');
    }catch{throw Error('请手动打开「'+destinations[key]+'」');}
}
