// Only the current peer and one identified incoming item may be reviewed.
// Acknowledging delivery to this inbox is independent from using its text.
let letterView=null,letterPending=false,letterChecking=false,lastPeerRead=0n,peerAway=false;
function rememberRoute(){
    const form=$('#peerSetup')||$('#pairSetup'),active=document.activeElement;
    if(!form||page!=='peer'||state.private||state.locked)return null;
    const address=$('#peerAddress'),local=$('#peerLocal');
    if(!address||!local)return null;
    return {pair:form.id==='pairSetup',alias:$('#peerAlias')?.value,source:form.dataset.source,mine:form.dataset.mine,form:form.dataset.form,view:form.dataset.view,revision:form.dataset.revision,
        ip:address.value,start:address.selectionStart,end:address.selectionEnd,
        local:local.selectedOptions[0]?.textContent===local.value?local.value:'',
        text:$('#grantText')?.checked,pages:$('#grantPages')?.checked,
        focus:form.contains(active)?active.id:null,top:dom.page.scrollTop};
}
function restoreRoute(saved){
    const form=saved?.pair?$('#pairSetup'):$('#peerSetup');
    if(!saved||!form||state.private||state.locked||!saved.pair&&(!saved.mine||!saved.source||!windowToken(saved.form))||
        ['view','revision','source','mine','form'].some(k=>form.dataset[k]!==saved[k]))return;
    const local=$('#peerLocal'),address=$('#peerAddress');
    if(saved.local&&![...local.options].some(o=>o.value===saved.local&&o.textContent===saved.local)){
        local.value='';address.value='';resetRouteGrants();
        notify('网卡已变化，请重新选择地址和权限。',true);return;
    }
    local.value=saved.local;address.value=saved.ip;
    if(saved.pair)$('#peerAlias').value=saved.alias;
    else if(saved.local){$('#grantText').checked=saved.text;$('#grantPages').checked=saved.pages;}
    if(!dom.dialog.open&&document.hasFocus()&&['peerAddress','peerLocal','peerAlias','grantText','grantPages'].includes(saved.focus)){
        $('#'+saved.focus)?.focus({preventScroll:true});
        if(saved.focus==='peerAddress')address.setSelectionRange(saved.start,saved.end);
    }
    dom.page.scrollTop=saved.top;
}
function letterHere(){
    return state&&page==='peer'&&peerReady()&&peerForeground()&&!locking;
}
function letterSource(p=peers){
    if(!p.other?.print||!p.other.name||!p.local||!p.remote)return null;
    return {name:p.other.name,print:p.other.print,local:p.local,remote:p.remote};
}
function letterMatches(c,p=peers){
    return !!p?.receiving?.text&&p.incoming?.token===c.key.token&&p.incoming?.text===c.key.expected&&
        sameOpening(c.key.source,letterSource(p));
}
function letterCurrent(c){
    return letterView===c&&letterHere()&&dom.dialog.open&&$('#letterSheet')&&
        activeView===c.view&&contextVersion===c.context&&state.editorView===c.key.editorView&&
        state.revision===c.key.revision&&state.edit===c.key.edit&&userEdit===c.user&&
        inventoryVersion===c.devices&&performance.now()<c.end&&letterMatches(c);
}
function letterReceipt(c,result){
    return result?.token===c.key.token&&result.approval===c.approval&&result.take===c.key.take&&
        result.peer?.type==='peer'&&!result.peer.incoming&&sameOpening(letterSource(result.peer),c.key.source);
}
function releaseLetter(approval){
    if(windowToken(approval))api('peer_letter_drop',{approval}).catch(()=>{});
}
function closeLetter(){
    const c=letterView;
    if(!c)return;
    letterView=null;clearTimeout(c.timer);
    releaseLetter(c.approval);
    if(c.sent)letterPending=true;
    c.key.expected='';c.key.before='';c.shown='';
    $('#letterSheet')?.replaceChildren();
}
function changedLetter(c,message){
    if(c!==letterView)return;
    const own=dom.dialog.open&&$('#letterSheet');
    closeLetter();
    if(own)dismiss();
    if(letterHere()||!peerAway&&!document.hidden&&document.hasFocus()&&c.view===activeView)
        notify(message||'来稿或原草稿已变化，请重新核对。',true);
}
function incomingCard(item){
    const tag='data-item="'+h(item.token)+'"';
    return '<div class="panel inset"><h3>来自 '+h(peerName())+' 的文字</h3>'+
        '<p dir="auto" class="limit" tabindex="0">'+markedText(item.text)+'</p></div>'+
        '<div class="actions">'+btn('peerDiscard','丢弃','','',tag)+btn('peerAdopt','放入本机草稿','note','primary',tag)+'</div>';
}
function letterNotice(){
    const t=reconciliation;
    if(t?.query.operation==='peer_adopt'){
        return '<div class="alert spread"><span>上次采用还需核对，请查看本机草稿。</span>'+jump('voice','核对草稿')+'</div>';
    }
    if(!letterPending)return '';
    return '<div class="alert spread"><span>请先核对当前收件区。不会重复采用或丢弃。</span>'+
        btn('refreshLetter','重新查看','refresh','chip',letterChecking?'disabled':'')+'</div>';
}
function showLetterStatus(){
    const area=$('#letterStatus');
    if(!area)return;
    const text=letterNotice();area.innerHTML=text;area.hidden=!text;
}
async function checkLetter(){
    if(!letterPending||letterChecking||letterView||!letterHere()||dom.dialog.open)return;
    const view=activeView,context=contextVersion;
    letterChecking=true;showLetterStatus();
    const data=await peerApi('state').catch(()=>null);
    letterChecking=false;
    if(!letterPending||view!==activeView||context!==contextVersion||!letterHere()||dom.dialog.open){
        showLetterStatus();return;
    }
    if(data?.type==='peer'){
        letterPending=false;peerState(data);
        notify('已读回当前收件区，请核对结果。');
    }
    showLetterStatus();
}
function letterUpdate(p){
    const c=letterView;
    if(c&&!letterMatches(c,p))changedLetter(c);
}
function letterMask(){
    peerAway=true;
    if(connectionPending||peerStartPending||peers.offering||peers.pickup&&!peers.receiving)leavePeerHandshake();
    if(letterView)changedLetter(letterView);
    if(reconciliation?.query.operation==='peer_adopt')reconciliation.expected=null;
    if(!peers.incoming&&!peers.receiving?.text)return;
    // Native loss of focus revokes the listener. Also hide locally on
    // document suspension before any delayed host notification can arrive.
    peers={...peers,receiving:null,incoming:null,remaining:null,status:'接收已暂停，请核对当前状态。'};
    letterPending=true;
    if(page==='peer'&&state&&!state.locked)render();
    else $('#peerBanner')?.remove();
    peerApi('stop').then(peerState).catch(()=>{});
}
function letterFocus(){
    peerAway=false;void checkLetter();
}
window.addEventListener('blur',letterMask);
window.addEventListener('focus',letterFocus);
document.addEventListener('visibilitychange',()=>document.hidden?letterMask():letterFocus());

