// Manual, local evidence only. This view has no recognition, credential,
// resubmission or device activation call.
let savingPoint=false;
const batchService=id=>state.preferences.services.find(s=>s.kind==='asr'&&s.id===id&&!realtimeService(s));
function savePointButton(row){
    if(state.private||state.locked||!state.monitored||!row.adopted||!row.rememberable||
       row.kind!=='asr'||!batchService(row.serviceId)||state.recognizerPoint?.unavailable)return '';
    return row.serviceId===state.recognizerPoint?.id?badge('已记住服务','good'):
        btn('rememberAsr','记住此服务','history','chip','data-key="'+h(row.job)+'" data-attempt="'+row.attempt+'"');
}
function servicePoint(){
    if(state.private||state.locked)return '';
    const point=state.recognizerPoint;
    if(!point||!point.unavailable&&!point.id)return '<p class="small">采用识别结果后，可以在对应片段上点「记住此服务」，以后从这里切回。</p>';
    const item=batchService(point.id);
    if(point.unavailable||!item||!point.stamp)return '<p class="tip">暂时不能核对记录。请重新检查设置，仍可手动选择服务。</p>';
    const active=state.preferences.selected.asr===item.id;
    const usable=point.allowed&&state.monitored;
    const attrs='data-stamp="'+h(point.stamp)+'"';
    return '<div class="panel inset remembered"><div class="spread"><h3>记住的识别服务</h3>'+
        (active?badge('当前已选','good'):badge(usable?'可回切':'受限',usable?'':'warn'))+'</div>'+
        '<p><bdi>'+markedText(item.name)+'</bdi> · '+h(modeNames[item.boundary])+'</p>'+
        '<small>'+h(!state.monitored?'请先核对系统锁定保护。':!point.allowed?'当前处理范围不允许使用这个服务。':
            '以前有结果被采用。当前连接、服务与凭据需重新核对。')+'</small>'+
        '<div class="actions">'+(!active&&usable?btn('restoreAsr','核对并切回','history','chip',attrs):'')+
        (state.monitored?btn('forgetAsr','清除记录','trash','quiet chip',attrs):'')+'</div></div>';
}
function pointData(action,b){
    const point=state.recognizerPoint,p=state.preferences;
    if(!state.monitored||state.private||state.locked||point?.unavailable)throw Error('当前无法保存或恢复识别服务');
    const prior=point?.id?batchService(point.id):null;
    if(point?.id&&!prior||action!=='remember'&&(!point?.id||point.stamp!==b.dataset.stamp))throw Error('记录已变化，请重新检查');
    const params={operation:action,previous:point?.stamp??null,priorService:prior,revision:state.revision,confirmed:true};
    if(action==='remember'){
        const t=voiceStatus.rows?.find(s=>s.job===b.dataset.key&&String(s.attempt)===b.dataset.attempt);
        if(!t||!savePointButton(t)||t.serviceId===point?.id||!t.adopted||!t.rememberable)throw Error('原片段已失效');
        Object.assign(params,{job:t.job,attempt:t.attempt,service:batchService(t.serviceId)});
    }else if(action==='restore'){
        if(!point.allowed||p.selected.asr===point.id)throw Error('当前无需切换或处理范围不允许');
        Object.assign(params,{active:batchService(p.selected.asr)??null,boundary:p.boundary});
    }else if(action!=='forget')throw Error('不支持的操作');
    return params;
}
function pointReview(action,data){
    const section=(title,service)=>'<div class="point-review"><strong>'+title+'</strong>'+
        (service?serviceSummary(service):'<p class="small">尚未选择</p>')+'</div>';
    if(action==='remember')return (data.priorService?section('替换之前的记录',data.priorService):'')+
        section('记住本段使用的服务',data.service)+
        '<p>只在本机留一份配置校验值和随机版本号。不保存音频、转写、时间或密码，不更改当前服务。可在「设置 → 服务」清除。</p>';
    if(action==='forget')return section('移除这项回切记录',data.priorService)+
        '<p>清除配置校验值，仅保留新的随机版本号来阻止旧请求。服务本身、当前选项和凭据不变。下次需从已采用的片段重新记住。</p>';
    return '<div class="cols">'+section('当前识别服务',data.active)+section('切换后的识别服务',data.priorService)+'</div>'+
        '<p class="tip">当前范围 · '+h(modeNames[data.boundary])+'。只影响今后的整段听写，不切换麦克风或处理范围，不补发片段。</p>'+
        '<p>这次不连接服务。不恢复旧凭据或授权，服务和当前账号可能已经变化。以后使用外部服务时可能收费。</p>';
}
function matchesReceipt(result,action,prior){
    const issued=result?.pointReceipt,actual=result?.recognizerPoint;
    const id=action==='remember'?prior.service.id:action==='forget'?null:prior.priorService.id;
    const rev=prior.revision+Number(action==='restore');
    return !result?.locked&&!result?.private&&!actual?.unavailable&&issued&&actual&&
        /^[0-9a-f]{16}$/.test(issued.stamp)&&issued.stamp===actual.stamp&&
        (action==='restore'?issued.stamp===prior.previous:issued.stamp!==prior.previous)&&
        issued.id===id&&actual.id===id&&issued.revision===rev&&result.revision===rev&&
        (action!=='restore'||result.preferences.selected.asr===id&&result.preferences.boundary===prior.boundary);
}
function paintPoint(fresh){
    if(fresh.locked||fresh.private||state.private||state.locked||fresh.revision<state.revision)return false;
    if(fresh.revision!==state.revision){
        // A local readback must not silently overwrite unrelated edits.
        const withoutAsr=p=>{
            const selected={...p.selected};delete selected.asr;
            return JSON.stringify({...p,selected});
        };
        if(withoutAsr(fresh.preferences)!==withoutAsr(state.preferences))return false;
        state.preferences=fresh.preferences;state.revision=fresh.revision;state.asrStatus=fresh.asrStatus;
    }
    state.recognizerPoint=fresh.recognizerPoint;
    if(page==='voice'&&$('#segments')){
        $('#segments').innerHTML=mediaRows();
        if($('#captureRoute'))$('#captureRoute').textContent=audioRoute();
    }
    if(page==='settings'&&tab==='service'&&$('#servicePanel'))$('#servicePanel').outerHTML=serviceList(state.preferences);
    return true;
}
let pointRefresh=0;
async function syncPoint(){
    if(!pointRefresh||!state||state.locked||state.private||document.hidden||!document.hasFocus())return;
    const check=++pointRefresh,ctx=contextVersion;
    const fresh=await api('snapshot').catch(()=>null);
    if(check!==pointRefresh||ctx!==contextVersion||!document.hasFocus()||state.locked||state.private)return;
    if(!fresh||!paintPoint(fresh)){
        notify('工作区或设置已变化。请先在主页重新检查',true);return;
    }
    pointRefresh=0;
}
function forgetAttemptProofs(){
    for(const row of voiceStatus.rows||[])row.rememberable=false;
    for(const button of $$('[data-action=rememberAsr]'))button.remove();
}
window.addEventListener('focus',()=>syncPoint().catch(report));
document.addEventListener('visibilitychange',()=>{if(!document.hidden)syncPoint().catch(report);});
function reviewPoint(b,action){
    if(!b.isConnected||savingPoint||dom.dialog.open)return;
    const plan=pointData(action,b),view=activeView,ctx=contextVersion,until=performance.now()+45000;
    const restore=action==='restore',remember=action==='remember';
    const title=restore?'核对识别服务':remember?'记住这次用过的服务':'清除回切记录';
    const original=JSON.stringify(plan);
    const body='<div class="stack" id="pointReview">'+pointReview(action,plan)+'</div>'+
        (restore?peerGrant('pointReviewed','已核对服务地址、模型和处理范围'):'');
    confirmDialog(title,body,restore?'只切换识别服务':remember?'记在本机':'清除记录',async()=>{
        if(view!==activeView||ctx!==contextVersion||until<=performance.now()||!dom.dialog.open||
           !document.hasFocus()||document.hidden||$('#pointReview')?.innerHTML!==visible||savingPoint||
           restore&&!$('#pointReviewed')?.checked||JSON.stringify(pointData(action,b))!==original)
            throw Error('本次确认已失效，请重新核对');
        savingPoint=true;pointRefresh=0;
        try{
            const result=await api('recognizer_point',plan);
            if(ctx!==contextVersion||view!==activeView||!document.hasFocus()||document.hidden){
                pointRefresh++;await syncPoint();return;
            }
            if(!matchesReceipt(result,action,plan)||!paintPoint(result))throw Error('本机记录或回执有变化，请核对');
            notify(restore?'已切回识别服务，未发出请求':remember?'已记录，可在设置中手动切回':'已清除记录，服务未删除');
        }catch(e){
            if(identity.isConnected&&dom.dialog.open)dismiss();
            pointRefresh++;await syncPoint();
            if(state&&!state.private&&!state.locked&&view===activeView&&ctx===contextVersion)notify(e.message||'结果未知，请重新检查',true);
        }finally{savingPoint=false;}
    },action==='forget');
    const visible=$('#pointReview').innerHTML;
    if(restore){
        const accept=dom.dialog.querySelector('[data-action=accept]');
        accept.disabled=true;
        $('#pointReviewed').addEventListener('change',e=>{accept.disabled=!e.target.checked;});
    }
    const identity=$('#pointReview');
    setTimeout(()=>{if(identity?.isConnected&&dom.dialog.open&&!savingPoint){dismiss();notify('确认已过期，请重新检查');}},45000);
}
function recoveryActions(){
    return {rememberAsr:b=>reviewPoint(b,'remember'),restoreAsr:b=>reviewPoint(b,'restore'),forgetAsr:b=>reviewPoint(b,'forget')};
}
