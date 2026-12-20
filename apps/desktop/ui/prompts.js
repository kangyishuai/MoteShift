// Local templates are text. Opening a template does not fill any value,
// start a provider, copy text, or grant permission to contact an assistant.
let templateSheet=null,templateSync=null;
const templateKeys={text:'正文',project:'项目',selection:'选区'};
const templateOrigins={manual:'手动填写',draft:'当前草稿全文',dictionary:'当前词表名',selection:'当前选区'};
const templateEdits={create:'新建提示词',update:'编辑提示词',duplicate:'另存一份',first:'移到最前',remove:'移除提示词',workflow:'复制到 W12'};
const templatePlace={append:'追加到草稿',replace:'只替换选区',replace_all:'替换草稿全文'};
const objectSame=(a,b)=>JSON.stringify(a)===JSON.stringify(b);
const sameTemplate=(a,b)=>a?.name===b?.name&&a?.text===b?.text;
const bytesForPrompt=text=>new TextEncoder().encode(text).length;
const literalPrompt=text=>'<div class="template-text"><bdi>'+markedText(text)+'</bdi></div>';
function templateFields(text){
    const fields=[];
    let part=text;
    while(part.includes('{{')){
        const i=part.indexOf('{{'),j=part.indexOf('}}',i+2);
        const k=part.slice(i+2,j).trim();
        if(j<0||part.slice(0,i).includes('}}')||!Object.hasOwn(templateKeys,k))return null;
        if(!fields.includes(k))fields.push(k);
        part=part.slice(j+2);
    }
    return part.includes('}}')?null:fields;
}
function expandLocally(text,values){
    return text.replace(/\{\{([^{}]*)\}\}/gu,(_,name)=>values[name.trim()]);
}
function templateLabel(item,index){
    const vars=templateFields(item.text);
    const caption=vars?(vars.length?vars.map(k=>templateKeys[k]).join(' · '):'固定文字'):'变量待修正';
    return '<button type="button" class="row library-row" data-action="promptUse" data-prompt="'+index+'">'+
        '<span class="body"><small>第 '+(index+1)+' 项 · '+caption+'</small><b><bdi>'+markedText(item.name)+'</bdi></b>'+
        '<small><bdi>'+markedText([...item.text].slice(0,78).join(''))+([...item.text].length>78?'…':'')+'</bdi></small></span>'+icon('right',18)+'</button>';
}
function promptPanel(){
    const list=state.preferences.prompts;
    if(state.private)return '<section class="panel"><h2>常用提示词</h2><p>隐私模式下不显示模板。</p></section>';
    return '<section class="panel" id="promptPanel"><div class="spread"><h2>常用提示词</h2>'+btn('promptLibrary','全部 '+list.length,'right','quiet chip')+'</div>'+
        (list.length?list.slice(0,3).map(templateLabel).join(''):'<p class="small">新建一条提示词，之后可在这里或语音草稿调用。</p>')+'</section>';
}
function templatePage(){
    return !!state&&!state.private&&!state.locked&&!locking&&['agents','voice'].includes(page)&&document.hasFocus()&&!document.hidden;
}
function templateLive(c){
    return c&&templateSheet===c&&c.view===activeView&&c.ctx===contextVersion&&page===c.page&&
        c.edit===state.edit&&c.revision===state.revision&&c.user===userEdit&&templatePage()&&
        dom.dialog.open&&!!$('#promptSheet');
}
function retireTemplate(c){
    c.serial++;clearTimeout(c.timer);
    const token=c.token;c.token=null;
    if(token)api('prompt_drop',{token}).catch(()=>{});
}
function closeTemplate(){
    const c=templateSheet;
    if(!c)return;
    templateSheet=null;retireTemplate(c);
    c.bindings=null;c.form=null;c.item=null;c.range=null;c.preview=null;
    $('#promptSheet')?.replaceChildren();
}
function templateStart(){
    if(!templatePage()||templateSheet||templateSync||dom.dialog.open)return null;
    const c={view:activeView,page,ctx:contextVersion,user:userEdit,edit:state.edit,revision:state.revision,
        serial:0,query:'',offset:0,index:-1};
    templateSheet=c;return c;
}
function templateDialog(name,html,button=null,run=null,danger=false){
    confirmDialog(name,'<div class="stack" id="promptSheet">'+html+'</div>',button,run,danger,'prompts');
}
function libraryList(c){
    const normalize=s=>s.normalize("NFKC").trim().replace(/\s+/gu," ").toLowerCase();
    const key=normalize(c.query);
    const rows=state.preferences.prompts.flatMap((v,i)=>normalize(v.name+' '+v.text).includes(key)?[i]:[]);
    const n=rows.length,shown=rows.slice(c.offset,c.offset+6);
    $('#libraryItems').innerHTML=shown.map(i=>templateLabel(state.preferences.prompts[i],i)).join('')||
        '<p class="small">没有匹配的模板。可改用其他关键词或新建提示词。</p>';
    $('#libraryPager').innerHTML=(n>6?btn('promptPrev','','left','chip quiet','aria-label="上一页" '+(c.offset?'':'disabled')):'')+
        '<small role="status">'+(n?(c.offset+1)+' – '+(c.offset+shown.length)+' / '+n:'0 项')+'</small>'+
        (n>6?btn('promptNext','','right','chip quiet','aria-label="下一页" '+(c.offset+6<n?'':'disabled')):'');
    c.visible=shown;
}
function templateLibrary(c){
    if(!c)return;
    retireTemplate(c);c.step='library';c.form=null;c.item=null;c.bindings=null;c.range=null;c.index=-1;
    const body='<div class="template-search">'+input('librarySearch',c.query,'搜索标题或正文','maxlength="120" aria-label="筛选提示词" autocomplete="off" spellcheck="false"')+
        btn('promptNew','新建','plus','chip')+'</div>'+
        '<div class="spread"><small>前 3 项出现在助手页</small><div class="actions" id="libraryPager"></div></div><div id="libraryItems"></div>';
    templateDialog('提示词库',body);
    libraryList(c);
    $('#librarySearch').addEventListener('input',e=>{
        if(!templateLive(c)||!e.target.isConnected)return;
        c.query=e.target.value;c.offset=0;libraryList(c);
    });
}
function templateBackButton(){return btn('promptReturn','提示词库','left','quiet chip');}
function prepareTemplateItem(c,b){
    if(!c||!b.isConnected)return;
    const i=Number(b.dataset.prompt),item=state.preferences.prompts[i];
    if(!Number.isSafeInteger(i)||i<0||!item||c.step==='library'&&!c.visible.includes(i))return;
    const expected=document.createElement('div');
    expected.innerHTML=templateLabel(item,i);
    if(b.innerHTML!==expected.firstElementChild.innerHTML)throw Error('提示词列表已变化，请重新核对');
    c.index=i;c.item={name:item.name,text:item.text};
    c.bindings={};c.mode='append';c.range=null;
    useTemplate(c);
}
function templateExample(proof,source){
    const fields=templateFields(source);
    if(!fields||proof?.source!==source||!objectSame(proof.fields,fields)||typeof proof.body!=='string'||
        !proof.values||fields.some(k=>typeof proof.values[k]!=='string')||expandLocally(source,proof.values)!==proof.body)
        throw Error('例句与模板不一致');
    return '<div class="tip">' +(proof.short?'变量出现次数较多，使用简短的内置样例。':'仅用内置样例，不读草稿或项目内容。')+'</div>'+literalPrompt(proof.body);
}
async function inspectTemplate(c){
    const source=$('#promptText')?.value??c.item?.text;
    const box=$('#promptExample'),stamp=++c.serial;
    if(!source?.trim())throw Error('请先填写提示词正文');
    box.textContent='正在试填…';
    try{
        const demo=await api('prompt_sample',{source,revision:c.revision,edit:c.edit});
        if(templateLive(c)&&box.isConnected&&stamp===c.serial)box.innerHTML=templateExample(demo,source);
    }catch(e){if(templateLive(c)&&box.isConnected&&stamp===c.serial)box.textContent=e.message;}
}
function templateEditor(c,kind,seed=null){
    if(!c)return;
    retireTemplate(c);c.step='edit';c.kind=kind;
    const initial=seed||c.item||{name:'',text:''};
    c.form={name:initial.name,text:initial.text};
    const tokens=Object.keys(templateKeys).map(key=>btn('promptInsert','{{'+key+'}}','','chip quiet','data-slot="'+key+'"')).join('');
    const body=field('标题',input('promptTitle',initial.name,'例如 代码审查','autocomplete="off"'))+
        field('正文',area('promptText','','请输入提示词。可在光标位置插入变量。','spellcheck="false"'))+
        '<div class="actions">'+tokens+'</div><p class="small">正文最多 8 KiB。变量需在使用时填写，试填不会调用助手。</p>'+
        '<div class="spread">'+templateBackButton()+btn('promptSample','试填示例','','chip')+'</div>'+
        '<div id="promptExample" role="status"></div>';
    templateDialog(templateEdits[kind],body,'预览变化',()=>reviewLibrary(c,kind));
    $('#promptText').value=initial.text;
    for(const v of [$('#promptTitle'),$('#promptText')]){
        v.addEventListener('input',()=>{
            if(!v.isConnected||!templateLive(c))return;
            c.serial++;c.form=templateInput(c);
            $('#promptExample').replaceChildren();
        });
    }
}
function templateInput(c){
    const text=$('#promptText').value;
    const previous=c.form?.text;
    return {name:$('#promptTitle').value,text:previous?.replace(/\r\n?/g,'\n')===text?previous:text};
}
function promptVariable(c,k){
    const fieldId='prompt-'+k;
    const available=k==='project'||k==='text'&&state.draft.trim()||k==='selection'&&page==='voice'&&$('#editor')?.selectionEnd>$('#editor')?.selectionStart;
    const from=({text:'引用草稿全文',selection:'引用当前选区',project:'引用词表名'})[k];
    const load=available?btn('promptFill',from,'plus','quiet chip','data-slot="'+k+'"'):'';
    const origin=c.bindings[k]?.from||'manual';
    return '<section class="slot-input"><div class="spread"><label for="'+fieldId+'"><b>'+templateKeys[k]+'</b> <small id="origin-'+k+'">'+templateOrigins[origin]+'</small></label>'+
        load+'</div>'+area(fieldId,'','请填写'+templateKeys[k],'spellcheck="false" rows="2" data-name="'+k+'"')+'</section>';
}
function useTemplate(c){
    retireTemplate(c);c.step='use';
    const p=c.item,keys=templateFields(p.text);
    c.fields=keys;
    const menu=templateBackButton()+btn('promptEdit','编辑','edit','chip quiet')+
        btn('promptClone','另存','copy','chip quiet')+(c.index>0?btn('promptFirst','移到最前','up','chip quiet'):'')+
        btn('promptRemove','移除','trash','chip quiet');
    const canCopy=keys&&!keys.length&&bytesForPrompt(p.text)<=4096&&p.text!==state.preferences.custom_prompt;
    const variableSection=keys?keys.map(k=>promptVariable(c,k)).join(''):'<p class="alert">模板含有无法识别的变量，编辑修正后才能使用。</p>';
    const editor=$('#editor');
    let replacement='';
    if(page==='voice'&&editor&&editor.value.trim()){
        const selected=editor.selectionEnd>editor.selectionStart;
        const mode=selected?'replace':'replace_all';
        const target=selected?editor.value.slice(editor.selectionStart,editor.selectionEnd):editor.value;
        if(bytesForPrompt(target)<=16384&&target.trim()){
            replacement=field('写到哪里',select('templatePlace',{append:templatePlace.append,[mode]:templatePlace[mode]},c.mode));
        }
    }
    if(!replacement)c.mode='append';
    const body='<div class="spread"><small>第 '+(c.index+1)+' 项</small><div class="actions">'+menu+'</div></div>'+
        '<div id="promptSource"><h3><bdi>'+markedText(p.name)+'</bdi></h3>'+literalPrompt(p.text)+'</div>'+
        variableSection+(keys?'<div class="spread">'+btn('promptSample','试填示例','','chip quiet')+
            (canCopy?btn('promptWorkflow','复制到 W12','','chip quiet'):'')+'</div><div id="promptExample" role="status"></div>':'')+
        replacement+'<small>只写入本机草稿。不会运行命令、发送给助手或使用剪贴板。</small>';
    templateDialog('使用提示词',body,keys?'预览结果':null,keys?()=>reviewPromptDraft(c):null);
    c.shown=$('#promptSource').innerHTML;
    for(const k of keys||[]){
        const box=$('#prompt-'+k);
        box.value=c.bindings[k]?.value||'';
        box.addEventListener('input',()=>{
            if(!templateLive(c)||!box.isConnected)return;
            c.serial++;c.bindings[k]={from:'manual',value:box.value};
            if(k==='selection')c.range=null;
            $('#origin-'+k).textContent=templateOrigins.manual;
        });
    }
    $('#templatePlace')?.addEventListener('change',e=>{c.mode=e.target.value;c.serial++;});
}
function fillTemplate(c,key){
    if(!c.fields?.includes(key)||c.step!=='use')return;
    let value,from;
    if(key==='selection'){
        const span=editorSpan();
        if(!span.selected)throw Error('请先选中草稿里的文字');
        c.range=span;from='selection';value=span.text;
    }else if(key==='text'){
        from='draft';value=state.draft.replace(/\r\n?/g,'\n');
    }else{
        from='dictionary';value=state.preferences.dictionary;
    }
    if(!value.trim()||bytesForPrompt(value)>16384)throw Error('引用的内容为空或超过 16 KiB');
    const box=$('#prompt-'+key);
    c.serial++;c.bindings[key]={from,value};box.value=value;
    $('#origin-'+key).textContent=templateOrigins[from];
    box.focus();
}
function promptDraftRequest(c){
    if(!templateLive(c)||c.step!=='use'||!sameTemplate(c.item,state.preferences.prompts[c.index])||
        $('#promptSource')?.innerHTML!==c.shown||($('#templatePlace')?.value||'append')!==c.mode)throw Error('模板已变化，请重新查看');
    const variables={};
    for(const k of c.fields){
        const value=$('#prompt-'+k).value;
        if(!value.trim())throw Error('请填写「'+templateKeys[k]+'」');
        if(bytesForPrompt(value)>16384)throw Error('每个变量最多 16 KiB');
        if(!c.bindings[k]||value!==c.bindings[k].value||$('#origin-'+k).textContent!==templateOrigins[c.bindings[k].from])
            throw Error('变量来源已变化，请重新填写');
        variables[k]={...c.bindings[k]};
    }
    const span=c.mode!=='append'||variables.selection?.from==='selection'?editorSpan():undefined;
    if(span&&(variables.selection?.from==='selection'&&!sameSpan(c.range)||
        (c.mode==='replace'&&!span.selected)||(c.mode==='replace_all'&&span.selected)))throw Error('选区已变化，请重新选择');
    return {kind:'draft',index:c.index,original:c.item,variables,span,mode:c.mode};
}
function checkDraftProof(c,request,review){
    if(!review||c.index!==review.index||!sameTemplate(c.item,review.original)||!objectSame(c.fields,review.fields)||
        request.mode!==review.mode||!review.origins||Object.keys(review.origins).length!==c.fields.length||
        c.fields.some(k=>review.origins[k]!==request.variables[k]?.from))return false;
    const values=Object.fromEntries(c.fields.map(k=>[k,request.variables[k].value]));
    if(expandLocally(c.item.text,values)!==review.body||!review.body.trim()||bytesForPrompt(review.body)>16384)return false;
    if(request.span){
        if(!sameSpan(request.span)||!['start','end','selected','revision','edit'].every(k=>request.span[k]===review.span?.[k]))return false;
    }else if(review.span!==null)return false;
    return request.mode==='append'?review.previous===null:
        typeof review.previous==='string'&&review.previous.replace(/\r\n?/g,'\n')===request.span.text;
}
function editProposal(c,kind){
    const creating=kind==='create';
    if(!creating&&!sameTemplate(state.preferences.prompts[c.index],c.item))throw Error('提示词已变化');
    const edit=creating?{kind}:{kind,index:c.index,original:c.item};
    if(['update','duplicate','create'].includes(kind)){
        const item=templateInput(c);
        if(!item.name.trim()||bytesForPrompt(item.name)>120)throw Error('请填写标题，最多 120 字节');
        if(!item.text.trim()||bytesForPrompt(item.text)>8192)throw Error('请填写提示词正文，最多 8 KiB');
        if(!templateFields(item.text))throw Error('只支持 text、project 和 selection 变量，请核对花括号');
        edit.item=item;c.form=item;
    }
    return edit;
}
function validEdit(c,change,review){
    const before=state.preferences.prompts.length;
    const count=before+(['create','duplicate'].includes(change.kind)?1:change.kind==='remove'?-1:0);
    const editing=!!change.item;
    const e=review?.edit;
    if(!e||change.kind!==e.kind||e.index!==change.index||review.before!==before||review.after!==count||
        editing!==!!e.item||!!e.original!==!!change.original||
        editing&&!sameTemplate(e.item,change.item)||e.original&&!sameTemplate(e.original,c.item)||
        !objectSame(review.fields,editing?templateFields(change.item.text):[]))return false;
    const w=review.workflow;
    return change.kind==='workflow'?w&&w.before===state.preferences.custom_prompt&&w.after===c.item.text&&
        w.active===(state.preferences.workflow==='W12')&&typeof w.instruction==='string'&&w.instruction.endsWith(w.after):w===null;
}
async function templateProof(c,request,validate){
    if(!templateLive(c)||c.busy)throw Error('请返回提示词库重新选择');
    c.busy=true;
    const started=performance.now(),serial=++c.serial;
    const controls=$$('#promptSheet button:not(:disabled),#promptSheet input:not(:disabled),#promptSheet textarea:not(:disabled),#promptSheet select:not(:disabled)');
    for(const v of controls)v.disabled=true;
    let p;
    try{
        p=await api('prompt_preview',{revision:c.revision,edit:c.edit,...request});
        if(!templateLive(c)||serial!==c.serial){
            if(p?.token)api('prompt_drop',{token:p.token}).catch(()=>{});
            return null;
        }
        if(!p||typeof p.token!=='string'||!/^[0-9a-f]{32}$/.test(p.token)||p.revision!==c.revision||p.edit!==c.edit||
            p.kind!==request.kind||!Number.isSafeInteger(p.remaining)||p.remaining>90000||
            p.remaining<=performance.now()-started||!validate(p.review))throw Error('预览结果与当前选择不一致，请重新核对');
        c.token=p.token;c.until=started+p.remaining;
        c.timer=setTimeout(()=>{
            if(templateSheet!==c||c.token!==p.token||c.writing)return;
            reviseTemplate(c);notify('预览已到期，请重新核对');
        },Math.max(0,c.until-performance.now()));
        return p;
    }catch(e){
        if(p?.token)api('prompt_drop',{token:p.token}).catch(()=>{});
        if(templateLive(c)&&serial===c.serial)throw e;
        return null;
    }finally{
        if(c.serial===serial)c.busy=false;
        for(const v of controls)if(v.isConnected)v.disabled=false;
    }
}
async function reviewPromptDraft(c){
    const request=promptDraftRequest(c);
    const proof=await templateProof(c,request,review=>checkDraftProof(c,request,review));
    if(!proof||!templateLive(c))return;
    const r=proof.review;
    const who=r.fields.map(k=>templateKeys[k]+' · '+templateOrigins[r.origins[k]]).join('　');
    const replace=r.mode!=='append';
    const scope=replace?(r.mode==='replace'?'选区 '+r.span.start+' – '+r.span.end:'全文'):'原文保留在前面';
    const body='<h3>'+templatePlace[r.mode]+' · 第 '+(c.index+1)+' 项</h3><div><bdi>'+markedText(c.item.name)+'</bdi></div>'+
        (who?'<p class="small">'+h(who)+'</p>':'')+
        (replace?'<small>原文 · '+h(scope)+'</small>'+literalPrompt(r.previous):'<small>'+h(scope)+'</small>')+
        '<small>将写入的文字 · '+[...r.body].length+' 字</small>'+literalPrompt(r.body)+
        '<p class="small">仅写入轻遥草稿，可立即撤回。不会执行命令、启动助手或发送文字。</p>';
    showTemplateProof(c,proof,request,body,templatePlace[r.mode],replace);
}
async function reviewLibrary(c,kind){
    const change=editProposal(c,kind);
    const proof=await templateProof(c,{kind:'library',change},review=>validEdit(c,change,review));
    if(!proof||!templateLive(c))return;
    const r=proof.review,w=r.workflow;
    const item=v=>'<b><bdi>'+markedText(v.name)+'</bdi></b>'+literalPrompt(v.text);
    let content='<h3>'+templateEdits[kind]+'</h3>';
    if(w){
        content+='<p>使用第 '+(c.index+1)+' 项「'+markedText(c.item.name)+'」替换 W12 的自定义整理要求。之后修改模板不会改变这份副本。</p>'+
            (w.active?'<p class="alert">W12 是当前默认流程，会影响之后的整理。</p>':
            activeFlow()==='W12'?'<p class="alert">本页正在使用 W12。下次整理请核对新的要求。</p>':'')+
            '<small>原有自定义要求</small>'+literalPrompt(w.before||'（空）')+'<small>新的自定义要求</small>'+literalPrompt(w.after)+
            '<small>实际使用 W12 时的完整整理要求</small>'+literalPrompt(w.instruction)+
            '<p>保存不调用模型，也不改变默认流程。实际整理时要求会发给你确认的服务，请勿包含密钥或私密内容。</p>';
    }else{
        if(change.original)content+='<small>原第 '+(c.index+1)+' 项</small>'+item(change.original);
        if(change.item)content+='<small>'+(kind==='update'?'改为':'新增到第 '+r.after+' 项')+'</small>'+item(change.item);
        if(kind==='remove')content+='<p>移除后保留其他模板及已经复制到 W12 的要求。</p>';
        if(kind==='first')content+='<p>将此项移到第一位，其他提示词相对顺序不变。</p>';
        content+='<small>提示词 '+r.before+' → '+r.after+' 项 · 不改草稿和工作流，不触发助手。</small>';
    }
    showTemplateProof(c,proof,{kind:'library',change},content,w?'更新 W12':kind==='remove'?'移除这条':'保存变化',!!w||kind==='remove');
}
function showTemplateProof(c,proof,request,body,action,risk){
    c.previousStep=c.step;c.preview={proof,request,risk};c.step='review';
    templateDialog('核对提示词','<div class="stack" id="templateProof">'+body+'</div>'+
        (risk?peerGrant('templateChecked','已核对原内容、位置和这次变化'):'')+
        btn('promptRevise','返回调整','left','quiet chip'),action,()=>applyTemplate(c),risk);
    c.shown=$('#templateProof').innerHTML;
    if(risk)restoreCheckbox('templateChecked');
}
function reviseTemplate(c){
    const old=c.previousStep;
    retireTemplate(c);c.preview=null;
    if(old==='edit')templateEditor(c,c.kind,c.form);
    else useTemplate(c);
}
function matchesLibraryResult(before,after,change){
    if(!after)return false;
    const next=[...before.prompts];
    let custom=before.custom_prompt;
    if(change.kind==='create'||change.kind==='duplicate')next.push(change.item);
    else if(change.kind==='remove')next.splice(change.index,1);
    else if(change.kind==='update')next[change.index]=change.item;
    else if(change.kind==='first')next.unshift(...next.splice(change.index,1));
    else if(change.kind==='workflow')custom=change.original.text;
    else return false;
    const without=p=>({...p,prompts:[],custom_prompt:''});
    return after.custom_prompt===custom&&objectSame(without(before),without(after))&&next.length===after.prompts?.length&&
        next.every((item,n)=>sameTemplate(item,after.prompts[n]));
}
function matchesPromptDraft(before,request,proof,result){
    const normalize=v=>v.replace(/\r\n?/g,'\n');
    const actual=normalize(before),text=normalize(proof.review.body),span=request.span;
    const expected=request.mode==='append'?(actual?actual+'\n':'')+text:
        actual.slice(0,span.start)+text+actual.slice(span.end);
    return result.undo===true&&typeof result.text==='string'&&normalize(result.text)===expected&&
        result.edit===String(BigInt(proof.edit)+1n)&&
        (request.mode!=='replace'||result.restoredSelection?.start===span.start&&
            result.restoredSelection.end===span.start+text.length&&result.restoredSelection.edit===result.edit);
}
function mergeLibrary(next,op){
    if(!op.change||!next?.preferences||next.private||next.locked||state.locked||state.private||
        state.revision!==op.revision||next.revision!==op.revision+1||
        !matchesLibraryResult(state.preferences,next.preferences,op.change))return false;
    // Synchronize only verified configuration. The user may have typed a
    // new draft while the settings acknowledgement was in flight.
    if(pageFlow?.view===activeView&&pageFlow.rev===state.revision&&page==='voice')
        pageFlow={...pageFlow,rev:next.revision};
    state.preferences=next.preferences;state.revision=next.revision;
    state.recognizerPoint=next.recognizerPoint;state.asrStatus=next.asrStatus;refreshCycle++;
    if(page==='agents'&&$('#promptPanel'))$('#promptPanel').outerHTML=promptPanel();
    if(page==='voice')paintWorkflow();
    return true;
}
async function syncTemplate(){
    const op=templateSync;
    if(!op||!op.finished||op.reading||dom.dialog.open||!templatePage())return;
    const superseded=()=>state.revision!==op.revision||!op.change&&(state.edit!==op.edit||userEdit!==op.user);
    if(superseded()){templateSync=null;return;}
    const ctx=contextVersion,view=activeView;
    op.reading=true;
    const latest=await api('snapshot').catch(()=>null);
    op.reading=false;
    if(op!==templateSync||ctx!==contextVersion)return;
    if(protectHistory(latest)){templateSync=null;return;}
    if(view!==activeView||dom.dialog.open||!templatePage())return;
    if(!latest){notify('请重新打开提示词库核对上次操作。不会自动重试。',true);return;}
    templateSync=null;
    if(superseded())return;
    if(op.change){
        if(!mergeLibrary(latest,op)&&state.revision!==latest.revision){
            notify('其他设置也已更新，请保留当前内容，回主页重新检查。',true);return;
        }
    }else if(latest.revision===op.revision&&BigInt(latest.edit)>BigInt(op.edit)){
        userEdit++;rememberedRange=latest.restoredSelection;
        state=latest;render();
    }
    notify(op.saved?'提示词已保存，首次回读未确认。请核对当前设置。':'已重新读取本机内容，请核对上次操作。没有再次提交。',true);
}
function shelterTemplate(c,op){
    if(c.step==='edit'&&$('#promptTitle'))c.form=templateInput(c);
    retireTemplate(c);c.step='paused';c.busy=false;c.preview=null;
    c.unsettled=op;
    templateDialog(op?'正在核对保存结果':'模板编辑已暂停',
        '<div class="stack" id="promptPaused"><p>未保存的模板暂存在本页。关闭会放弃本次编辑。</p>'+
        (op?'<p class="small">确认未写入后可恢复编辑。不会自动重交。</p>':'')+
        btn('promptResume',op?'核对并继续':'继续编辑','edit','primary')+'</div>');
}
async function recoverTemplateEditor(c,op,message){
    if(!op.change||c.previousStep!=='edit'||templateSheet!==c||!c.form)return false;
    op.message=message;
    if(c.step==='paused'&&c.unsettled===op)return true;
    if(op.saved)return false;
    const snapshot=await api('snapshot').catch(()=>null);
    if(templateSync!==op||templateSheet!==c||protectHistory(snapshot))return false;
    if(c.step==='paused'&&c.unsettled===op)return true;
    if(!templateLive(c))return false;
    if(!snapshot){shelterTemplate(c,op);return true;}
    if(snapshot.revision!==op.revision||snapshot.edit!==op.edit||!objectSame(snapshot.preferences,state.preferences))return false;
    // Only a current readback confirming that nothing was written can
    // return to editing. Neither the submitted action nor its proof survives.
    templateSync=null;c.writing=false;c.preview=null;
    templateEditor(c,c.kind,c.form);
    $('#modalError').textContent=message||'没有检测到保存结果。已保留输入，请核实后再决定。';
    return true;
}
async function applyTemplate(c){
    if(!templateLive(c)||!c.token||c.step!=='review'||c.writing||templateSync||performance.now()>=c.until||
       c.shown!==$('#templateProof')?.innerHTML)throw Error('选择已变化，请重新预览');
    const {request,proof,risk}=c.preview;
    if(risk&&!$('#templateChecked')?.checked)throw Error('请先核对原内容与变化');
    const write=proof.kind==='draft',before=state.draft;
    if(write?!checkDraftProof(c,request,proof.review):!validEdit(c,request.change,proof.review))
        throw Error('模板、草稿或实际选区已变化，请重新核对');
    c.writing=true;clearTimeout(c.timer);
    for(const control of $$('#promptSheet input,#promptSheet button'))control.disabled=true;
    const op={edit:c.edit,revision:c.revision,user:c.user,finished:false,change:request.change};
    templateSync=op;
    try{
        const result=await api(write?'prompt_apply':'prompt_save',{token:c.token,edit:c.edit,revision:c.revision,
            confirmed:true,review:proof.review,...(request.span?{span:request.span}:{})});
        op.saved=result?.committed===true;
        if(!templateLive(c)||result?.promptReceipt!==c.token||templateSync!==op)throw Error();
        if(write){
            if(!matchesPromptDraft(before,request,proof,result))throw Error();
            templateSync=null;dismiss();
            userEdit++;state.draft=result.text;state.edit=result.edit;state.undo=true;
            state.restoredSelection=result.restoredSelection;rememberedRange=result.restoredSelection;
            voiceEvent(result.state);
            if(page!=='voice')go('voice');else render();
            notify('已写入本机草稿，可撤回。没有执行或发送。');
        }else{
            if(result.edit!==c.edit||!mergeLibrary(result,op))throw Error();
            templateSync=null;dismiss();
            notify(request.change.kind==='workflow'?'已更新 W12 整理要求，默认流程不变。':'提示词库已更新');
        }
    }catch(error){
        op.finished=true;
        if(await recoverTemplateEditor(c,op,error.message))return;
        if(templateSheet===c)dismiss();
        if(templateSync===op)await syncTemplate();
    }
}
function pauseTemplate(){
    const c=templateSheet;
    if(!c)return;
    if(c.step==='paused'&&!state.private&&!state.locked)return;
    const editing=c.step==='edit'||c.step==='review'&&c.previousStep==='edit';
    if(!editing||state.private||state.locked){dismiss();return;}
    shelterTemplate(c,c.writing?templateSync:null);
}
async function resumeTemplate(c){
    if(!templatePage()||c?.step!=='paused'||c.view!==activeView||!$('#promptPaused')||c.resuming)return;
    const op=c.unsettled;
    if(op&&!op.finished)throw Error('正在等待上次保存结果，请稍后核对');
    const ctx=contextVersion;
    c.resuming=true;
    const fresh=await api('snapshot').catch(()=>null);
    c.resuming=false;
    if(ctx!==contextVersion||templateSheet!==c||c.step!=='paused'||!templatePage()||c.view!==activeView)return;
    if(!fresh)throw Error('还没能读取本机状态，未保存的文字仍在。请稍后核对。');
    if(protectHistory(fresh))return;
    if(op&&op===templateSync&&mergeLibrary(fresh,op)){
        templateSync=null;dismiss();notify('已经核实上次保存，无需再次操作。');return;
    }
    if(fresh.revision!==c.revision||fresh.edit!==c.edit||c.user!==userEdit||
       !objectSame(fresh.preferences,state.preferences)||op&&(op!==templateSync||op.saved)){
        throw Error('当前版本与编辑时不同。请先核对其他修改，不能覆盖保存。');
    }
    if(op)templateSync=null;
    c.ctx=ctx;c.writing=false;c.unsettled=null;templateEditor(c,c.kind,c.form);
    if(op)$('#modalError').textContent=op.message||'上次修改未写入，已恢复输入。';
}
function fromWorkflow(b){
    const f=flowLibrary;
    if(!b.isConnected||!workflowValid(f)||!f.sample?.requirement||f.id!==b.dataset.source||f.sample.id!==f.id)return;
    const seed={name:workflowOptions[f.id],text:f.sample.requirement};
    forgetFlowSheet();dismiss();templateEditor(templateStart(),'create',seed);
}
function templateActions(){
    const run=(b,fn)=>{
        const c=templateSheet;
        if(templateLive(c)&&b.isConnected&&!b.disabled&&!c.busy&&!c.writing)return fn(c);
    };
    const pageBy=(b,n)=>run(b,c=>{
        c.offset+=n;libraryList(c);$('#libraryItems button')?.focus();
    });
    return {
        promptLibrary:async()=>{if(templateSync){await syncTemplate();return;}templateLibrary(templateStart());},
        promptNew:b=>{
            if(!b.isConnected||b.disabled)return;
            if(templateSheet)return run(b,c=>templateEditor(c,'create',{name:'',text:''}));
            templateEditor(templateStart(),'create');
        },
        promptUse:b=>{
            if(!b.isConnected||b.disabled)return;
            if(templateSheet)return run(b,c=>prepareTemplateItem(c,b));
            const c=templateStart();
            try{prepareTemplateItem(c,b);}finally{if(c&&templateSheet===c&&!dom.dialog.open)closeTemplate();}
        },
        promptFromFlow:fromWorkflow,promptResume:b=>{if(b.isConnected)return resumeTemplate(templateSheet);},
        promptNext:b=>pageBy(b,6),promptPrev:b=>pageBy(b,-6),promptReturn:b=>run(b,templateLibrary),
        promptSample:b=>run(b,inspectTemplate),promptFill:b=>run(b,c=>fillTemplate(c,b.dataset.slot)),
        promptRevise:b=>run(b,reviseTemplate),promptEdit:b=>run(b,c=>templateEditor(c,'update')),
        promptClone:b=>run(b,c=>templateEditor(c,'duplicate',{name:c.item.name+' · 副本',text:c.item.text})),
        promptRemove:b=>run(b,c=>reviewLibrary(c,'remove')),
        promptFirst:b=>run(b,c=>reviewLibrary(c,'first')),
        promptWorkflow:b=>run(b,c=>reviewLibrary(c,'workflow')),
        promptInsert:b=>run(b,c=>{
            const key=b.dataset.slot,box=$('#promptText');
            if(c.step!=='edit'||!box||!Object.hasOwn(templateKeys,key))return;
            box.setRangeText('{{'+key+'}}',box.selectionStart,box.selectionEnd,'end');
            box.dispatchEvent(new Event('input',{bubbles:true}));box.focus();
        })
    };
}
window.addEventListener('blur',pauseTemplate);
window.addEventListener('focus',syncTemplate);
document.addEventListener('visibilitychange',()=>{if(document.hidden)pauseTemplate();else syncTemplate();});
