// Direction keys are local to the focused foreground view. A confirmation
// always activates the same focused control on release, never on key-down.
let fromPad=false,focusCycle=0;
document.querySelector('a.skip').addEventListener('click',e=>{
    e.preventDefault();
    if(dom.dialog.open)return;
    cancelGestures();dom.page.focus({preventScroll:true});dom.page.scrollTop=0;
});
const candidateSelector='button:not(:disabled),input[type="checkbox"]:not(:disabled),select:not(:disabled),summary';
const reviewReading='.review-body,.review-body .limit[tabindex="0"]';
const visibleActions=selector=>$$(selector).filter(b=>b.getClientRects().length&&!b.closest('[inert]'));
const foregroundControls=()=>visibleActions('#page button:not(:disabled),#page input[type="checkbox"]:not(:disabled),#page select:not(:disabled),#page summary');
function newDialogFocus(){
    focusCycle++;
    const cancel=dom.dialog.querySelector('[data-action="dismiss"]');
    const field=dom.dialog.querySelector('input:not([type="checkbox"]),textarea,select');
    endPicker();
    const next=fromPad||field?.matches('select')?cancel:(field||cancel);
    next?.focus({preventScroll:true});
    dom.dialog.scrollTop=0;
    const content=dom.dialog.querySelector('.dialog-body>.stack');
    if(!content)return;
    content.scrollTop=0;
    if(content.querySelector('#peerWindowReview,#voiceLinkReview,#sendReview,#letterSheet,#pairingHelp,#readingChoice')){
        // Keep focus outside the reviewed markup. Moving through the text
        // must neither invalidate the confirmation nor activate its buttons.
        content.classList.add('review-body');content.tabIndex=0;
        content.setAttribute('role','region');
        content.setAttribute('aria-label','核对内容。上下键滚动，左右键移到其他选项。');
    }
}
function readingBox(control){
    if(control.matches('.review-body')&&control.scrollHeight<=control.clientHeight+1)return dom.dialog;
    return control;
}
function scrollReview(target,key,direction){
    if(!target.matches(reviewReading)||!['ArrowUp','ArrowDown'].includes(key))return false;
    const box=readingBox(target),start=box.scrollTop;
    const limit=box.scrollHeight-box.clientHeight;
    if(direction>0?start>=limit-1:start<=1)return false;
    const step=Math.max(1,Math.floor(box.clientHeight*.75));
    box.scrollTop=Math.max(0,Math.min(limit,start+direction*step));
    return true;
}
function dialogControls(){
    return [...dom.dialog.querySelectorAll(candidateSelector+','+reviewReading)].filter(el=>{
        if(!el.getClientRects().length)return false;
        if(!el.matches(reviewReading))return true;
        const box=readingBox(el);
        return box.scrollHeight>box.clientHeight+1||el===document.activeElement;
    });
}
function moveWithin(list,direction){
    if(!list.length)return;
    const n=list.indexOf(document.activeElement);
    const i=n<0?(direction<0?list.length-1:0):(n+direction+list.length)%list.length;
    list[i].focus({preventScroll:true});list[i].scrollIntoView({block:'nearest',inline:'nearest'});
}
// A keypad digit is text unless the OS explicitly reports a matching
// arrow. Never infer a device or merge gestures across physical key codes.
const padDirections={Numpad2:'ArrowDown',Numpad4:'ArrowLeft',Numpad6:'ArrowRight',Numpad8:'ArrowUp'};
function pageKey(e){
    if(e.key==='Enter')return 'ok';
    if(e.key.startsWith('Arrow')){
        if(e.code===e.key||padDirections[e.code]===e.key)return keyMap[e.key];
        return undefined;
    }
    if(e.code.startsWith('Arrow'))return undefined;
    return keyMap[e.code];
}
function pressCode(e){
    return e.code||pageKey(e);
}
// Use the same local focus movement for a plain directional key and
// the inherited tap of a key that has a separate hold or double press.
function moveInPage(key){
    if(key==='left'){
        ($('#rail [aria-current="page"]')||$('#rail .nav'))?.focus();
        return true;
    }
    if(['up','down','right'].includes(key)){
        moveWithin(foregroundControls(),key==='up'?-1:1);
        return true;
    }
    return false;
}
function padFocus(e){
    if(e.metaKey||e.ctrlKey||e.altKey||e.shiftKey||e.isComposing)return false;
    const key=e.key,arrow=key.startsWith('Arrow');
    const target=e.target;
    if(target.closest('textarea,input:not([type="checkbox"]),[contenteditable]'))return false;
    if(!arrow&&key!=='Enter')return false;
    if(target.matches('select')&&!fromPad)return false;
    fromPad=true;
    if(key==='Enter'){
        if(!dom.dialog.open&&!target.closest('#rail')&&!target.matches('input[type="checkbox"],select,summary'))return false;
        e.preventDefault();
        if(dom.dialog.open&&target.matches(reviewReading)){cancelGestures();return true;}
        if(!e.repeat&&!pressed)beginPress('ok',pressCode(e));
        return true;
    }
    const advance=key==='ArrowDown'||key==='ArrowRight'?1:-1;
    if(dom.dialog.open){
        e.preventDefault();cancelGestures();
        if(e.repeat||scrollReview(target,key,advance))return true;
        moveWithin(dialogControls(),advance);
        return true;
    }
    if(target.closest('#rail')){
        e.preventDefault();cancelGestures();
        if(e.repeat)return true;
        if(key==='ArrowRight')moveWithin(visibleActions('#page button:not(:disabled)'),1);
        else if(key==='ArrowLeft')dom.page.focus();
        else moveWithin(visibleActions('#rail button:not(:disabled)'),advance);
        return true;
    }
    if(state.locked){
        e.preventDefault();
        if(!e.repeat)moveWithin(visibleActions('#page button:not(:disabled)'),advance);
        return true;
    }
    const logical=pageKey(e);
    if(mapped(logical)&&!target.matches('select,input[type="checkbox"],summary'))return false;
    if(arrow&&logical){
        e.preventDefault();cancelGestures();
        if(!e.repeat)moveInPage(logical);
        return true;
    }
    return false;
}
function releaseControl(saved){
    if(saved.cycle!==focusCycle||!sameFocus(saved))return;
    if(saved.button.matches('select')){
        editSelector(saved.button);
    }else if(saved.button.matches('button:not(:disabled),input[type="checkbox"]:not(:disabled),summary,a.skip')){
        saved.button.click();
    }
}
document.addEventListener('pointerdown',()=>{fromPad=false;endPicker();cancelGestures();},true);

