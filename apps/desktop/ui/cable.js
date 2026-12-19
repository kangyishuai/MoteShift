// A separate, single-use output route. No audio bytes, keys, device UIDs
// or identifiers from the native OS are supplied to this view.
let patch={},patchConfirmation=false;
function leaveCable(){
    const visible=patch.active||patch.token;
    patch={};patchConfirmation=false;
    if(visible)api('cable_stop').catch(report);
}
function cableEvent(data){
    if(!data||!state||page!=='cable'||state.locked||state.private)return;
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
    const head=title('声音转接','将遥控器声音直接交给本机的虚拟音频通道。',patch.active?
        btn('stopCable','立即停止','stop','danger'):jump('voice','回到听写'));
    if(state.private)return head+empty('lock','隐私模式已开启','已禁止转接声音。');
    if(patch.active)return head+'<div class="stack"><section class="panel stack"><div class="line">'+tile('wave')+
        '<div><h2 id="cableStatus" role="status">'+h(patch.status)+'</h2><p class="small">RC003 → '+h(patch.target)+'</p></div></div>'+
        '<div class="level"><i id="cableLevel" style="width:0"></i></div><span class="small" id="cableTime">等待声音</span>'+
        '<p class="small">松开遥控器语音键后结束这一段。离开本页、失去焦点或按 Esc 会立即停止后续转接。</p></section>'+
        '<p class="alert">使用同一虚拟通道的其他应用也可能收到声音。已经交付的声音无法召回。</p></div>';
    const label=patch.status?'<p class="tip" role="status">'+h(patch.status)+(patch.ms?' · 已处理 '+(patch.ms/1000).toFixed(2)+' 秒':'')+'</p>':'';
    const sink=patch.items?.length?'<section class="panel stack"><h2>选择一次转接目标</h2>'+
        patch.items.map(t=>row('chooseCable','wave',t.name,'本机虚拟设备 · 按住说话，松开结束','data-id="'+h(t.id)+'"')).join('')+'</section>':'';
    return head+'<div class="stack">'+label+sink+'<section class="panel stack"><div class="spread"><h2>让另一款软件接收声音</h2>'+badge('不调用识别服务','good')+'</div>'+
        '<ol class="steps"><li><b>检查虚拟通道</b><p class="small">需要已安装且能独立验证为虚拟设备的 '+h(out)+'。轻遥不会安装驱动或切换系统默认设备。</p></li>'+
        '<li><b>在接收软件中选择对应输入</b><p class="small">'+(state.platform==='windows'?'在接收端选对应的 CABLE Output，轻遥将声音写入同一条线的 CABLE Input。':'选择相同的 BlackHole 通道。')+
        ' 关闭重复的麦克风上行。接收软件需要支持在后台继续监听。</p></li>'+
        '<li><b>回到轻遥，单独确认</b><p class="small">仅使用这一只遥控器的内置麦克风。请等待准备提示再按键。接收软件可能自行上传或发送。</p></li></ol>'+
        '<div class="actions">'+btn('scanCable','检查本机虚拟通道','search','primary')+jump('windows','定位接收软件')+'</div></section>'+
        '<p class="small">没有合适的虚拟通道时仍可用普通听写。轻遥不会在其他应用里模拟麦克风快捷键。</p></div>';
}
function cableActions(){return {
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
