// The host supplied these labels. Choices are temporary DOM state only.
// No reply, credential, approval, or clipboard endpoint is reachable here.
let questionTimer,questionListTimer,questionEpoch=0;
document.addEventListener('visibilitychange',()=>{
    if(!document.hidden||page!=='agents')return;
    questionEpoch++;
    if($('#questionSheet')||taskPreview)dismiss();
    abortTask();
});
function formReview(info){
    return '<div class="tip"><b>OpenCode V2</b><p class="small">'+h(info.url)+' · '+
        (info.withPassword?'使用这个地址的独立密码':'不用密码')+'</p></div>'+
        '<p>将会话编号发给此本机地址，读取此会话的待答表单。读取前后会核对同一会话与工作目录。</p>'+
        '<p class="small">表单可能含敏感信息。只在本机显示可核对的选项，部分问题需回原助手查看。不会回答、批准、取消或更改任务。</p>';
}
function questionRow(t){
    return t.forms?'<small class="activity" data-questions="'+h(t.forms.identity)+'">可查看选项 · '+t.forms.count+' 题</small>':'';
}
function questionSection(t,attrs){
    if(t.provider!=='opencode'||t.opencodePrivate||!modelHosts().length)return '';
    const sheet=t.forms;
    let result='<div class="spread"><b>待答问题</b>'+btn('taskForms','读取问题','refresh','chip',attrs)+'</div>';
    if(!sheet)return result+'<p class="small">只在本机临时勾选。答复与审批请回 OpenCode 处理。</p>';
    result+='<div class="tip" data-questions="'+h(sheet.identity)+'"><b>可查看 '+sheet.count+' 题</b>'+
        (sheet.omitted?'<p class="small">另有 '+sheet.omitted+' 份表单需回原助手查看。</p>':'')+
        '<div class="actions">'+btn('openQuestions','临时勾选','right','chip',attrs+' data-sheet="'+h(sheet.identity)+'"')+'</div></div>';
    return result;
}
function discardQuestions(){
    questionEpoch++;
    clearTimeout(questionTimer);
    const view=$('#questionSheet');
    if(view)view.replaceChildren();
}
function clearQuestionList(){
    clearTimeout(questionListTimer);
    discardQuestions();
    if(board)for(const t of board.items)delete t.forms;
    for(const n of $$('[data-questions]'))n.textContent='';
}
function matchesQuestions(root,list){
    return root.dataset.config===String(state.revision)&&!state.locked&&!state.private&&
        list?.items.some(t=>t.id===root.dataset.owner&&String(t.revision)===root.dataset.revision&&
            t.provider==='opencode'&&t.reference===root.dataset.reference);
}
function trackQuestions(list,began){
    const root=$('#questionSheet');
    if(root&&!matchesQuestions(root,list))expireQuestions(root);
    clearTimeout(questionListTimer);
    const task=list.items.find(t=>t.forms),sheet=task?.forms;
    if(sheet){
        const left=sheet.remaining;
        if(!Number.isFinite(left)||left<=0||left>60000||began+left<=performance.now())delete task.forms;
        else sheet.until=began+left;
    }
    for(const n of $$('#dialog [data-questions]')){
        if(!task?.forms||n.dataset.questions!==sheet.identity)n.textContent='已失效，请重新读取问题';
    }
    if(!task?.forms)return;
    questionListTimer=setTimeout(()=>{
        if(board!==list||task.forms!==sheet)return;
        delete task.forms;
        for(const n of $$('[data-questions]'))if(n.dataset.questions===sheet.identity)n.textContent='已过期，请重新读取问题';
    },Math.max(0,sheet.until-performance.now()));
}
function questionField(field,n){
    const kind=field.multi?'多选 · 最多 '+field.max+' 项':'单选';
    const hint=field.min>0?' · 至少 '+field.min+' 项':' · 可跳过';
    const choice=o=>'<button type="button" class="note-choice" data-action="markChoice" aria-pressed="false">'+
        '<i aria-hidden="true"></i><span>'+h(o.label)+(o.description?'<small>'+h(o.description)+'</small>':'')+'</span></button>';
    return '<fieldset class="question-field" data-maximum="'+field.max+'" data-many="'+field.multi+'">'+
        '<legend>'+n+' · '+h(field.title)+'</legend><small>'+kind+hint+'</small>'+
        (field.description?'<p class="small">'+h(field.description)+'</p>':'')+
        field.choices.map(choice).join('')+
        (field.custom?'<small>其他答案请在原助手填写。</small>':'')+'</fieldset>';
}
function questionBody(task,response,until){
    const content=response.content;
    let index=0;
    const groups=content.groups.map(g=>'<section><h3>'+h(g.title)+'</h3>'+g.fields.map(f=>questionField(f,++index)).join('')+'</section>').join('');
    return '<div id="questionSheet" class="stack" data-until="'+until+'">'+
        '<div class="tip"><b>仅本机勾选，不会提交</b><p class="small">问题来自本次查询，可能已经变化。关闭、失焦或到期会清空。请回 OpenCode 逐项核对，谨慎处理授权。</p></div>'+
        '<div><b>'+h(task.title)+'</b><p class="small">'+h(task.reference)+' · '+h(response.url)+'</p>'+
        '<small>会话指纹 '+h(content.fingerprint)+' · 打开后约 '+Math.max(1,Math.ceil((until-performance.now())/1000))+' 秒清空</small></div>'+
        (content.omitted?'<small>另有 '+content.omitted+' 份表单未展示，请回原助手查看。</small>':'')+
        groups+'<p class="small" id="markCount" role="status">尚未勾选</p></div>';
}
function expireQuestions(root){
    if(!root?.isConnected)return;
    discardQuestions();dismiss();
    notify('临时选项已清空，未发送答复');
}
async function openQuestions(button){
    const t=taskAt(button),sheet=t.forms,start=performance.now(),view=activeView,ctx=contextVersion,cycle=focusCycle,epoch=questionEpoch;
    const generation=boardVersion,config=state.revision;
    if(!sheet||sheet.identity!==button.dataset.sheet||!(sheet.until>start)||!dom.dialog.open||!document.hasFocus())throw Error('请重新读取问题');
    button.disabled=true;
    let response;
    try{response=await api('task_view_forms',{...taskKey(t),identity:sheet.identity,config:state.revision,reference:t.reference});}
    catch(error){
        if(!button.isConnected||!dom.dialog.open||epoch!==questionEpoch||ctx!==contextVersion||cycle!==focusCycle)return;
        await loadBoard();throw error;
    }
    if(!dom.dialog.open||!button.isConnected||!document.hasFocus()||document.hidden||view!==activeView||ctx!==contextVersion||
        generation!==boardVersion||config!==state.revision||!board?.items.includes(t)||
        cycle!==focusCycle||epoch!==questionEpoch||state.private||state.locked||t.forms!==sheet||page!=='agents')return;
    const until=Math.min(sheet.until,start+response.remaining);
    if(response.id!==t.id||response.revision!==t.revision||response.identity!==sheet.identity||!(until>performance.now()))throw Error('问题已失效');
    delete t.forms;
    for(const n of $$('[data-questions]'))if(n.dataset.questions===sheet.identity)n.textContent='';
    confirmDialog('临时勾选',questionBody(t,response,until),null,null);
    const root=$('#questionSheet');
    Object.assign(root.dataset,{owner:t.id,revision:String(t.revision),config:String(config),reference:t.reference});
    questionTimer=setTimeout(()=>expireQuestions(root),Math.max(0,until-performance.now()));
}
function markChoice(b){
    const root=b.closest('#questionSheet');
    if(!root||!root.isConnected||!matchesQuestions(root,board)||!dom.dialog.open||!document.hasFocus()||page!=='agents'||document.hidden||
        state.private||state.locked||!(performance.now()<Number(root.dataset.until))){expireQuestions(root);return;}
    const field=b.closest('fieldset');
    const message=$('#modalError');
    message.textContent='';
    const result=toggleChoice(b,field);
    if(!result){
        message.textContent='已达到本题上限。再次按已选项即可取消。';
        notify(message.textContent);return;
    }
    const count=root.querySelectorAll('[aria-pressed=true]').length;
    $('#markCount').textContent='本机已勾选 '+count+' 项，未发送';
}
function toggleChoice(b,field){
    const selected=field.querySelectorAll('[aria-pressed=true]');
    const next=b.getAttribute('aria-pressed')!=='true';
    if(next){
        if(field.dataset.many==='false')for(const item of selected)item.setAttribute('aria-pressed','false');
        else if(selected.length>=Number(field.dataset.maximum))return false;
    }
    b.setAttribute('aria-pressed',String(next));
    return true;
}
function formActions(){
    return {taskForms:b=>modelSource(b,'forms'),openQuestions,markChoice};
}
