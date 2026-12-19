// System narration is independent. Service synthesis and local playback
// require separate user actions. No audio, key or OS device ID reaches JS.
let speechPreview=null,speechTimer,outputJob=null,speechIntent=0;
const speechService=()=>state.preferences.services.find(s=>s.kind==='tts'&&s.id===state.preferences.selected.tts);
const speechContext=()=>page==='voice'&&state&&!state.locked&&!state.private&&!document.hidden&&document.hasFocus()&&!locking;
function dropSpeech(){
    speechIntent++;
    clearTimeout(speechTimer);
    const output=outputJob;outputJob=null;
    if(output)api('tts_unlist',output).catch(()=>{});
    const job=speechPreview;speechPreview=null;
    if(job)api('tts_drop',{job}).catch(()=>{});
}
function narrationControls(){
    if(!state.readAloud||state.private||state.locked)return '';
    const info=voiceStatus.speech,service=speechService();
    const off=voiceStatus.phase!=='idle'||peerActive()||voiceStatus.group||voiceStatus.destination?.bound;
    const active=['request','ready','playing'].includes(info?.phase);
    const status=info?.phase==='request'?'生成中 · 不会自动播放':
        info?.phase==='ready'?'已生成 · '+(info.duration/1000).toFixed(1)+' 秒，最多保留 1 分钟':
        info?.phase==='playing'?'正在播放 AI 合成语音':info?.waiting?'已停止，正在关闭连接':info?.notice;
    const tag=active?'<small>'+h(info.service)+' · '+h(info.voice)+'</small>':'';
    const listen=info?.phase==='ready'?btn('outputChoice','选择播放设备','play','chip','data-job="'+h(info.job)+'"'):'';
    const create=service&&!active?btn('generateVoice','服务朗读','wave','chip',off||info?.waiting?'disabled':''):'';
    return '<div class="spread"><div><b>朗读</b>'+tag+'</div><div class="actions">'+
        (!active?btn('read','系统朗读','play','chip',voiceStatus.phase==='idle'?'':'disabled'):'')+
        create+listen+btn('stopRead',info?.phase==='ready'?'清空语音':info?.phase==='request'?'停止生成':'停读','stop',active?'danger chip':'quiet chip')+'</div></div>'+
        (status?'<p role="status" class="small">'+h(status)+'</p>':'');
}
function speechUpdate(){
    const bar=$('#narration');
    if(bar)bar.innerHTML=narrationControls();
    if(outputJob&&(voiceStatus.speech?.job!==outputJob.job||voiceStatus.speech?.phase!=='ready')){
        dropSpeech();dismiss();
    }
}
async function speechRefresh(){
    const view=activeView,ctx=contextVersion;
    const now=await api('voice_state');
    if(view===activeView&&ctx===contextVersion&&page==='voice')voiceEvent(now);
}
function voiceOptions(){
    const available=['alloy','coral','nova','onyx','sage','marin'];
    return field('音色',select('speechVoice',{'':'请按服务支持范围选择',...Object.fromEntries(available.map(s=>[s,s])),custom:'其他编号'},''))+
        '<div id="speechOther" hidden>'+field('音色编号',input('speechCode','','在此输入服务支持的编号','maxlength="64" autocomplete="off"'))+'</div>';
}
function generateVoice(){
    const span=editorSpan(),service=speechService();
    if(!speechContext()||!service||peerActive()||!service.model||voiceStatus.group||voiceStatus.destination?.bound)
        throw Error('先结束双机和连续口述，解除返回窗口，并核对朗读服务与模型');
    if([...span.text].length>4096)throw Error('请先选中不超过 4096 字的文字');
    const view=activeView,ctx=contextVersion;
    const fresh=()=>speechContext()&&dom.dialog.open&&view===activeView&&ctx===contextVersion&&sameSpan(span)&&
        speechService()?.id===service.id&&voiceStatus.phase==='idle'&&!peerActive();
    confirmDialog('选择合成语音',serviceSummary(service)+voiceOptions()+
        '<label class="toggle"><span>使用此服务保存的密钥</span><input id="speechCredential" type="checkbox"></label>'+
        '<p class="small">仅生成 AI 合成语音。先核对文字和服务，生成后单独选设备播放。系统朗读不调用这项服务。</p>',
        '核对文字',async()=>{
            if(!fresh())throw Error('选区或服务已变化');
            const input=$('#speechVoice'),voice=input.value==='custom'?$('#speechCode').value.trim():input.value;
            if(!/^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$/.test(voice))throw Error('请选择或填写服务支持的音色编号');
            const opts={span,revision:state.revision,voice,credential:$('#speechCredential').checked,service:service.id};
            const request=++speechIntent,start=performance.now();
            const data=await api('tts_prepare',opts);
            if(!fresh()||!input.isConnected||request!==speechIntent||data.service.id!==service.id||
                data.service.url!==service.url||data.service.model!==service.model||data.voice!==voice||data.credential!==opts.credential||
                data.text.replace(/\r\n?/g,'\n')!==span.text){
                await api('tts_drop',{job:data.job});return;
            }
            speechPreview=data.job;
            confirmDialog(span.selected?'只发送选中内容':'核对全文朗读',
                serviceSummary(data.service)+'<p>音色 '+h(voice)+(opts.credential?' · 使用已保存密钥':' · 不使用密钥')+'</p>'+
                '<p id="speechText" class="limit" dir="auto">'+h(data.text)+'</p>'+
                '<p class="alert">生成 AI 合成语音。服务可能保存这段文字、联网或计费。取消只能阻止后续操作，无法收回已经传送的文字。</p>'+
                '<p class="small">只请求一次 WAV。生成后不自动播放，不保存音频文件。</p>',
                '发送并生成',async()=>{
                    if(!fresh()||speechPreview!==data.job||request!==speechIntent)throw Error('朗读请求已失效');
                    speechPreview=null;clearTimeout(speechTimer);
                    const result=api('tts_generate',{...opts,job:data.job,confirmed:true});
                    dismiss();
                    try{await result;}finally{await speechRefresh();}
                },true,'speech');
            speechTimer=setTimeout(()=>{
                if(speechPreview===data.job){dropSpeech();dismiss();notify('朗读确认已过期');}
            },Math.max(0,60000-(performance.now()-start)));
        });
    $('#speechVoice').onchange=e=>$('#speechOther').hidden=e.target.value!=='custom';
}
async function outputChoice(b){
    const span=editorSpan(),job=b.dataset.job,revision=state.revision,ctx=contextVersion,view=activeView,seq=++speechIntent;
    const fresh=()=>speechContext()&&ctx===contextVersion&&view===activeView&&revision===state.revision&&
        sameSpan(span)&&voiceStatus.speech?.job===job&&voiceStatus.speech.phase==='ready'&&seq===speechIntent&&!peerActive();
    if(!fresh()||dom.dialog.open)return;
    const choices=await api('tts_outputs',{job,revision,span});
    if(!fresh()||!b.isConnected||!choices.list||choices.job!==job||choices.text?.replace(/\r\n?/g,'\n')!==span.text||dom.dialog.open){
        if(choices.list)await api('tts_unlist',{job:choices.job,list:choices.list});
        return;
    }
    const labels=Object.fromEntries(choices.items.map(x=>[x.ticket,x.label]));
    outputJob={job,list:choices.list};
    confirmDialog('在本机播放', '<p>AI 合成语音 · '+h(choices.service)+' · '+h(choices.voice)+'</p>'+
        '<p class="limit" id="speechText" dir="auto">'+h(choices.text)+'</p>'+
        field('播放设备',select('speechOutput',{'':'请选择本机耳机或音箱',...labels},''))+
        '<p class="small">请先调低音量并确认周围环境。失焦、切页、停读或移除设备会停止后续输出。已经交给设备的声音不能收回，不切换默认输出。</p>',
        '播放一次',async()=>{
            if(outputJob?.job!==job||outputJob.list!==choices.list||!fresh()||!dom.dialog.open)throw Error('请重新核对播放设备');
            const item=choices.items.find(x=>x.ticket===$('#speechOutput').value);
            if(!item)throw Error('请选择一台播放设备');
            outputJob=null;
            const result=api('tts_play',{...item,job,list:choices.list,revision,span,confirmed:true});
            dismiss();
            try{await result;}finally{await speechRefresh();}
        },false,'speech');
}
function narrationActions(){
    return {generateVoice,outputChoice,stopRead:async()=>{
        dropSpeech();
        let fresh;
        try{fresh=await api('speech_stop');}
        catch(error){await speechRefresh();throw error;}
        if(fresh&&page==='voice')voiceEvent(fresh);
    }};
}
document.addEventListener('visibilitychange',()=>{
    if(!document.hidden||page!=='voice')return;
    dropSpeech();dismiss();api('speech_stop').catch(()=>{});
});
