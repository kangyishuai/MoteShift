// A receiving area for an IME the user starts separately. No microphone,
// global shortcut, speech service or clipboard read is part of this path.
let inputSession=null,inputTimer,inputSync=null;
async function synchronizeInput(){
    const expected=inputSync;
    if(!expected||!state||document.hidden||!document.hasFocus()||locking)return;
    if(state.private||state.locked||state.edit!==expected.edit||userEdit!==expected.stamp){
        inputSync=null;return;
    }
    const context=contextVersion;
    let current;
    try{current=await api('snapshot');}
    catch{if(inputSync===expected)notify('请重新打开工作区核对草稿，不会重试追加',true);return;}
    if(inputSync!==expected||context!==contextVersion||document.hidden||!document.hasFocus())return;
    inputSync=null;
    if(current.locked||current.private||state.private||state.locked||state.edit!==expected.edit||userEdit!==expected.stamp)return;
    if(state.edit!==current.edit){
        state.edit=current.edit;state.draft=current.draft;state.undo=current.undo;userEdit++;
        if(page==='voice'||page==='home')render();
    }
    if(!dom.dialog.open)notify('已核对本机草稿，没有重试追加');
}
window.addEventListener('focus',synchronizeInput);
// Some WebViews report IME Enter as 229 on just one edge, including
// after focus has moved to a button. Let the text control finish composing
// but never interpret either edge as a foreground action.
function composingEdge(e){
    if(!e.isComposing&&e.keyCode!==229&&e.key!=='Process'&&!inputSession?.composing)return false;
    cancelGestures();peerPress=null;pointPress=null;deckPress=null;
    if(!e.target.closest?.('textarea,input:not([type="checkbox"]),[contenteditable]'))e.preventDefault();
    return true;
}
function endInput(){
    clearTimeout(inputTimer);
    const field=$('#temporaryInput');
    if(field){field.readOnly=true;field.value='';}
    const preview=$('#temporaryReview');
    if(preview)preview.replaceChildren();
    const active=inputSession;inputSession=null;
    if(active){
        if(active.waiting)inputSync={edit:active.target.edit,stamp:active.stamp};
        api('ime_drop',{token:active.token}).catch(()=>{}).finally(synchronizeInput);
    }
}
function inputTarget(){
    const route=voiceStatus.destination;
    if(state.private||state.locked||page!=='voice'||!state.edit||!route?.tag||
        voiceStatus.group||voiceStatus.phase!=='idle'||route.bound||route.pending||route.picker||peerActive())return null;
    return {revision:state.revision,edit:state.edit,destination:route.tag};
}
function inputMatches(active){
    const t=inputTarget();
    return !!t&&active.view===activeView&&active.context===contextVersion&&active.focus===focusCycle&&
        dom.dialog.open&&!document.hidden&&document.hasFocus()&&active.target.revision===t.revision&&
        active.target.edit===t.edit&&active.target.destination===t.destination;
}
function stopInput(note){
    if(!inputSession)return;
    const owns=inputSession.focus===focusCycle;
    endInput();if(owns)dismiss();notify(note);
}
function inputTime(active,started,left){
    clearTimeout(inputTimer);
    const until=Math.min(active.until||Infinity,started+left);
    active.until=until;
    if(!Number.isFinite(until)||until<=performance.now()||left>120000){
        stopInput('临时输入已到期，请在原输入法检查是否已停录');return;
    }
    inputTimer=setTimeout(()=>{
        if(inputSession===active)stopInput('临时输入已清空，请在原输入法确认已停止');
    },Math.ceil(until-performance.now()));
}
function inputReady(active){
    if(inputSession!==active||!inputMatches(active)||performance.now()>=active.until)
        throw Error('输入区或草稿已变化，请重新打开');
}
function startInput(){
    if(inputSession||dom.dialog.open)return;
    if(inputSync){synchronizeInput();notify('正在核对上一次追加结果');return;}
    const target=inputTarget();
    if(!target)throw Error('请先结束听写、连续口述和双机连接，并解除窗口去向');
    const plan={target,view:activeView,context:contextVersion};
    confirmDialog('用已有输入法',
        '<p>只打开一个临时输入框。轻遥不收音、不改输入法，也不替你按语音快捷键。</p>'+
        '<div class="tip"><b>请先检查输入法设置</b><p class="small">微信输入法、豆包等可能自行联网、保存声音或自动发送。请确认音源和隐私设置，关闭自动发送，勿输入敏感信息。</p></div>'+
        '<p class="small">只能追加到本机草稿。请先在输入法中停录再核对。取消或离开窗口仅清空这里的文字，不能停止外部程序。</p>',
        '打开临时区',async()=>{
            if(!inputMatches(plan)||inputSession)throw Error('当前窗口或草稿已变化');
            const started=performance.now();
            const open=await api('ime_begin',{...target,confirmed:true});
            if(!inputMatches(plan)||inputSession){await api('ime_drop',{token:open.token});return;}
            const active={...plan,token:open.token,composing:false};
            inputSession=active;
            confirmDialog('输入法临时区',
                '<div class="tip"><b>请用输入法自己的语音键</b><p class="small">保持焦点在下方。轻遥不会录音或发送。内容最多停留 2 分钟。</p></div>'+
                field('临时文字',area('temporaryInput','','等待输入法写入…','maxlength="4096" rows="5" spellcheck="false" autocomplete="off" autocorrect="off" autocapitalize="off"'))+
                '<p class="small">回车只换行。请先在输入法中停止并等文字稳定，按 ↓ 可移到核对。关闭、失焦或到期清空，外部录音请单独停止。</p>',
                '我已停录，核对文字',()=>reviewInput(active),false,active);
            active.focus=focusCycle;
            const fieldNode=$('#temporaryInput');
            fieldNode.addEventListener('compositionstart',()=>active.composing=true);
            fieldNode.addEventListener('compositionend',()=>active.composing=false);
            fieldNode.addEventListener('keydown',e=>{
                if(e.isComposing||e.keyCode===229||active.composing)return;
                if(e.key==='ArrowDown'&&!e.ctrlKey&&!e.metaKey&&!e.altKey&&!e.shiftKey&&
                    fieldNode.selectionStart===fieldNode.value.length){
                    e.preventDefault();e.stopPropagation();cancelGestures();
                    if(!e.repeat)dom.dialog.querySelector('[data-action="accept"]')?.focus();
                }
            });
            fieldNode.focus();
            inputTime(active,started,open.remaining);
        });
    plan.focus=focusCycle;
}
async function reviewInput(active){
    inputReady(active);
    const field=$('#temporaryInput');
    if(!field||active.composing)throw Error('请先完成输入法组字');
    const text=field.value;
    if(!text.trim())throw Error('临时区还没有文字');
    const started=performance.now();
    field.readOnly=true;
    let result;
    try{result=await api('ime_review',{...active.target,token:active.token,text,finished:true});}
    catch(e){if(inputSession===active)stopInput(e.message);return;}
    if(inputSession!==active)return;
    if(!inputMatches(active)||!field.isConnected||field.value!==text||text!==result.append||active.composing){
        stopInput('内容或任务已变化，已停止核对');return;
    }
    field.value='';
    confirmDialog('核对追加内容',
        '<div id="temporaryReview"><small>只追加到这台电脑的轻遥草稿</small><p class="limit" dir="auto">'+h(text)+'</p></div>'+
        '<p class="small">原有 '+[...state.draft].length+' 字保留。不会执行口令、保存历史或发送。核对最多 30 秒。</p>',
        '追加到草稿',async()=>{
            inputReady(active);
            if(active.waiting)return;
            active.waiting=true;active.stamp=userEdit;
            let out;
            try{out=await api('ime_adopt',{...active.target,token:active.token,key:result.key,text,confirmed:true});}
            catch(error){
                if(inputSession===active)stopInput(error.message);
                return;
            }
            if(inputSession!==active){synchronizeInput();return;}
            if(!inputMatches(active)||active.stamp!==userEdit){
                stopInput('请核对草稿，追加请求不会重试');return;
            }
            active.waiting=false;
            endInput();userEdit++;state.draft=out.draft;state.edit=out.edit;state.undo=out.undo;
            render();notify('已追加到本机草稿，可撤回。没有发送。');
        },false,active);
    active.focus=focusCycle;
    inputTime(active,started,result.remaining);
}
document.addEventListener('visibilitychange',()=>{
    if(!document.hidden)synchronizeInput();
    if(document.hidden&&inputSession)stopInput('临时区已关闭，请在输入法确认是否已停止');
});
