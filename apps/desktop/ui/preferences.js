// Settings can outlive the sheet that submitted them. Never restore a
// workspace from a preference reply, or publish a prior editor revision.
let savingPrefs=null,savingResidence=null,settingsRender=0,settingsRevision=null;
function clearingPreferences(){
    return !!savingPrefs?.clearing&&prefCurrent(savingPrefs);
}
function prefStamp(){
    return {editorView:state.editorView,revision:state.revision,life:draftLife,private:!!state.private,
        enforced:!!state.enforced,edit:state.edit,user:userEdit,context:contextVersion,view:activeView,page,tab};
}
function prefCurrent(s,revision=s.revision){
    return state&&!locking&&!state.locked&&s.editorView===state.editorView&&s.life===draftLife&&
        s.private===!!state.private&&s.enforced===!!state.enforced&&state.revision===revision;
}
function prefDraftCurrent(s){
    return s.edit===state.edit&&s.user===userEdit&&!queuedDraft&&!reconciliation&&!inputSync&&!privateDraftCheck;
}
function samePrefPage(s){
    return s.context===contextVersion&&s.view===activeView&&s.page===page&&(page!=='settings'||tab===s.tab);
}
// Preserve just the visible, unsaved controls across a local redraw. Never
// inspect credential fields, another tab or controls in a dialog.
function settingsEdits(p){
    if(page!=='settings'||state.locked||state.private)return null;
    const defaults=tab==='general'?{theme:p.theme,scale:String(p.scale),mic:p.microphone,motion:p.reduce_motion}:
        tab==='service'?{customPrompt:p.custom_prompt}:tab==='privacy'?{retention:String(p.history_minutes),privateApps:p.private_apps.join('\n')}:{};
    const fields=[];
    for(const [id,saved] of Object.entries(defaults)){
        const e=$('#page #'+id);
        if(!e)continue;
        const value=e.type==='checkbox'?e.checked:e.value;
        if(value!==saved)fields.push({id,value,focus:e===document.activeElement,start:e.selectionStart,end:e.selectionEnd});
    }
    return fields.length?{fields,view:state.editorView,tab}:null;
}
function restoreSettingsEdits(old){
    if(!old||page!=='settings'||tab!==old.tab||state.locked||state.private||old.view!==state.editorView)return;
    for(const f of old.fields){
        const e=$('#page #'+f.id);
        if(!e)continue;
        if(e.type==='checkbox')e.checked=f.value;
        else e.value=f.value;
        if(f.focus&&!dom.dialog.open){
            e.focus({preventScroll:true});
            if(f.start!=null)e.setSelectionRange(f.start,f.end);
        }
    }
}
function residenceReceipt(s,data){
    return prefCurrent(s)&&!s.private&&data&&data.editorView===s.editorView&&data.revision===s.revision&&
        typeof data.nextLight==='boolean'&&!data.private&&!data.locked;
}
function showResidence(s,value){
    state.nextLight=value;
    // A general preference edit can be in progress behind this dialog.
    const box=$('#residentSetting');
    if(box&&page==='settings'&&tab==='general'&&prefCurrent(s))box.outerHTML=residentSetting();
}
async function storeResidence(s,before){
    if(savingResidence||!prefCurrent(s)||s.private||!samePrefPage(s)||state.nextLight!==before)
        throw Error('启动方式或当前窗口已经改变，请重新核对');
    const read={editorView:s.editorView,revision:s.revision};
    savingResidence=s;++refreshCycle;
    try{
        let data=await api('resident_save',{...read,confirmed:true,before,enabled:!before}).catch(()=>null);
        if(!prefCurrent(s))return;
        const direct=residenceReceipt(s,data)&&data.nextLight===!before;
        if(!direct)data=await api('resident_status',read).catch(()=>null);
        if(!prefCurrent(s))return;
        ++refreshCycle;
        if(!residenceReceipt(s,data)){
            if(samePrefPage(s))notify('未能核对启动方式。请稍后重新检查，不会自动再写。',true);
            return;
        }
        showResidence(s,data.nextLight);
        if(samePrefPage(s))notify(direct?'已保存，下次启动生效':data.nextLight===before?
            '已核对，启动方式没有变化。':'已读回启动方式，与本次选择一致。');
    }finally{if(savingResidence===s)savingResidence=null;}
}
function chooseResidence(){
    if(savingResidence||state.private||state.locked||typeof state.nextLight!=='boolean')throw Error('请稍后重新核对启动方式');
    const s=prefStamp(),before=state.nextLight;
    confirmDialog(!before?'下次开启轻量常驻':'下次恢复普通常驻',
      '<p>'+(!before?'空白工作区关闭后只保留菜单栏或托盘。未处理的草稿、录音片段、快捷键或操作仍会让工作区留在内存。':'关窗后保留工作区进程 3 秒，方便马上返回。仍然空闲时会释放进程，保留菜单栏或托盘。草稿、录音片段和已启用的快捷键会保留。')+'</p>'+
      '<p class="small">只修改这台电脑上的启动方式。完全退出并重新打开后才生效，不更改开机登录项。</p>','保存启动方式',()=>storeResidence(s,before));
}
// Compare the JSON sent to the host. Object order is immaterial (including
// keys named __proto__ or constructor). Array order and primitive types matter.
function equalPreferenceData(left,right){
    if(left===right)return true;
    if(!left||!right||typeof left!=='object'||typeof right!=='object')return false;
    if(Array.isArray(left)!==Array.isArray(right))return false;
    if(Array.isArray(left))return left.length===right.length&&left.every((v,i)=>equalPreferenceData(v,right[i]));
    const keys=Object.keys(left);
    return keys.length===Object.keys(right).length&&keys.every(k=>
        Object.hasOwn(right,k)&&equalPreferenceData(left[k],right[k]));
}
function matchesPreferences(sent,received){
    if(!Array.isArray(sent?.services)||!Array.isArray(received?.services))return false;
    // Storage keeps streaming profiles separately, appending them on read.
    // Preserve order within each group, and every other array's exact order.
    const services=[...sent.services.filter(s=>s?.kind!=='stream'),...sent.services.filter(s=>s?.kind==='stream')];
    return equalPreferenceData({...sent,services},received);
}
function prefResult(s,data,sent){
    return data&&data.editorView===s.editorView&&data.locked===false&&
        typeof data.private==='boolean'&&typeof data.enforced==='boolean'&&
        Number.isSafeInteger(data.revision)&&data.revision===s.revision+1&&
        numberStamp(data.edit)!=null&&matchesPreferences(sent,data.preferences);
}
function applyPreferenceReceipt(s,data,clearing,sent){
    if(!prefCurrent(s)||!prefResult(s,data,sent))return false;
    if(clearing){
        if(!prefDraftCurrent(s)||data.draft!==''||data.wipe!==data.edit||numberStamp(data.edit)<=numberStamp(s.edit))
            return false;
        leaveLayer();keySource=null;keyScope='global';lastBindings=null;
        forgetDraftRecovery();contextVersion++;userEdit++;voiceStatus={phase:'idle'};hideBattery();clearTasks();peerClear();
        state.draft='';state.undo=false;state.restoredSelection=null;rememberedRange=null;
        state.edit=data.edit;state.wipe=data.wipe;
        state.private=data.private;state.enforced=data.enforced;
    }else{
        if(!!data.private!==s.private||!!data.enforced!==s.enforced)return false;
        if(prefDraftCurrent(s)&&data.edit===s.edit&&data.undo===false)state.undo=false;
    }
    state.preferences=data.preferences;state.recognizerPoint=data.recognizerPoint;
    state.asrStatus=data.asrStatus;state.revision=data.revision;
    if(page==='home')refreshHomeHints();
    return true;
}
async function save(prefs,clearSession=false){
    if(savingPrefs||state.locked||locking)throw Error('请等待上次设置确认后再保存');
    const s=prefStamp(),clearing=clearSession||s.private;
    if(clearing&&!prefDraftCurrent(s))throw Error('请先核对当前草稿');
    if(s.private&&!clearSession&&state.draft){
        confirmDialog('保存前清空私密草稿','<p>本次设置会清空还在编辑的私密文字，清空后不能撤回。</p>',
            '清空并保存',()=>{
                if(!prefCurrent(s)||!samePrefPage(s)||!prefDraftCurrent(s))throw Error('草稿或设置已变化，请重新核对');
                return save(prefs,true);
            },true);
        return;
    }
    // Retain a stable copy of the submitted wire values, not the live form.
    const sent=JSON.parse(JSON.stringify(prefs)),previous=state.preferences,form=settingsRender;
    // A rebuilt form may still display the previous preferences. Only
    // differences from that form's own baseline are subsequent edits.
    const editsAfterSave=()=>s.private||s.enforced||state.private||state.enforced?null:
        settingsEdits(form!==settingsRender&&settingsRevision===s.revision?previous:sent);
    s.clearing=clearing;savingPrefs=s;++refreshCycle;
    try{
        endInventory();
        if(livePrompt||liveOwner)leaveLive();
        let issue;
        const request={revision:s.revision,editorView:s.editorView,edit:s.edit,preferences:sent,
            clear_session:clearSession,sourceActivation:keySource?.activation};
        let data=await api('save',request).catch(e=>{issue=e;return null;});
        if(!prefCurrent(s))return;
        const readback=!prefResult(s,data,sent);
        if(readback)data=(await native('snapshot').catch(()=>null))?.data;
        if(!prefCurrent(s))return false;
        ++refreshCycle;
        // An explicit refusal is never overridden by a coincidentally
        // matching snapshot. A lost reply warrants one read, never a write.
        const refused=issue instanceof BridgeFailure&&issue.kind==='refused';
        if(refused||!applyPreferenceReceipt(s,data,clearing,sent)){
            if(data&&!data.locked&&data.editorView===s.editorView&&data.revision===s.revision&&
                data.edit===s.edit&&!!data.private===s.private){
                if(samePrefPage(s))throw issue||Error('未更改本机设置，请核对后再操作');
                return;
            }
            if(clearing||data?.private||data?.locked){
                cover();void refresh().catch(()=>notify('请重新打开工作区核对隐私状态。',true));
            }
            notify(refused?'保存未获确认，请重新检查。不会重复保存。':
                '设置与本次提交不一致或未收到结果，请重新检查。不会重复保存。',true);
            return false;
        }
        const revision=data.revision;
        if(clearing){
            const fields=editsAfterSave();
            if(page!=='settings')go(page);
            else{render();restoreSettingsEdits(fields);}
            notify(readback?'已读回隐私设置，请核对当前选项。':'已保存并清空本次临时内容。');return;
        }
        appearance();
        // Bring rebuilt controls up to date before the secondary read.
        // Losing focus while voice_state is pending must not leave old
        // defaults ready to overwrite a setting that just took effect.
        if(page==='settings'&&form!==settingsRender&&settingsRevision===s.revision){
            const fields=editsAfterSave();
            render();restoreSettingsEdits(fields);
        }
        if(!samePrefPage(s)){
            refreshRemoteRevision();
            return false;
        }
        if(page==='voice'&&!prefDraftCurrent(s))return false;
        if(!state.private&&['voice','settings'].includes(page)){
            const v=await api('voice_state').catch(()=>null);
            if(!prefCurrent(s,revision)||!samePrefPage(s)||page==='voice'&&!prefDraftCurrent(s))return false;
            if(v)voiceEvent(v);
        }
        if(!prefCurrent(s,revision)||!samePrefPage(s))return false;
        if(page==='voice'&&!prefDraftCurrent(s))return false;
        const fields=editsAfterSave();
        render();restoreSettingsEdits(fields);
        notify(readback?'已读回与本次选择一致的设置，未重复保存。':fields?'已保存，页面上另有改动尚未保存。':'设置已保存');
        // A matching snapshot establishes current values, not authorship.
        return !readback;
    }finally{
        if(savingPrefs===s){
            savingPrefs=null;
            if($('#waitingPrivacy')&&!state.locked)go(page);
        }
    }
}
const update=data=>save({...state.preferences,...data});

