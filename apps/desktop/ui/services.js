// Each request in this view uses saved identity + revision, never a raw form URL.
// Samples stay offline. Settings copies get a completely new credential slot.
const serviceKinds={asr:'语音识别',llm:'文字整理',tts:'朗读',agent:'助手'};
const serviceRoles={asr:serviceKinds.asr,llm:serviceKinds.llm,tts:serviceKinds.tts};
const typeDefaults=kind=>({file:'file',hints:'hotwords',language:'',request_json:true,result:kind==='asr'?'/text':'/choices/0/message/content'});
function serviceSummary(s){
    const place=s.boundary==='local'?hostName()+'回环地址':modeNames[s.boundary];
    return '<div class="tip service-summary"><b><bdi>'+markedText(s.name)+'</bdi></b> · '+h(place)+
        '<p class="small">'+h(s.url)+'</p>'+(s.model?'<p class="small">模型 <bdi>'+markedText(s.model)+'</bdi></p>':'')+'</div>';
}
function probeResult(){
    const test=voiceStatus.probe;
    if(!test||state.private||state.locked)return '';
    const item=state.preferences.services.find(s=>s.id===test.service);
    if(!item)return '';
    const timing=test.elapsed==null?'':' · '+test.elapsed+' ms';
    return '<div class="panel inset"><div class="actions"><b class="grow">'+h(item.name)+' · '+(test.pending?'正在检查接口':test.elapsed==null?'检查未通过':'格式匹配')+h(timing)+'</b>'+
        btn('probeStop',test.pending?'停止测试':'收起','','chip','data-key="'+h(test.job)+'"')+'</div><p class="small">'+
        h(test.pending?'只提交确认过的测试样本。已发出的部分无法收回。':test.message)+'</p></div>';
}
function serviceList(p){
    return '<section id="servicePanel" class="panel"><div class="spread"><h2>本机与外部服务</h2><div class="actions">'+btn('addModelHost','添加 OpenCode','agents','chip')+btn('addLive','添加实时识别','wave','chip')+btn('serviceEdit','添加语音服务','plus','primary')+'</div></div>'+
        servicePoint()+'<div id="probeStatus" role="status">'+probeResult()+'</div>'+
        p.services.map(s=>{
            const usable=Object.hasOwn(serviceRoles,s.kind),active=p.selected[s.kind]===s.id;
            const key='data-key="'+h(s.id)+'"';
            if(realtimeService(s))return '<div class="row service-row">'+tile('wave')+'<span class="body"><b>'+h(s.name)+'</b><small>实时识别 · 仅本机 · '+h(liveOrigin(s))+'</small></span>'+
                '<div class="actions">'+badge('按次选择')+btn('serviceEdit','管理','','chip',key)+'</div></div>';
            return '<div class="row service-row">'+tile(s.kind==='asr'?'voice':'bolt')+'<span class="body"><b>'+h(s.name)+'</b><small>'+h((isModelHost(s)?'OpenCode V2':serviceKinds[s.kind])+' · '+modeNames[s.boundary]+' · '+s.url)+'</small></span>'+
                '<div class="actions">'+(usable?(active?badge('已选','good'):btn('chooseService','选用','','chip',key))+(s.kind==='tts'?'':btn('probeStart','测试','','chip',key)):(isModelHost(s)?badge('按任务选择'):badge('仅保存地址')))+
                btn('credentials','凭据','','chip',key)+btn('serviceEdit','管理','','chip',key)+'</div></div>';
        }).join('')+
        '<p class="small spacer">本机请用 127.0.0.1 或 [::1]，其他地址需用 HTTPS。语音草稿中的处理范围同时生效。测试只发固定样本，可能计费。</p></section>';
}
function serviceImpact(s){
    if(state.preferences.selected[s.kind]!==s.id)return '当前没有流程选用这项服务。';
    if(s.kind==='asr')return '全部听写流程都在用这项识别服务。移除后需先选用其他服务才能听写。';
    if(s.kind==='tts')return '影响服务朗读，系统朗读仍可单独使用。';
    if(s.kind==='llm')return '影响文字整理流程 W03、W04、W06 至 W12。移除后仍可手动编辑或本地纠错。';
    return '移除会清除这项本机选择。';
}
function serviceMapping(s){
    if(s.kind==='tts')return '<p class="small">填写兼容语音合成的完整地址和模型编号。请求指定的音色和 WAV，需返回带完整长度的 16 位 PCM。先手动选用，再到语音草稿核对，默认不播放。</p>';
    if(!Object.hasOwn(serviceRoles,s.kind))return '<p class="small">已存地址仅供查看，助手请在助手页绑定。</p>';
    const m=s.mapping||typeDefaults(s.kind),audio=s.kind==='asr';
    return '<details id="svcMapping" '+(s.mapping?'open':'')+'><summary>请求和返回字段</summary><div class="stack spacer">'+(audio?
        '<div class="cols">'+field('音频字段',input('svcFile',m.file,'file'))+field('语言（可留空）',input('svcLanguage',m.language,'zh'))+'</div>'+
        field('热词字段',select('svcHints',{hotwords:'hotwords',prompt:'prompt',off:'不发送词表'},m.hints))+
        '<label class="toggle"><span>请求 JSON 格式（response_format）</span><input id="svcJSON" type="checkbox" '+(m.request_json?'checked':'')+'></label>':'')+
        field('返回文字位置',input('svcResult',m.result,'/data/0/text'))+
        '<p class="small">用斜线逐层指定字段，数组从 0 开始。只接受一段文字。</p>'+
        field('示例响应（只在本机解析）',area('svcSample','',audio?'{"text":"测试"}':'{"choices":[{"message":{"content":"测试"}}]}','rows="3" maxlength="32768"'))+
        '<div class="actions">'+btn('serviceSample','检查示例','check','chip')+btn('serviceStandard','恢复默认字段','','chip')+'</div>'+
        '<output id="parsedSample" class="limit" aria-live="polite" hidden></output></div></details>';
}
function serviceForm(id){
    const kind=$('#svcKind').value;
    const item={id,name:$('#svcName').value.trim(),kind,boundary:$('#svcBoundary').value,url:$('#svcURL').value.trim(),model:$('#svcModel').value.trim(),timeout_secs:Number($('#svcTime').value)};
    if(['asr','llm'].includes(kind)){
        const original=typeDefaults(kind),m={...original,result:$('#svcResult').value.trim()};
        if(kind==='asr')Object.assign(m,{file:$('#svcFile').value.trim(),hints:$('#svcHints').value,language:$('#svcLanguage').value.trim(),request_json:$('#svcJSON').checked});
        if(JSON.stringify(original)!==JSON.stringify(m))item.mapping=m;
    }
    return item;
}
function newServiceId(){
    const values=crypto.getRandomValues(new Uint8Array(16));
    return 'service-'+Array.from(values,n=>n.toString(16).padStart(2,'0')).join('');
}
function serviceDialog(id,copy=false){
    const p=state.preferences,rev=state.revision;
    const source=p.services.find(t=>t.id===id);
    if(realtimeService(source))return registerRealtime(id,copy);
    if(source&&isModelHost(source)){modelHostDialog(id,copy);return;}
    if(id&&!source)throw Error('服务已变化');
    const old=copy?null:source;
    const s=copy?{...source,id:newServiceId(),name:source.name+' 副本'}:source||{kind:'asr',id:newServiceId(),name:'',url:'',model:'',boundary:'local',timeout_secs:45};
    const key='data-key="'+h(id)+'"';
    confirmDialog(copy?'复制服务':old?'管理服务':'添加服务',
        (copy?'<p class="tip">新服务不会复制密钥，也不会自动选用。</p>':'')+
        field('名称',input('svcName',s.name,'例如 工作室识别'))+
        '<div class="cols">'+field('用途',select('svcKind',Object.hasOwn(serviceRoles,s.kind)?serviceRoles:serviceKinds,s.kind,source?'disabled':''))+field('处理位置',select('svcBoundary',modeNames,s.boundary))+'</div>'+
        field('完整接口地址',input('svcURL',s.url,'https://…/v1/audio/transcriptions','type="url"'))+
        '<div class="cols"><div id="svcModelBox">'+field(s.kind==='llm'||s.kind==='tts'?'模型标识':'模型标识（按需）',input('svcModel',s.model))+'</div>'+
        field('超时（秒）',input('svcTime',s.timeout_secs,'','type="number" min="1" max="120"'))+'</div>'+
        '<div id="svcFields">'+serviceMapping(s)+'</div>'+
        '<p class="small">代理服务按实际处理位置选择。地址中不要放口令。更换地址前请按需移除旧凭据。</p>'+
        (old?'<div class="actions">'+btn('serviceCopy','复制已保存配置','copy','chip',key)+btn('serviceRemove','移除服务','trash','danger chip',key)+'</div>':''),
        '保存服务',async()=>{
            if(rev!==state.revision)throw Error('设置已变化，请重新打开');
            const item=serviceForm(s.id);
            if(['llm','tts'].includes(item.kind)&&!item.model)throw Error('请填写模型标识');
            const services=old?p.services.map(t=>t.id===id?item:t):[...p.services,item];
            await update({services});
        });
    $('#svcKind').addEventListener('change',e=>{
        const kind=e.target.value;
        $('#svcModelBox span').textContent=kind==='llm'||kind==='tts'?'模型标识':'模型标识（按需）';
        $('#svcURL').placeholder=kind==='tts'?'https://…/v1/audio/speech':kind==='llm'?'https://…/v1/chat/completions':'https://…/v1/audio/transcriptions';
        $('#svcFields').innerHTML=serviceMapping({kind});
    });
    dom.dialog.querySelector('.stack').addEventListener('input',()=>{
        $('#modalError').textContent='';
        if($('#parsedSample')){$('#parsedSample').hidden=true;$('#parsedSample').textContent='';}
    });
}
function serviceActions(){return {
    ...recoveryActions(),
    serviceEdit:b=>serviceDialog(b.dataset.key),
    serviceCopy:b=>serviceDialog(b.dataset.key,true),
    serviceStandard:()=>{
        const kind=$('#svcKind').value;
        const sample=$('#svcSample').value;
        $('#svcFields').innerHTML=serviceMapping({kind});
        $('#svcMapping').open=true;$('#svcSample').value=sample;
        $('#modalError').textContent='';
    },
    serviceSample:async()=>{
        const out=$('#parsedSample'),service=serviceForm('sample'),sample=$('#svcSample').value;
        out.hidden=true;$('#modalError').textContent='';
        const value=await api('service_sample',{service,sample});
        if(!out.isConnected||sample!==$('#svcSample').value||JSON.stringify(service)!==JSON.stringify(serviceForm('sample')))return;
        out.textContent=value.text;out.hidden=false;out.scrollIntoView({block:'nearest'});
    },
    serviceRemove:b=>{
        const p=state.preferences,id=b.dataset.key,rev=state.revision;
        const s=p.services.find(s=>s.id===id);if(!s)return;
        confirmDialog('移除服务',realtimeService(s)?'<p>移除 '+h(s.name)+' · '+h(liveOrigin(s))+'。不影响已选的整段识别服务。</p>':serviceSummary(s)+'<p>'+h(serviceImpact(s))+'</p><p class="small">只移除本机配置。需要清除密钥时，先关闭此窗口，点「凭据」移除。</p>','移除配置',async()=>{
            if(state.revision!==rev)throw Error('设置已变化，请重新打开');
            const selected={...p.selected};
            if(selected[s.kind]===id)delete selected[s.kind];
            await update({services:p.services.filter(s=>s.id!==id),selected});
        },true);
    },
    chooseService:b=>{
        const p=state.preferences,s=p.services.find(s=>s.id===b.dataset.key),rev=state.revision;
        if(!s)return;
        confirmDialog('选择服务',serviceSummary(s)+'<p>切换将停止工作中的请求，并清除失败片段的录音。仅重试一段请在语音草稿中选择「重新识别」。</p>','切换',async()=>{
            if(state.revision!==rev)throw Error('设置已变化，请重新打开');
            await update({selected:{...p.selected,[s.kind]:s.id}});
        });
    },
    probeStart:b=>{
        const service=b.dataset.key,s=state.preferences.services.find(v=>v.id===service);
        if(!s)return;
        const revision=state.revision;
        confirmDialog('测试已保存的接口',serviceSummary(s)+'<p>将向此地址发一次'+(s.kind==='asr'?'半秒静音 WAV':'固定文字「OK」和指令「Reply OK.」')+'，使用该服务的模型设置和已有凭据。</p>'+
            '<p class="small">不使用麦克风、草稿和词表。测试仅检查响应格式，服务可能收费，具体费用未知。</p>','发送测试样本',async()=>{
                if(state.revision!==revision)throw Error('服务已变化，请重新核对');
                voiceEvent(await api('service_probe',{confirmed:true,revision,service}));
            });
    },
    probeStop:async b=>voiceEvent(await api('service_stop',{job:b.dataset.key})),
};}
