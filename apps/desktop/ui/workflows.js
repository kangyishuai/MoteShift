// A library visit never starts recognition, contacts a model, reads the
// current draft, replaces the editor or asks the system for credentials.
const popularFlows=['W01','W05','W03'];
const localFlows=['W01','W02','W05'];
let pageFlow=null,flowLibrary=null,flowSaving=false,flowRecheck=null,flowVisibility=0;
function activeFlow(){
    return pageFlow?.view===activeView&&pageFlow.rev===state.revision&&page==='voice'&&!state.private&&!state.locked?
        pageFlow.id:state.preferences.workflow;
}
function workflowPicker(){
    const id=activeFlow();
    return '<div class="flow-picker"><span>工作流'+(id!==state.preferences.workflow?' · 仅本页':'')+'</span>'+
        '<button type="button" data-action="flows" id="flowSelect" aria-haspopup="dialog" '+(state.private?'disabled':'')+'>'+
        icon('routines',18)+'<span>'+h(workflowOptions[id])+'</span><small>流程库</small>'+icon('down',16)+'</button></div>';
}
function workflowControl(){
    const id=activeFlow();
    if(localFlows.includes(id))return btn('correct',id==='W05'?'核对技术词':'词表纠错','star','','id="flowAction"');
    return btn('rewrite',workflowOptions[id],'star','','id="flowAction"'+(state.private||segmentLimit()?' disabled':''));
}
function paintWorkflow(){
    if(page!=='voice'||state.locked)return;
    const button=$('#flowAction'),picker=$('#flowSelect')?.parentElement;
    if(button)button.outerHTML=workflowControl();
    if(picker)picker.outerHTML=workflowPicker();
    if(readingTrial)paintReading();
}
function leaveFlowPage(){
    flowLibrary=null;
    if(!pageFlow)return;
    pageFlow=null;paintWorkflow();
}
function forgetFlowSheet(){
    flowLibrary=null;
    $('#workflowSheet')?.replaceChildren();
}
function workflowValid(c){
    return c&&c===flowLibrary&&c.view===activeView&&page==='voice'&&c.ctx===contextVersion&&
        c.rev===state.revision&&!state.private&&!state.locked&&dom.dialog.open&&
        document.hasFocus()&&!document.hidden&&!!$('#workflowSheet');
}
function flowButton(id){
    return '<button type="button" data-action="flowInspect" data-flow="'+id+'" aria-pressed="false"><small>'+id+'</small>'+
        '<span>'+h(workflowOptions[id])+'</span>'+(id===state.preferences.workflow?'<small>默认</small>':'')+'</button>';
}
function flowDetails(sample){
    const id=sample.id,mode=sample.kind;
    if(!Object.hasOwn(workflowOptions,id)||!['raw','local','model'].includes(mode))throw Error('流程已变化');
    const name=mode==='raw'?'保留原话':mode==='local'?'本机词表':'需文字服务';
    const heading='<div class="spread"><h2>'+h(workflowOptions[id])+'</h2>'+badge(name,mode==='model'?'':'good')+'</div>'+
        '<p>'+h(sample.goal)+'</p>';
    const original='<div class="flow-sample"><small>内置例句</small><p>'+markedText(sample.source)+'</p></div>';
    const sampleResult='<div class="flow-sample processed"><small>'+(mode==='raw'?'草稿保留':'用示例词表校对后')+'</small><p>'+markedText(sample.result)+'</p></div>';
    if(mode==='raw')return heading+original+sampleResult+'<small>实际听写仍需单独选择音源和识别服务，词表纠错可跳过。</small>';
    if(mode==='local'){
        const pairs=sample.terms.map(t=>markedText(t.source)+' → '+markedText(t.replacement));
        return heading+original+sampleResult+'<div><small>示例词表</small><p>'+pairs.join('　')+'</p></div>'+
            '<small>实际纠错使用「'+markedText(state.preferences.dictionary)+'」词表。交给识别服务的热词每次另选。</small>';
    }
    const notice={prompt:'请先在服务设置里保存自定义要求。',missing:'尚未选用文字整理服务。',invalid:'请在服务设置里补全模型和请求字段。',blocked:'文字服务超出处理范围或地址不可用。'};
    const service=state.preferences.services.find(s=>s.kind==='llm'&&s.id===sample.service);
    const request=sample.status==='configured'&&service?
        '<div class="tip"><b>'+markedText(service.name)+'</b> · '+h(modeNames[service.boundary])+'<small>'+h(service.url)+'</small></div>'+
        '<details><summary>查看例句的请求正文</summary><code class="sample-note" dir="ltr">'+markedText(sample.request)+'</code></details>':
        '<div class="tip">'+h(notice[sample.status]||'请核对服务配置。')+' '+btn('flowSettings','查看设置','right','chip')+'</div>';
    return heading+original+(sample.instruction?'<details><summary>完整整理要求</summary><p class="limit">'+markedText(sample.instruction)+'</p></details>':'')+
        request+(sample.requirement?btn('promptFromFlow','另存整理要求为提示词','copy','quiet chip','data-source="'+id+'"'):'')+
        '<small>仅预览，不连接服务。实际使用时只发送另行确认的文字和整理要求，可能计费。结果需对照原文。</small>';
}
async function inspectFlow(c,id){
    if(!workflowValid(c)||!Object.hasOwn(workflowOptions,id))return;
    const n=++c.n;
    c.sample=null;c.id=id;
    $('#compactFlowPicker').value=id;
    for(const b of $$('#workflowSheet [data-flow]'))b.setAttribute('aria-pressed',String(id===b.dataset.flow));
    const body=$('#flowDetails'),choose=dom.dialog.querySelector('[data-action=accept]'),pin=$('#pinFlow');
    choose.disabled=true;pin.disabled=true;
    body.innerHTML='<p role="status">正在准备本机示例…</p>';
    $('#modalError').textContent='';
    try{
        const item=await api('workflow_preview',{workflow:id,revision:c.rev});
        if(!workflowValid(c)||n!==c.n||!body.isConnected)return;
        if(item?.id!==id||typeof item.selectable!=='boolean')throw Error('示例与所选流程不一致');
        body.innerHTML=flowDetails(item);
        c.sample=item;
        choose.disabled=!item.selectable;
        pin.disabled=!item.selectable||id===state.preferences.workflow||!state.monitored;
        const hint=$('#flowScope');
        hint.textContent=!state.monitored?'未接入锁定通知，只能在本页使用。':
            id===state.preferences.workflow?'这是默认流程。':'本页选择在离开页面或失焦后恢复。';
        body.scrollTop=0;
    }catch(error){
        if(workflowValid(c)&&n===c.n){body.textContent='示例暂时不可用，请重新选择。';report(error);}
    }
}
function flowChosen(c){
    if(!workflowValid(c)||!c.sample?.selectable||c.sample.id!==c.id||
       $('#compactFlowPicker')?.value!==c.id||$('#workflowSheet [aria-pressed=true]')?.dataset.flow!==c.id)throw Error('请重新查看工作流');
    return c.id;
}
function openFlows(b){
    if(!b?.isConnected||state.private||state.locked||dom.dialog.open||flowSaving||page!=='voice')return;
    if(voiceStatus.phase!=='idle'||liveOwner)throw Error('请先结束当前收音再预览流程');
    const c={ctx:contextVersion,view:activeView,rev:state.revision,n:0};
    flowLibrary=c;
    const others=Object.keys(workflowOptions).filter(k=>!popularFlows.includes(k));
    const compact=ids=>options(Object.fromEntries(ids.map(id=>[id,id+' · '+workflowOptions[id]])),activeFlow());
    const body='<div id="workflowSheet"><p class="small">12 个流程 · 只用内置例句演示，不读草稿，不录音，不调用模型。</p>'+
        '<div class="workflow-browser"><select id="compactFlowPicker" aria-label="选择工作流"><optgroup label="常用">'+compact(popularFlows)+'</optgroup>'+
        '<optgroup label="更多流程">'+compact(others)+'</optgroup></select><div class="workflow-menu" role="group" aria-label="选择工作流">'+
        '<h3>常用</h3>'+popularFlows.map(flowButton).join('')+'<h3>更多流程</h3>'+others.map(flowButton).join('')+'</div>'+
        '<div id="flowDetails" class="stack" aria-live="polite"></div></div>'+
        '<div class="spread"><small id="flowScope"></small>'+btn('pinFlow','设为默认','check','chip','id="pinFlow" disabled')+'</div></div>';
    confirmDialog('工作流库',body,'本页使用',()=>{
        const id=flowChosen(c);
        pageFlow=id===state.preferences.workflow?null:{id,rev:c.rev,view:c.view};
        forgetFlowSheet();paintWorkflow();lastFocus=$('#flowSelect');
        notify('当前工作流 · '+workflowOptions[id]+'，草稿未改动');
    });
    $('#compactFlowPicker').addEventListener('change',e=>inspectFlow(c,e.target.value).catch(report));
    const choice=activeFlow(),menu=$('.workflow-menu');
    const active=menu.querySelector('[data-flow="'+choice+'"]');
    if(active)menu.scrollTop=Math.max(0,active.getBoundingClientRect().top-menu.getBoundingClientRect().top-menu.clientHeight/2);
    return inspectFlow(c,choice);
}
function matchesWorkflowUpdate(result,c){
    if(!result||result.locked||result.private||result.revision!==c.rev+1||state.revision!==c.rev||
       result.preferences.workflow!==c.id)return false;
    return JSON.stringify(result.preferences)===JSON.stringify({...state.preferences,workflow:c.id});
}
function takeWorkflowSettings(result,c){
    if(!matchesWorkflowUpdate(result,c))return false;
    state.preferences=result.preferences;state.revision=result.revision;pageFlow=null;
    paintWorkflow();return true;
}
async function checkSavedFlow(){
    const c=flowRecheck;
    if(!c||state.locked||state.private||!document.hasFocus()||document.hidden)return;
    const ctx=contextVersion;
    const fresh=await api('snapshot').catch(()=>null);
    if(contextVersion!==ctx||c!==flowRecheck||state.locked||state.private||!document.hasFocus())return;
    flowRecheck=null;
    if(!takeWorkflowSettings(fresh,c)&&state.revision!==fresh?.revision)notify('本机设置已经变化，请在主页重新检查',true);
}
function saveFlow(){
    const c=flowLibrary,id=flowChosen(c);
    if(id===state.preferences.workflow||!state.monitored)return;
    const old=state.preferences.workflow,until=performance.now()+45000;
    const name=workflowOptions[id];
    forgetFlowSheet();
    confirmDialog('更改默认流程','<div class="stack" id="flowDefault"><p>从「'+h(workflowOptions[old])+'」改为「'+h(name)+'」。</p>'+
        '<p class="small">只保存流程选择。不会修改草稿、切换服务、改变处理范围或发出请求。未处理的片段需要先核对。</p></div>',
        '保存默认流程',async()=>{
            if(!document.hasFocus()||document.hidden||flowSaving||performance.now()>=until||
                c.ctx!==contextVersion||c.view!==activeView||c.rev!==state.revision||state.locked||state.private||
                !state.monitored||$('#flowDefault')?.innerHTML!==shown)throw Error('请重新核对流程');
            flowSaving=true;
            try{
                const fresh=await api('workflow_default',{workflow:id,previous:old,confirmed:true,revision:c.rev});
                if(c.ctx!==contextVersion||c.view!==activeView||!document.hasFocus()){
                    flowRecheck={rev:c.rev,id};await checkSavedFlow();return;
                }
                if(!takeWorkflowSettings(fresh,c))throw Error('请重新检查保存结果');
                lastFocus=$('#flowSelect');notify('已设为默认 · '+name);
            }catch(e){
                flowRecheck={rev:c.rev,id};await checkSavedFlow();
                if(dom.dialog.open&&$('#flowDefault')?.isConnected)dismiss();
                if(c.ctx===contextVersion)notify(e.message,true);
            }finally{flowSaving=false;}
        });
    const box=$('#flowDefault'),shown=box.innerHTML;
    setTimeout(()=>{
        if(!flowSaving&&box.isConnected&&dom.dialog.open){dismiss();notify('确认已到期，请重新选择工作流');}
    },Math.max(0,until-performance.now()));
}
function flowActions(){
    return {flows:openFlows,
        flowInspect:b=>{if(b.isConnected)return inspectFlow(flowLibrary,b.dataset.flow);},
        flowSettings:()=>{if(workflowValid(flowLibrary)){forgetFlowSheet();tab='service';go('settings');}},
        pinFlow:b=>{if(b.isConnected&&!b.disabled)saveFlow();}
    };
}
window.addEventListener('focus',()=>checkSavedFlow().catch(report));
document.addEventListener('visibilitychange',()=>{
    if(document.hidden){
        flowVisibility++;
        if(rewritePermit)dropRewrite();
        if($('#workflowSheet')||$('#flowDefault')||$('#rewriteReview'))dismiss();
        leaveFlowPage();
    }else checkSavedFlow().catch(report);
});
