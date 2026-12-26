// A separate, single-use output route. No audio bytes, keys, device UIDs
// or identifiers from the native OS are supplied to this view.
let patch={},patchConfirmation=false,linkConfirmation=null;
let cableAction=null,cableUncertain=false,lastCableRead=0n,cableStopping=null;
function cableFront(){
    return page==='cable'&&state&&!state.private&&!state.locked&&document.hasFocus()&&!document.hidden;
}
function leaveCable(){
    const visible=patch.active||patch.token||cableAction||cableUncertain;
    const retire=visible&&cableStopping===null;
    if(retire){cableStopping=patch.job||'';cableUncertain=true;}
    patch={};patchConfirmation=false;linkConfirmation=null;cableAction=null;
    if(retire)return api('cable_stop').then(recordCableStop).catch(()=>{});
}
function recordCableStop(data){
    const n=numberStamp(data?.observation);
    if(data?.type!=='cable'||data.active!==false||data.token||n==null||n<=lastCableRead)return;
    // Keep a watermark even if the user has already left the page.
    lastCableRead=n;cableStopping=null;cableUncertain=false;
    if(page==='cable'&&state&&!state.private&&!state.locked&&!cableAction){patch={};render();}
}
function resumeCable(){
    if(cableFront()&&cableUncertain&&!cableAction)void cableRequest('cable_state').catch(report);
}
function closeHiddenCable(){
    if(page==='cable'&&(patch.active||patch.token||cableAction||cableUncertain)){
        leaveCable();if(dom.dialog.open)dismiss();render();
    }
}
window.addEventListener('blur',closeHiddenCable);
window.addEventListener('focus',resumeCable);
document.addEventListener('visibilitychange',()=>{if(document.hidden)closeHiddenCable();else resumeCable();});
function cableEvent(data){
    if(!data||data.type!=='cable'||!state||page!=='cable'||state.locked||state.private)return false;
    const n=numberStamp(data.observation);
    if(n==null||n<=lastCableRead||(!cableFront()&&(data.active||data.token)))return false;
    lastCableRead=n;
    if(cableStopping!==null){
        if(data.token||data.active&&(!cableStopping||cableStopping===data.job)){
            cableUncertain=true;render();return false;
        }
        cableStopping=null;
    }
    if(linkConfirmation&&linkConfirmation!==data.grant){linkConfirmation=null;dismiss();}
    if(patchConfirmation&&!data.token){patchConfirmation=false;dismiss();}
    const same=patch.active&&data.active&&patch.job===data.job;
    patch=data;cableUncertain=false;
    if(same&&$('#cableStatus')){
        $('#cableStatus').textContent=data.status;
        $('#cableTime').textContent='已处理 '+((data.ms||0)/1000).toFixed(2)+' 秒';
        $('#cableLevel').style.width=Math.min(100,Math.max(0,data.level||0))+'%';
    }else render();
    return true;
}
function ownCable(c){
    return cableAction===c&&activeView===c.view&&state?.revision===c.revision&&c.context===contextVersion&&cableFront();
}
async function cableRequest(method,extra={}){
    const stop=method==='cable_stop',read=method==='cable_state';
    if(!stop&&(!cableFront()||cableAction||(!read&&cableUncertain)))return;
    if(stop){cableStopping=patch.job||'';cableUncertain=true;}
    const record=cableAction={view:activeView,revision:state.revision,context:contextVersion,seen:lastCableRead,
        starting:method==='cable_start'||method==='cable_link'};
    if(record.starting||stop)render();
    try{
        const v=await api(method,{...extra,revision:record.revision,confirmed:true});
        if(!ownCable(record)){if(stop)recordCableStop(v);return;}
        cableAction=null;
        if(!cableEvent(v)){
            if(lastCableRead===record.seen)cableUncertain=true;
            render();
        }
    }catch(e){
        if(!ownCable(record))return;
        const snapshot=read?null:await api('cable_state').catch(()=>null);
        if(!ownCable(record))return;
        cableAction=null;
        if(!cableEvent(snapshot)){
            if(lastCableRead===record.seen)cableUncertain=true;
            render();
        }
        if(!patch.active&&!dom.dialog.open&&!cableUncertain)throw e;
    }finally{if(cableAction===record)cableAction=null;}
}
function soundProof(){
    const net=patch.network,token=patch.token;
    if(!net||!token||!Array.isArray(net.interfaces)||typeof net.sending!=='boolean'||
        !net.name||typeof net.stamp!=='string'||!/^[0-9A-F]{64}$/.test(net.stamp))return null;
    const local=selectedNetwork('localAudioNet',net.interfaces),remote=$('#remoteAudioNet')?.value.trim(),choice=$('#audioInitiator');
    if(!local||!remote||local===remote||!choice||!Object.hasOwn(initiators,choice.value)||
        choice.selectedOptions[0]?.textContent!==initiators[choice.value]||
        $('#audioNext')?.textContent!==audioSteps(net.sending,choice.value))return null;
    let id=null,output=null;
    if(!net.sending){
        const field=$('#remoteAudioOutput');
        const items=patch.items?.filter(c=>c.id===field?.value);
        if(!field||items?.length!==1||!items[0].name||field.selectedOptions[0]?.textContent!==items[0].name||
            $('#audioOutputName')?.textContent!==items[0].name)return null;
        ({id,name:output}=items[0]);
    }
    return {token,revision:state.revision,local,remote,initiator:choice.value,id,output,
        source:net.sending?inventoryVersion.toString():null,sending:net.sending,target:net.name,fingerprint:net.stamp};
}
const initiators={sender:'发送端连接',receiver:'接收端连接'};
function audioSteps(sending,initiator){
    const role=soundRole({sending,initiator});
    return role+'。'+((initiator==='receiver')===sending?'先在本机确认，等对方连接。':'请先让对方进入等待，再从本机连接。');
}
function updateAudioRoute(){
    const net=patch.network,choice=$('#audioInitiator'),hint=$('#audioNext');
    if(!net||!choice||!hint||!Object.hasOwn(initiators,choice.value))return;
    hint.textContent=audioSteps(net.sending,choice.value);
    const name=$('#audioOutputName');
    if(name)name.textContent=patch.items.find(item=>item.id===$('#remoteAudioOutput')?.value)?.name||'尚未选择';
}
function networkOutput(items){
    const current=items.length===1?items[0]:null;
    const outputs=Object.fromEntries(items.map(item=>[item.id,item.name]));
    const input=select('remoteAudioOutput',current?outputs:{'':'请选择通道',...outputs},current?.id||'','aria-describedby="audioOutputName"');
    return '<div>'+field('本机接收通道',input)+
        '<p class="small">完整名称　<b id="audioOutputName" dir="auto" aria-live="polite">'+h(current?.name||'尚未选择')+'</b></p></div>';
}
function soundRole(p){
    if(p.sending)return p.initiator==='sender'?'本机主动发送':'本机等待对方接收';
    return p.initiator==='sender'?'本机等待接收':'本机主动接收';
}
function reviewedVoice(p){
    const waiting=(p.initiator==='receiver')===p.sending;
    const connection=waiting?'只等这台电脑，最多等待 45 秒。':'请先确认对方已在等待。本机主动连接一次，不开放接收端口。';
    const destination=p.sending?'双方完成核验后才会准备遥控器。对方使用虚拟音频通道，其他应用也可能收到声音。':
        '收到的声音将交给「'+p.output+'」，不会开启本机麦克风。其他应用也可能接收或上传声音。';
    const route=h(p.local)+(p.sending?' → ':' ← ')+h(p.target)+' · '+h(p.remote);
    return '<div class="stack" id="voiceLinkReview"><p class="tip">声音方向　'+route+'</p>'+
        '<p><b>'+h(soundRole(p))+'</b>　'+h(connection)+'</p>'+
        fingerprint('已登记的对端',{name:p.target,print:p.fingerprint})+
        '<p>'+h(destination)+'</p><p class="small">单段上限 65 秒。含准备、等待和收尾，发送端最多 205 秒，接收端最多 255 秒。请保持两端在前台。</p>'+
        peerGrant('cableConsent','已核对声音方向、发起连接的一方、设备及接收应用，允许仅这一次传音')+'</div>';
}
async function reviewVoiceLink(){
    if(!cableFront()||cableAction||cableUncertain||linkConfirmation||dom.dialog.open||patch.active)return;
    const proof=soundProof();
    if(!proof)throw Error('请核对地址、配对和接收通道');
    const revision=state.revision,start=performance.now(),view=activeView,ctx=contextVersion;
    const current=()=>cableFront()&&ctx===contextVersion&&view===activeView&&state.revision===revision&&
        !patch.active&&sameOpening(proof,soundProof());
    const owner=cableAction={view,revision,context:ctx};
    let plan;
    try{
        plan=await api('cable_plan',{revision,confirmed:true,token:proof.token,proof});
        if(!ownCable(owner)){
            if(typeof plan?.grant==='string')api('cable_dismiss',{grant:plan.grant}).catch(()=>{});
            return;
        }
    }catch(e){
        if(!ownCable(owner))return;
        const snapshot=await api('cable_state').catch(()=>null);
        if(!ownCable(owner))return;
        cableEvent(snapshot);
        throw e;
    }finally{if(cableAction===owner)cableAction=null;}
    const grant=plan?.grant;
    if(!current()||cableAction||dom.dialog.open||!sameOpening(plan?.proof,proof)||typeof grant!=='string'||
        !/^[a-f0-9]{16}$/.test(grant)||!Number.isInteger(plan.remaining)||plan.remaining<1||plan.remaining>35000||
        performance.now()>=start+plan.remaining){
        if(typeof grant==='string')api('cable_dismiss',{grant}).catch(()=>{});
        if(view===activeView&&ctx===contextVersion&&page==='cable'&&!dom.dialog.open)throw Error('选项或许可已变化，请重新核对');
        return;
    }
    linkConfirmation=grant;
    confirmDialog(proof.sending?'传送本段遥控器声音':'只接收对方一段声音',reviewedVoice(proof),
        soundRole(proof),async()=>{
            if(!dom.dialog.open||linkConfirmation!==grant||!current()||cableAction||
               performance.now()>=start+plan.remaining||$('#voiceLinkReview')?.innerHTML!==shown||
               !$('#cableConsent')?.checked)throw Error('请核对本次方向、通道和有效期');
            linkConfirmation=null;dismiss();
            await cableRequest('cable_link',{grant,token:proof.token,proof});
        });
    const shown=$('#voiceLinkReview')?.innerHTML;
    dom.dialog.querySelector('[data-action="dismiss"]')?.focus();
}
function cable(){
    const out=state.platform==='macos'?'BlackHole':'VB-CABLE';
    const head=title('声音转接','一次只选一个接收端，将这段声音交给指定的虚拟通道。',patch.active||cableAction?.starting||cableUncertain?
        btn('stopCable','立即停止','stop','danger'):jump('voice','回到听写'));
    if(state.private)return head+empty('lock','隐私模式已开启','已禁止转接声音。');
    if(cableUncertain)return head+empty('wave','未能确认本轮状态','先不要按语音键。请核对本机状态，或立即停止。',btn('checkCable','核对状态','refresh'));
    if(cableAction?.starting&&!patch.active)return head+empty('wave','等待本机确认','先不要按语音键。可以随时停止。');
    if(patch.active)return head+'<div class="stack"><section class="panel stack"><div class="line">'+tile('wave')+
        '<div><h2 id="cableStatus" role="status">'+h(patch.status)+'</h2><p class="small">'+
        (patch.role?h(patch.role)+' · ':'')+'RC003 → '+h(patch.target)+'</p></div></div>'+
        '<div class="level"><i id="cableLevel" style="width:0"></i></div><span class="small" id="cableTime">等待声音</span>'+
        '<p class="small">松开遥控器语音键后结束这一段。离开本页、失去焦点或按 Esc 会立即停止后续转接。</p></section>'+
        '<p class="alert">使用同一虚拟通道的其他应用也可能收到声音。已经交付的声音无法召回。</p></div>';
    const label=patch.status?'<p class="tip" role="status">'+h(patch.status)+(patch.ms?' · 已处理 '+(patch.ms/1000).toFixed(2)+' 秒':'')+'</p>':'';
    const net=patch.network;
    if(net){
        if(patch.grant&&!linkConfirmation)return head+empty('wave','上一份预览没有完成','请先关闭上一份确认。关闭只会取消这张预览，不会开始传音。',btn('dismissCablePlan','关闭未完成的确认','close'));
        return head+'<div class="stack">'+label+'<section class="panel stack" id="networkSetup">'+
            '<div class="spread"><h2>'+h(net.sending?'把遥控器声音传给对方':'用本机虚拟设备接收')+'</h2>'+badge('仅此一段')+'</div>'+
            '<div class="tip">'+h(net.sending?'RC003 → '+net.localName+' → '+net.name:net.name+' → '+net.localName)+'</div>'+
            '<div class="cols">'+localNetworkField('localAudioNet',net.interfaces)+
            field('对方内网地址',input('remoteAudioNet','','例如 192.168.1.20','autocomplete="off"'))+'</div>'+
            (net.sending?'':networkOutput(patch.items))+
            '<div>'+field('由哪一端发起连接',select('audioInitiator',initiators,'sender','aria-describedby="audioNext"'))+
            '<p id="audioNext" role="status">'+h(audioSteps(net.sending,'sender'))+'</p></div>'+
            '<p class="small">两端选择相同的方式。接收电脑无法开放端口时选「接收端连接」。请保持两端在前台，不要同时通过远控软件传音。</p>'+
            '<div class="actions">'+btn('stopCable','返回')+btn('planVoiceLink','核对这次传音','peer','primary')+'</div></section></div>';
    }
    const routes='<section class="panel stack"><div class="spread"><h2>传给另一台电脑</h2>'+jump('peer','检查配对')+'</div>'+
        (state.preferences.boundary==='local'?'<p class="small">目前只允许本机处理。请先在双机互联中核对身份和局域网范围。</p>':
        '<p class="small">有虚拟设备的电脑选接收，连着遥控器的电脑选发送。接下来两端分别核对连接方式、设备和方向。</p>'+
        '<div class="actions">'+btn('openReceive','本机接收','download')+btn('openTransmit','遥控器在本机','voice')+'</div>')+'</section>';
    const sink=patch.token&&patch.items?.length?'<section class="panel stack"><h2>选择一次转接目标</h2>'+
        patch.items.map(t=>row('chooseCable','wave',t.name,'本机虚拟设备 · 按住说话，松开结束','data-id="'+h(t.id)+'"')).join('')+'</section>':'';
    return head+'<div class="stack">'+label+sink+'<section class="panel stack"><div class="spread"><h2>让另一款软件接收声音</h2>'+badge('不调用识别服务','good')+'</div>'+
        '<ol class="steps"><li><b>检查虚拟通道</b><p class="small">需要已安装且能独立验证为虚拟设备的 '+h(out)+'。轻遥不会安装驱动或切换系统默认设备。</p></li>'+
        '<li><b>在接收软件中选择对应输入</b><p class="small">'+(state.platform==='windows'?'在接收端选对应的 CABLE Output，轻遥将声音写入同一条线的 CABLE Input。':'选择相同的 BlackHole 通道。')+
        ' 关闭重复的麦克风上行。接收软件需要支持在后台继续监听。</p></li>'+
        '<li><b>回到轻遥，单独确认</b><p class="small">仅使用这一只遥控器的内置麦克风。请等待准备提示再按键。接收软件可能自行上传或发送。</p></li></ol>'+
        '<div class="actions">'+btn('scanCable','检查本机虚拟通道','search','primary')+jump('windows','定位接收软件')+'</div></section>'+routes+
        '<p class="small">没有合适的虚拟通道时仍可用普通听写。轻遥不会在其他应用里模拟麦克风快捷键。</p></div>';
}
function cableActions(){return {
    openReceive:()=>cableRequest('cable_network',{sending:false}),
    openTransmit:()=>cableRequest('cable_network',{sending:true}),
    planVoiceLink:reviewVoiceLink,checkCable:()=>cableRequest('cable_state'),
    dismissCablePlan:()=>{
        if(!patch.active&&patch.network&&patch.token&&patch.grant&&!linkConfirmation)
            return cableRequest('cable_dismiss',{grant:patch.grant});
    },
    scanCable:()=>cableRequest('cable_list'),
    stopCable:()=>cableRequest('cable_stop'),
    chooseCable:b=>{
        const selected=patch.items?.find(c=>c.id===b.dataset.id),v=activeView,rev=state.revision,token=patch.token;
        if(!selected||!token||!cableFront()||cableAction||cableUncertain||patch.network||patch.active)return;
        patchConfirmation=true;
        confirmDialog('仅转接这一段','<div class="tip">RC003 → '+h(selected.name)+'</div>'+
            '<p>这段声音直接交给该设备。轻遥不保存录音、不调用识别服务。使用这个通道的其他软件也可能听见或发送声音。</p>'+
            peerGrant('cableConsent','已确认接收端、隐私和网络去向，允许本段转接'),'准备转接',async()=>{
                if(!$('#cableConsent').checked||!patchConfirmation||!cableIsCurrent())throw Error('请重新核对通道和接收端');
                patchConfirmation=false;dismiss();
                await cableRequest('cable_start',{token,id:selected.id});
            });
        function cableIsCurrent(){return activeView===v&&state.revision===rev&&patch.token===token&&!patch.network&&!cableAction&&cableFront();}
    }
};}
