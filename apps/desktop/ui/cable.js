// A separate, single-use output route. No audio bytes, keys, device UIDs
// or identifiers from the native OS are supplied to this view.
let patch={},patchConfirmation=false,linkConfirmation=null;
function leaveCable(){
    const visible=patch.active||patch.token;
    patch={};patchConfirmation=false;linkConfirmation=null;
    if(visible)api('cable_stop').catch(report);
}
function cableEvent(data){
    if(!data||!state||page!=='cable'||state.locked||state.private)return;
    if(linkConfirmation&&linkConfirmation!==data.grant){linkConfirmation=null;dismiss();}
    if(patchConfirmation&&!data.token){patchConfirmation=false;dismiss();}
    const same=patch.active&&data.active&&patch.job===data.job;
    patch=data;
    if(same&&$('#cableStatus')){
        $('#cableStatus').textContent=data.status;
        $('#cableTime').textContent='已处理 '+((data.ms||0)/1000).toFixed(2)+' 秒';
        $('#cableLevel').style.width=Math.min(100,Math.max(0,data.level||0))+'%';
    }else render();
}
function cable(){
    const out=state.platform==='macos'?'BlackHole':'VB-CABLE';
    const head=title('声音转接','一次只选一个接收端，将这段声音交给指定的虚拟通道。',patch.active?
        btn('stopCable','立即停止','stop','danger'):jump('voice','回到听写'));
    if(state.private)return head+empty('lock','隐私模式已开启','已禁止转接声音。');
    if(patch.active)return head+'<div class="stack"><section class="panel stack"><div class="line">'+tile('wave')+
        '<div><h2 id="cableStatus" role="status">'+h(patch.status)+'</h2><p class="small">RC003 → '+h(patch.target)+'</p></div></div>'+
        '<div class="level"><i id="cableLevel" style="width:0"></i></div><span class="small" id="cableTime">等待声音</span>'+
        '<p class="small">松开遥控器语音键后结束这一段。离开本页、失去焦点或按 Esc 会立即停止后续转接。</p></section>'+
        '<p class="alert">使用同一虚拟通道的其他应用也可能收到声音。已经交付的声音无法召回。</p></div>';
    const label=patch.status?'<p class="tip" role="status">'+h(patch.status)+(patch.ms?' · 已处理 '+(patch.ms/1000).toFixed(2)+' 秒':'')+'</p>':'';
    const net=patch.network;
    if(net){
        const address=Object.fromEntries(net.interfaces.map(ip=>[ip,ip]));
        return head+'<div class="stack">'+label+'<section class="panel stack">'+
            '<div class="spread"><h2>'+h(net.sending?'把遥控器声音传给对方':'用本机虚拟设备接收')+'</h2>'+badge('仅此一段')+'</div>'+
            '<div class="tip">'+h(net.sending?'RC003 → '+net.localName+' → '+net.name:net.name+' → '+net.localName)+'</div>'+
            '<div class="cols">'+field('本机内网地址',select('localAudioNet',address,net.interfaces[0]))+
            field('对方内网地址',input('remoteAudioNet','','例如 192.168.1.20','autocomplete="off"'))+'</div>'+
            (net.sending?'':field('本机接收通道',select('remoteAudioOutput',Object.fromEntries(patch.items.map(item=>[item.id,item.name])),patch.items[0]?.id)))+
            '<p class="small">两边都要保持轻遥在前台。接收端先开启一次接收，再在发送端核对并准备。不要同时通过远程桌面发送声音。</p>'+
            '<div class="actions">'+btn('stopCable','返回')+btn('planVoiceLink','核对这次传音','peer','primary')+'</div></section></div>';
    }
    const routes='<section class="panel stack"><div class="spread"><h2>传给另一台电脑</h2>'+jump('peer','检查配对')+'</div>'+
        (state.preferences.boundary==='local'?'<p class="small">目前只允许本机处理。请先在双机互联中核对身份和局域网范围。</p>':
        '<p class="small">先在有虚拟设备的电脑选择接收。再在连接遥控器的电脑选择发送。两端都会核对身份和本次许可。</p>'+
        '<div class="actions">'+btn('openReceive','本机接收','download')+btn('openTransmit','遥控器在本机','voice')+'</div>')+'</section>';
    const sink=patch.items?.length?'<section class="panel stack"><h2>选择一次转接目标</h2>'+
        patch.items.map(t=>row('chooseCable','wave',t.name,'本机虚拟设备 · 按住说话，松开结束','data-id="'+h(t.id)+'"')).join('')+'</section>':'';
    return head+'<div class="stack">'+label+sink+'<section class="panel stack"><div class="spread"><h2>让另一款软件接收声音</h2>'+badge('不调用识别服务','good')+'</div>'+
        '<ol class="steps"><li><b>检查虚拟通道</b><p class="small">需要已安装且能独立验证为虚拟设备的 '+h(out)+'。轻遥不会安装驱动或切换系统默认设备。</p></li>'+
        '<li><b>在接收软件中选择对应输入</b><p class="small">'+(state.platform==='windows'?'在接收端选对应的 CABLE Output，轻遥将声音写入同一条线的 CABLE Input。':'选择相同的 BlackHole 通道。')+
        ' 关闭重复的麦克风上行。接收软件需要支持在后台继续监听。</p></li>'+
        '<li><b>回到轻遥，单独确认</b><p class="small">仅使用这一只遥控器的内置麦克风。请等待准备提示再按键。接收软件可能自行上传或发送。</p></li></ol>'+
        '<div class="actions">'+btn('scanCable','检查本机虚拟通道','search','primary')+jump('windows','定位接收软件')+'</div></section>'+routes+
        '<p class="small">没有合适的虚拟通道时仍可用普通听写。轻遥不会在其他应用里模拟麦克风快捷键。</p></div>';
}
async function loadAudioLink(sending){
    try{cableEvent(await api('cable_network',{confirmed:true,revision:state.revision,sending}));}
    catch(e){patch={};render();throw e;}
}
function cableActions(){return {
    openReceive:()=>loadAudioLink(false),openTransmit:()=>loadAudioLink(true),
    planVoiceLink:async()=>{
        const token=patch.token,version=state.revision,view=activeView;
        const plan=await api('cable_plan',{revision:version,confirmed:true,token,local:$('#localAudioNet').value,
            remote:$('#remoteAudioNet').value.trim(),id:$('#remoteAudioOutput')?.value});
        if(state.private||state.locked||view!==activeView||!token||token!==patch.token)return;
        linkConfirmation=plan.grant;
        const route=h(plan.local)+(plan.sending?' → ':' ← ')+h(plan.target)+' · '+h(plan.remote);
        confirmDialog(plan.sending?'传送本段遥控器声音':'只接收对方一段声音',
            '<p class="tip">'+route+'</p>'+fingerprint('已登记的对端',{name:plan.target,print:plan.fingerprint})+
            '<p>'+h(plan.sending?'双方完成核验后才会准备语音键。对方使用虚拟音频通道，其他应用也可能收到声音。':
                '允许对方连接一次，最长等待 45 秒。收到的声音将交给 '+plan.output+'，不会开启本机麦克风。')+'</p>'+
            '<p class="small">单段上限 65 秒。包括准备、等按键和收尾，发送端本次最多 205 秒，接收端含等连接最多 255 秒。</p>'+
            peerGrant('cableConsent','已确认方向、设备和接收应用，允许仅这一次传音'),
            plan.sending?'连接并准备':'开启一次接收',async()=>{
                if(!$('#cableConsent')?.checked||linkConfirmation!==plan.grant||view!==activeView||state.revision!==version)
                    throw Error('请核对授权和有效期');
                linkConfirmation=null;dismiss();
                try{cableEvent(await api('cable_link',{grant:plan.grant,revision:version,token,confirmed:true}));}
                catch(e){cableEvent(await api('cable_stop'));throw e;}
            });
    },
    scanCable:async()=>cableEvent(await api('cable_list',{revision:state.revision,confirmed:true})),
    stopCable:async()=>cableEvent(await api('cable_stop')),
    chooseCable:b=>{
        const selected=patch.items?.find(c=>c.id===b.dataset.id),v=activeView,rev=state.revision,token=patch.token;
        if(!selected||!token||state.private)return;
        patchConfirmation=true;
        confirmDialog('仅转接这一段','<div class="tip">RC003 → '+h(selected.name)+'</div>'+
            '<p>这段声音直接交给该设备。轻遥不保存录音、不调用识别服务。使用这个通道的其他软件也可能听见或发送声音。</p>'+
            peerGrant('cableConsent','已确认接收端、隐私和网络去向，允许本段转接'),'准备转接',async()=>{
                if(!$('#cableConsent').checked||!patchConfirmation||!cableIsCurrent())throw Error('请重新核对通道和接收端');
                patchConfirmation=false;dismiss();
                try{cableEvent(await api('cable_start',{token,id:selected.id,confirmed:true,revision:rev}));}
                catch(e){await api('cable_stop');patch={};render();throw e;}
            });
        function cableIsCurrent(){return activeView===v&&state.revision===rev&&patch.token===token&&!state.locked&&!state.private;}
    }
};}