async function reviewLetter(b,take){
    if(!b.isConnected||dom.dialog.open||!letterHere()||letterView)return;
    if(letterPending){await checkLetter();return;}
    draftReady();
    const source=letterSource(),item=peers.incoming;
    if(!source||!peers.receiving?.text||!windowToken(item?.token)||typeof item.text!=='string'||!item.text.trim()||
        new TextEncoder().encode(item.text).length>16384||item.text.includes('\0')||b.dataset.item!==item.token)
        throw Error('来稿或来源已变化，请重新查看');
    const after=take?(state.draft?state.draft+'\n':'')+item.text:null;
    if(take&&!fitsDraft(after))throw Error('追加后超过 64 KiB。请先处理当前草稿，来稿仍在收件区。');
    const key={token:item.token,source,take,edit:state.edit,editorView:state.editorView,revision:state.revision,
        expected:item.text,before:take?state.draft:''};
    const start=performance.now();
    const c={view:activeView,user:userEdit,context:contextVersion,devices:inventoryVersion,key,end:start+45000};
    letterView=c;
    confirmDialog('核对来稿','<p id="letterSheet" role="status">正在核对原电脑和当前草稿…</p>',null,null,false,'letter');
    try{
        const offer=await api('peer_letter_review',{...key,review:true});
        if(letterView!==c){releaseLetter(offer?.approval);return;}
        c.approval=offer?.approval;
        if(!windowToken(c.approval)||offer.token!==item.token||offer.text!==item.text||offer.take!==take||
            !sameOpening(offer.source,source)||offer.edit!==key.edit||offer.after!==after||
            !Number.isInteger(offer.remaining)||offer.remaining<=0||offer.remaining>45000||!letterCurrent(c))
            throw Error('来稿、来源或正文已变化，请重新核对');
        c.end=start+offer.remaining;
        if(!letterCurrent(c))throw Error('本次核对已过期');
        const text='<div id="letterSheet" class="stack">'+fingerprint('来源电脑',source)+
            '<section class="panel inset"><b>收到的文字</b><p dir="auto" tabindex="0" class="limit">'+markedText(item.text)+'</p></section>'+
            (take?'<section class="panel inset"><b>采用后的本机草稿</b><p dir="auto" tabindex="0" class="limit">'+markedText(after)+'</p></section>'+
                '<p>只放进当前电脑的轻遥草稿，可以撤回。不写入其他窗口，不传回对方。</p>':
                '<p class="alert">只丢弃这份来稿。不能从收件区恢复，本机已有的草稿和撤回不变。</p>')+
            '<small>本次核对最多 45 秒。离开轻遥或停止接收会清空未采用的来稿。</small></div>';
        confirmDialog(take?'放入本机草稿':'丢弃这份来稿',text,take?'放入草稿':'确认丢弃',async()=>{
            if(c.sent)return;
            if(!letterCurrent(c)||$('#letterSheet').innerHTML!==c.shown){changedLetter(c);return;}
            c.sent=true;
            try{
                const request={...c.key,approval:c.approval,confirmed:true};
                if(take){await changeDraft('peer_adopt',request,c);return;}
                const result=await api('peer_discard',request);
                if(!letterCurrent(c)||!letterReceipt(c,result)){changedLetter(c);return;}
                letterView=null;clearTimeout(c.timer);dismiss();peerState(result.peer);notify('已丢弃这份来稿。');
            }catch(e){changedLetter(c,e.message||'未确认处理结果，请查看收件区。');}
        },!take,'letter');
        c.shown=$('#letterSheet').innerHTML;
        c.timer=setTimeout(()=>changedLetter(c,'本次核对已过期，请检查来稿。'),Math.max(0,c.end-performance.now()));
    }catch(e){changedLetter(c,e.message);}
}

