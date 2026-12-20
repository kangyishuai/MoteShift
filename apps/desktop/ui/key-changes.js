// Unsaved key choices live only in this editor window. The foreground
// dispatcher always resolves saved bindings, never this in-memory map.
const keyChanges=new Map();
let keyChangeVersion=0;
const timingKey='timing';
const timingLabels={double:'双击间隔',hold:'长按阈值'};
function changeKey(scope=keyScope,key=chosen){return scope+':'+key;}
function changedName(record){
    return record.id===timingKey?'按压时长':(scopes()[record.scope]||'原范围')+' · '+positionNames[record.key];
}
function savedChoice(record,id){
    const p=state.preferences;
    if(record.id===timingKey)return String(p[id+'_ms']);
    const saved=explicitKey(p.bindings,record.scope,record.key,id);
    return Object.hasOwn(scenes,saved)?saved:'inherit';
}
function changeValue(timing,value){
    return timing?(value?value+' 毫秒':'未填写'):value==='inherit'?'继承':scenes[value];
}
function currentChange(r){
    if(!state||state.locked||state.private||r.view!==state.editorView)return false;
    if(r.id===timingKey)return true;
    if(r.key==='power'||!Object.hasOwn(scopes(),r.scope))return false;
    return !r.scope.startsWith('app-')||!!r.owner&&r.scope===appScope()&&r.owner===keySource?.activation;
}
function discardKeyEdits(){
    if(keyChanges.size){keyChanges.clear();keyChangeVersion++;}
}
function trimKeyChanges(){
    for(const [k,r] of keyChanges){
        if(!currentChange(r)){keyChanges.delete(k);keyChangeVersion++;continue;}
        for(const [id,field] of Object.entries(r.fields)){
            if(savedChoice(r,id)===field.value){delete r.fields[id];keyChangeVersion++;}
        }
        if(!Object.keys(r.fields).length)keyChanges.delete(k);
    }
}
function keyConflict(r){
    return r&&Object.entries(r.fields).some(([id,item])=>item.before!==savedChoice(r,id)&&item.value!==savedChoice(r,id));
}
function choiceValue(field){
    // Compare valid millisecond inputs by integer. An empty or incomplete
    // value must stay editable and must never silently turn into zero.
    return field.type==='number'&&field.validity.valid&&Number.isInteger(field.valueAsNumber)?
        String(field.valueAsNumber):field.value;
}
function rememberKeyChoice(field){
    const timing=Object.hasOwn(timingLabels,field.id),kind=timing?field.id:field.id.slice(5);
    if(!timing&&(!field.id.startsWith('bind-')||!Object.hasOwn(gestures,kind)))return;
    if(page!=='remote'||savingKeyForm||state.locked||state.private||!field.isConnected||field.disabled||
        !field.closest('.remote-detail')||!timing&&(chosen==='power'||$('#keyScope')?.value!==keyScope||
            $('#keyScope').dataset.keyChoice!==chosen||field.value!=='inherit'&&!Object.hasOwn(scenes,field.value)))return;
    trimKeyChanges();
    const id=timing?timingKey:changeKey();
    const item=keyChanges.get(id)||{id,view:state.editorView,scope:timing?null:keyScope,key:timing?null:chosen,
        owner:!timing&&keyScope.startsWith('app-')?keySource?.activation:null,fields:{}};
    if(!currentChange(item))return;
    const saved=savedChoice(item,kind),value=choiceValue(field);
    if(value===saved)delete item.fields[kind];
    else item.fields[kind]={before:item.fields[kind]?.before??saved,value};
    if(Object.keys(item.fields).length)keyChanges.set(id,item);else keyChanges.delete(id);
    keyChangeVersion++;paintKeyChanges();
}
function refreshRemoteRevision(){
    if(page!=='remote'||state.private||state.locked)return;
    const focused=document.activeElement;
    const id=focused?.closest('.remote-detail')?focused.id:'';
    render();
    if(id&&!dom.dialog.open&&!savingKeyForm){
        const input=document.getElementById(id);
        if(input?.closest('.remote-detail'))input.focus({preventScroll:true});
    }
}
function keyControlId(r,kind){return r.id===timingKey?kind:'bind-'+kind;}
function paintKeyChanges(restore=false){
    const box=$('#keyChanges');
    if(!box||page!=='remote')return;
    trimKeyChanges();
    for(const id of [changeKey(),timingKey]){
        const r=keyChanges.get(id);
        for(const kind of Object.keys(id===timingKey?timingLabels:gestures)){
            const field=$('#'+(id===timingKey?kind:'bind-'+kind));
            if(!field)continue;
            const item=r?.fields[kind];
            if(restore&&item)field.value=item.value;
            field.closest('label')?.classList.toggle('key-dirty',!!item);
        }
    }
    box.hidden=!keyChanges.size;
    if(!keyChanges.size){box.replaceChildren();return;}
    const here=keyChanges.get(changeKey()),times=keyChanges.get(timingKey);
    const n=keyChanges.size-(times?1:0);
    const labels=[n?(n+' 组键位'):'',times?'按压时长':''].filter(Boolean);
    box.innerHTML='<div class="spread"><b>'+h(labels.join('、'))+'未保存</b>'+btn('reviewKeysPending','查看修改','edit','chip')+'</div>'+
        '<p class="small">'+(keyConflict(here)||keyConflict(times)?'已保存值发生过变化，保存前需重新核对。':
        '仅在本次窗口内保留。实际按键仍用已保存设置。')+'</p>';
}
function pendingBindingPreview(original){
    trimKeyChanges();
    let next=original;
    const positions=[];
    for(const r of keyChanges.values()){
        if(r.id===timingKey||r.scope!==keyScope||r.key===chosen)continue;
        if(next===state.preferences.bindings)next={...next};
        positions.push(r.key);
        for(const [g,field] of Object.entries(r.fields)){
            if(g==='tap')delete next[r.id];
            if(field.value==='inherit')delete next[r.id+':'+g];
            else next[r.id+':'+g]=field.value;
        }
    }
    if(original!==state.preferences.bindings)positions.unshift(chosen);
    return {next,positions};
}
function keyChangeRows(r){
    const timing=r.id===timingKey;
    return Object.entries(r.fields).map(([id,change])=>{
        const current=savedChoice(r,id),was=change.before;
        const line=current!==was?'（原来 '+changeValue(timing,was)+'）':'';
        return '<p class="small">'+h((timing?timingLabels:gestures)[id])+' · '+h(changeValue(timing,current)+line)+
            ' → <b>'+h(changeValue(timing,change.value))+'</b></p>';
    }).join('');
}
function keyReviewCurrent(){
    const ctx=contextVersion,rev=state.revision,epoch=activeView,source=keySource?.activation,n=keyChangeVersion;
    return ()=>ctx===contextVersion&&rev===state.revision&&epoch===activeView&&n===keyChangeVersion&&
        source===keySource?.activation&&page==='remote'&&!savingKeyForm&&!state.locked&&!state.private&&
        document.hasFocus()&&!document.hidden&&dom.dialog.open;
}
function reviewKeyChanges(){
    trimKeyChanges();
    if(!keyChanges.size||savingKeyForm||state.private||state.locked||page!=='remote')return;
    const current=keyReviewCurrent(),items=[...keyChanges.values()];
    const cards=items.map((r,i)=>'<section class="panel inset"><div class="spread"><b>'+h(changedName(r))+'</b>'+
        (keyConflict(r)?badge('已保存值变过','warn'):'')+'</div>'+keyChangeRows(r)+
        '<div class="actions end"><button type="button" class="chip danger" data-undo-edit="'+i+'">放弃这项</button>'+
        '<button type="button" class="chip" data-continue-edit="'+i+'">继续编辑</button></div></section>').join('');
    confirmDialog('未保存的键位与时长','<div id="keyEditSheet" class="stack"><p class="small">左边是已保存值，右边是这次选择。每次只保存当前键位或时长。关闭窗口、锁定或切换隐私会清除未保存的修改。来源应用更换或失焦时会清除该应用的临时选择。</p>'+
        cards+'</div>',null,null);
    const sheet=$('#keyEditSheet');
    sheet.addEventListener('click',e=>{
        const button=e.target.closest('button');
        if(!button||!sheet.isConnected)return;
        const discard=button.hasAttribute('data-undo-edit');
        const item=items[Number(discard?button.dataset.undoEdit:button.dataset.continueEdit)];
        if(!current()||!item||!currentChange(item)||keyChanges.get(item.id)!==item){
            dismiss();notify('设置已变化，请重新查看。',true);return;
        }
        if(discard){
            confirmDialog('放弃这项修改','<div id="keyEditSheet"><h3>'+h(changedName(item))+'</h3>'+keyChangeRows(item)+
                '<p>只放弃这项未保存的选择，保留其他修改。</p></div>','放弃修改',()=>{
                    if(!current()||!currentChange(item)||keyChanges.get(item.id)!==item)throw Error('修改内容已经变化，请重新核对');
                    keyChanges.delete(item.id);keyChangeVersion++;render();notify('已恢复这项的已保存值。');
                },true);
            return;
        }
        dismiss();lastFocus=null;
        if(item.id!==timingKey){keyScope=item.scope;chosen=item.key;}
        render();
        const field=$('#'+keyControlId(item,Object.keys(item.fields)[0]));
        if(field){field.focus({preventScroll:true});field.scrollIntoView({block:'center'});lastFocus=field;}
    });
}
function submitKeyChange(kind,save){
    trimKeyChanges();
    const id=kind==='timing'?timingKey:changeKey();
    const r=keyChanges.get(id);
    if(!keyConflict(r))return save();
    const current=keyReviewCurrent(),scope=keyScope,choice=chosen;
    confirmDialog('重新核对已变化的设置','<section id="keyEditSheet"><h3>'+h(changedName(r))+'</h3>'+
        keyChangeRows(r)+'<p>确认后只把本项中的值改为右边的选择。</p></section>','确认保存',()=>{
            if(!current()||scope!==keyScope||chosen!==choice||!currentChange(r)||keyChanges.get(id)!==r||
                !Object.entries(r.fields).every(([g,v])=>{
                    const field=$('#'+keyControlId(r,g));
                    return field&&choiceValue(field)===v.value;
                }))
                throw Error('页面或选择已变化，请重新核对');
            return save();
        });
}