// Entering or leaving privacy mode deliberately resets the entire workspace.
// Until the host answers, never expose content from the previous mode.
let privacySwitch=null;
function choosePrivacy(){
    const s=prefStamp();
    confirmDialog(s.private?'退出隐私模式':'打开隐私模式',
        '<p>切换模式会立即清空当前草稿，并取消正在进行的收音和识别。已交付的内容不能召回。</p>',
        '清空并切换',async()=>{
            if(privacySwitch||!samePrefPage(s)||!prefCurrent(s)||s.edit!==state.edit||s.user!==userEdit)
                throw Error('当前草稿或工作区已经改变，请重新核对');
            ++refreshCycle;
            privacySwitch=s;cover();keyScope='global';userEdit++;
            const life=draftLife;
            let data=await api('private',{enabled:!s.private}).catch(()=>null);
            if(!data&&life===draftLife)data=(await native('snapshot').catch(()=>null))?.data;
            if(privacySwitch!==s)return;
            privacySwitch=null;
            if(life!==draftLife||locking){
                if($('#waitingPrivacy'))render();
                return;
            }
            if(!data||data.locked||data.editorView!==s.editorView||data.private!==(!s.private)||
                data.draft!==''||data.wipe!==data.edit||numberStamp(data.edit)==null||
                numberStamp(data.edit)<=numberStamp(s.edit)){
                render();notify('隐私状态未确认。请从托盘重新打开工作区核对。',true);return;
            }
            state=data;go(page);
        },true);
}