function stopIncoming(){
    if(letterView||dom.dialog.open||!peerReady()||document.hidden||!document.hasFocus())return;
    const item=peers.incoming,source=letterSource();
    if(!source||!item||!windowToken(item.token))throw Error('来稿已变化，请重新核对');
    const key={token:item.token,source,expected:item.text,editorView:state.editorView,revision:state.revision};
    const c={key,view:activeView,context:contextVersion,until:performance.now()+45000};
    letterView=c;
    const label='<div id="letterSheet" class="stack"><p>停止接收并丢弃当前显示的来稿。本机已写入的草稿不会被撤回。</p>'+
        fingerprint('来源电脑',source)+'<p tabindex="0" class="limit">'+markedText(item.text)+'</p></div>';
    confirmDialog('停止并清空来稿',label,'停止并丢弃',async()=>{
        if(c.sent)return;
        if(!letterMatches(c)||c!==letterView||c.view!==activeView||c.context!==contextVersion||
            performance.now()>=c.until||!peerReady()||document.hidden||!document.hasFocus()||
            $('#letterSheet')?.innerHTML!==c.shown){changedLetter(c);return;}
        c.sent=true;
        const res=await api('peer_stop_letter',{...key,confirmed:true}).catch(()=>null);
        if(letterView!==c)return;
        if(res?.token!==key.token||res.stopped!==true||res.peer?.type!=='peer'||res.peer.incoming||res.peer.receiving){
            changedLetter(c,'未确认停止，请检查收件区或使用急停。');return;
        }
        letterView=null;clearTimeout(c.timer);letterPending=false;dismiss();peerState(res.peer);
        notify('已停止接收并丢弃这份来稿。');
    },true,'letter');
    c.shown=$('#letterSheet').innerHTML;
    c.timer=setTimeout(()=>changedLetter(c,'核对已过期，请重新选择'),45000);
}
