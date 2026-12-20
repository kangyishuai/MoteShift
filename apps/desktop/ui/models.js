// One explicit loopback profile per server. Never infer an address or select
// the first instance just because a bookmark shares a title or directory.
const isModelHost=s=>s.kind==='agent'&&s.model==='opencode-v2'&&s.boundary==='local';
const modelHosts=()=>state.preferences.services.filter(isModelHost);
const modelLabel=m=>m?[m.providerID,m.id,m.variant].filter(Boolean).join(' · '):'未提供';
function modelHostDialog(id,copy=false){
    if(state.locked||state.private)return;
    const p=state.preferences,rev=state.revision;
    const source=p.services.find(t=>t.id===id&&isModelHost(t));
    if(id&&!source)throw Error('请重新选择本机服务');
    const old=source&&!copy?source:null;
    const serviceId=old?.id||newServiceId();
    const attrs='data-key="'+h(serviceId)+'"';
    confirmDialog('本机 OpenCode V2',
        '<p>只登记已经运行的本机服务。不会启动助手、扫描端口或自动连接。</p>'+
        field('名称',input('ocName',source?.name||'本机 OpenCode','方便辨认的名称','maxlength="40"'))+
        field('本机地址',input('ocOrigin',source?.url||'','http://127.0.0.1:4096','type="url" autocomplete="off" spellcheck="false"'))+
        '<p class="small">请填本机回环地址和端口，不加 API 路径。需要认证时可在保存后设置独立密码。更换地址前先移除旧凭据。</p>'+
        (old?'<div class="actions">'+btn('serviceCopy','复制为新服务','copy','chip',attrs)+btn('serviceRemove','移除服务','trash','danger chip',attrs)+'</div>':''),
        '保存到本机',async()=>{
            if(rev!==state.revision||state.private||state.locked)throw Error('设置已变化，请重新打开');
            const entry={name:$('#ocName').value.trim(),url:$('#ocOrigin').value.trim(),kind:'agent',boundary:'local',
                model:'opencode-v2',timeout_secs:8,id:serviceId};
            if(!entry.name||!/^http:\/\/(?:127\.0\.0\.1|\[::1\]):[1-9]\d{3,4}\/?$/.test(entry.url))
                throw Error('请填写名称和本机地址，端口范围 1024 至 65535');
            const services=old?p.services.map(s=>s.id===id?entry:s):[...p.services,entry];
            await update({services});
        });
}
function modelSource(button,action='models'){
    const t=taskAt(button),hosts=modelHosts(),version=boardVersion;
    if(t.provider!=='opencode'||t.opencodePrivate||!hosts.length)throw Error('请先添加本机 OpenCode 服务');
    const options=Object.fromEntries(hosts.map(s=>[s.id,s.name+' · '+s.url]));
    confirmDialog('选择本机实例',identity(t)+
        field('服务',select('modelHost',{'':'请选择这条会话所属的本机地址',...options},''))+
        '<label class="toggle"><span>使用这个地址保存的独立密码</span><input id="modelPassword" type="checkbox"></label>'+
        '<p class="small">确认服务由你信任的本机程序提供。回环地址可能被其他程序占用。不勾选时不会读取密码。</p>',
        '核对范围',async()=>{
            const host=hosts.find(s=>s.id===$('#modelHost').value);
            if(!host||version!==boardVersion)throw Error('请选择仍然有效的服务');
            const extra={config:state.revision,service:host.id,url:host.url,withPassword:$('#modelPassword').checked,reference:t.reference};
            await prepareTask(dom.dialog.querySelector('[data-action="accept"]'),action,extra,t);
        });
}
function modelReview(info){
    return '<div class="tip"><b>OpenCode V2</b><p class="small">'+h(info.url)+' · '+(info.withPassword?'会使用该地址的密码':'不使用密码')+'</p></div>'+
        '<p>仅请求此会话的基本信息和本机服务的模型列表。不发送草稿，不读取消息历史或更改模型。</p>'+
        '<p class="small">会把上面的会话编号交给此地址。外部程序可能按自己的配置刷新模型。回复中的其他元数据只在内存中筛选。</p>';
}
function modelSwitchControls(t,attrs){
    const sheet=t.catalog,info=sheet.models;
    if(t.pending)return '<p class="small">可以读取选项，不能借此解冻。</p>';
    if(!Number.isFinite(sheet.until)||sheet.until-performance.now()<=17000)return '<p class="small">时间不足，请重新读取模型。</p>';
    if(state.preferences.boundary!=='cloud')return '<p class="small">当前范围仅可查看。更改会话模型需允许外部服务。</p>';
    if(['offline','approval','question'].includes(t.state))return '<p class="small">请在宿主核对任务状态和未完成的请求。</p>';
    if(!info.selected)return '<p class="small">未读到当前选择，请在宿主核对。</p>';
    const choices=Object.fromEntries(info.choices.flatMap((v,i)=>modelLabel(v)===modelLabel(info.selected)?[]:[['m'+i,modelLabel(v)]]));
    if(!Object.keys(choices).length)return '<p class="small">没有其他可核对的选项。</p>';
    return '<div class="stack">'+field('更改此会话的模型或档位',select('nextModel',{'':'请选择新模型或档位',...choices},''))+
        btn('modelSwitch','核对变更','right','chip',attrs+' data-selection="'+h(sheet.identity)+'"')+'</div>';
}
function startModelSwitch(button){
    const task=taskAt(button),sheet=task.catalog,value=$('#nextModel')?.value;
    if(!sheet||sheet.until<=performance.now()+17000||button.dataset.selection!==sheet.identity||!/^m[0-9]+$/.test(value||''))throw Error('请重新读取模型并选择有效选项');
    const next=sheet.models.choices[Number(value.slice(1))];
    if(!next||modelLabel(next)===modelLabel(sheet.models.selected))throw Error('请选择其他模型或档位');
    return prepareTask(button,'switch_model',{catalog:sheet.identity,next,reference:task.reference,config:state.revision});
}
function modelChangePreview(info){
    const {choice,source}=info;
    return '<div class="panel inset" id="modelChangePreview"><small>'+h(source.url)+' · '+h(choice.fingerprint)+'</small><p>当前 · '+h(modelLabel(choice.from))+
        '</p><p><b>改为 · '+h(modelLabel(choice.to))+'</b></p><small>'+(source.withPassword?'再次使用此地址的独立密码':'不使用密码')+'</small></div>'+
        '<p class="alert">可能影响这条会话的后续模型调用，包括正在进行的任务。当前步骤或重试仍可能用旧模型。可能把已有上下文发往外部提供方并产生费用。不会更改全局设置。</p>'+
        '<p>不会代发草稿。其他客户端的并发设置可能互相覆盖。没有明确成功回执和一致的回读时，轻遥将冻结后续变更，本版无法解除这项冻结。请回宿主管理。</p>';
}
function modelSection(t,attrs){
    if(t.provider!=='opencode'||t.opencodePrivate)return '';
    const sheet=t.catalog;
    const lookup=modelHosts().length?btn('taskModels','读取模型','refresh','chip',attrs):btn('services','设置服务','right','chip');
    const top='<div class="spread"><b>会话模型</b>'+lookup+'</div>';
    if(!sheet||performance.now()>=sheet.until)return top+'<p class="small">只支持已登记的本机 OpenCode V2。读取后显示会话选择，实际调用仍需在宿主核对。</p>';
    const info=sheet.models;
    return top+'<div class="panel inset" data-model="'+h(t.id)+'" data-revision="'+t.revision+'" data-catalog="'+h(sheet.identity)+'"><small>'+h(sheet.source.url)+' · 地址与会话指纹 '+h(info.fingerprint)+'</small>'+
        '<p>查询时已选 · '+h(modelLabel(info.selected))+'</p><p class="small">当前步骤实际使用 · 未知</p>'+
        '<details><summary>可用模型和档位 · '+info.choices.length+'</summary><ul class="model-list">'+
        info.choices.map(v=>'<li>'+h(modelLabel(v))+'</li>').join('')+'</ul></details>'+
        '<small>仅列本次可核对的启用项。请在原会话检查实际生效时间。</small>'+modelSwitchControls(t,attrs)+'</div>';
}
let catalogExpiry;
function catalogTimer(list,began){
    clearTimeout(catalogExpiry);
    const active=list.items.find(t=>t.catalog);
    const sheet=active?.catalog;
    const left=sheet?Math.floor(sheet.remaining-(performance.now()-began)):0;
    if(active&&(!Number.isFinite(left)||left<=0))delete active.catalog;
    if(active?.catalog)sheet.until=performance.now()+left;
    for(const block of $$('#dialog [data-model]')){
        if(!active?.catalog||block.dataset.model!==active.id||block.dataset.revision!==String(active.revision)||
            block.dataset.catalog!==sheet.identity)block.textContent='内容已失效，请重新核对模型';
    }
    if(!active?.catalog)return;
    catalogExpiry=setTimeout(()=>{
        if(board!==list)return;
        delete active.catalog;
        for(const block of $$('[data-model]'))if(block.dataset.model===active.id)block.textContent='已过期，请重新读取模型';
    },left);
}
function modelActions(){
    return {addModelHost:()=>modelHostDialog(),taskModels:modelSource,modelSwitch:startModelSwitch};
}