let holdStamp=null,unlockTimer,selectorEdit=null;
function lockedHelp(){
    return '<div class="tip" id="unlockNote" role="status">按住 OK 1.2 秒后松开，再单独按一下左键。也可在菜单栏或托盘选择「解除口袋锁」。</div>';
}
function lockEdge(e,down){
    if(!state?.locked)return false;
    if(e.key==='Enter'||e.key.startsWith('Arrow')||e.key===' ')e.preventDefault();
    if(e.repeat||locking)return true;
    let edge='cancel';
    if(!(e.altKey||e.ctrlKey||e.metaKey||e.shiftKey||e.isComposing)){
        if(e.key==='Enter'){
            if(down){holdStamp=e.timeStamp;edge='down';}
            else{if(holdStamp!=null&&e.timeStamp-holdStamp>=1200)edge='up';holdStamp=null;}
        }else if(e.key==='ArrowLeft')edge=down?'left':'finish';
    }
    if(edge==='cancel')holdStamp=null;
    const request=activeView;
    api('unlock_step',{edge}).then(async out=>{
        if(!state.locked||request!==activeView||locking)return;
        clearTimeout(unlockTimer);
        if(out.locked===false){
            const checked=await api('device').catch(()=>({}));
            if(request!==activeView||!state.locked||locking)return;
            acceptInventory(checked);state=out;holdStamp=null;go('home');notify('口袋锁已解除');return;
        }
        const hint=$('#unlockNote');if(!hint)return;
        hint.textContent=({holding:'继续按住，至少 1.2 秒再松开',released:'已松开。请在 3.5 秒内轻按左键',confirming:'请松开左键'})[out.phase]||
            '轻遥仍然锁定。按住 OK 再松开，然后按一下左键。也可以从托盘解锁。';
        if(out.phase==='holding')unlockTimer=setTimeout(()=>{if(hint.isConnected)hint.textContent='现在松开 OK，再轻按左键。';},1200);
        if(out.phase==='released')unlockTimer=setTimeout(()=>{if(hint.isConnected)hint.textContent='确认已过期，请重新按住 OK 或从托盘解除。';},3500);
    }).catch(()=>{});
    return true;
}
function endPicker(apply=false){
    const edit=selectorEdit;selectorEdit=null;
    if(!edit||!edit.el.isConnected)return;
    const t=edit.el;
    t.removeAttribute('data-picking');
    if(!apply)t.value=edit.initial;
    else if(t.value!==edit.initial)t.dispatchEvent(new Event('change',{bubbles:true}));
}
function editSelector(el){
    if(selectorEdit?.el===el){endPicker(true);return;}
    endPicker();
    selectorEdit={el,initial:el.value};
    el.dataset.picking='on';
    notify('方向键选择，OK 应用，Esc 取消');
}
function pickerKey(e){
    if(!selectorEdit)return false;
    const t=selectorEdit.el;
    if(e.target!==t||!t.isConnected||e.metaKey||e.ctrlKey||e.altKey||e.shiftKey||e.isComposing){
        endPicker();return false;
    }
    if(e.key==='Escape'){e.preventDefault();endPicker();return true;}
    if(!e.key.startsWith('Arrow'))return false;
    e.preventDefault();cancelGestures();if(e.repeat)return true;
    const list=[...t.options].filter(o=>!o.disabled);
    const idx=list.indexOf(t.selectedOptions[0]),delta=['ArrowLeft','ArrowUp'].includes(e.key)?-1:1;
    if(list.length)t.value=list[(idx+delta+list.length)%list.length].value;
    return true;
}
