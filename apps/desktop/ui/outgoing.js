// Original local range and original recipient. No retry function.
let outgoingView=null,checkingSend=null,unverifiedSend=null,transferPoll=null;
const sendPhases={waiting:'正在等待对方收件区回复。',inbox:'已放入对方收件区，是否采用仍需核对。',
    refused:'对方已拒绝，未改投。',notStarted:'没有启动传送，请重新核对。',unknown:'结果未知，请先在对方电脑核对。不会自动重发。'};
function validTransfer(v){
    return v&&typeof v.turn==='string'&&numberStamp(v.turn)>0n&&Object.hasOwn(sendPhases,v.phase);
}
function sentSummary(p=peers){
    const msg=checkingSend||unverifiedSend||p.transfer;
    if(!validTransfer(msg))return '';
    const warn=msg.phase==='unknown';
    const where=msg.here===true?'本次连接':'此前的传送，收件电脑可能不同';
    const pending=msg.phase==='waiting'&&['opening','waiting'].includes(p.pickup);
    const caption=pending?'上次核对时仍在等待取件':msg.phase==='waiting'?'正在传送文字':where+' · 上次文字传送';
    return '<div class="spread '+(warn?'alert':'tip')+'" role="status"><span>'+caption+' · '+h(pending?'请以收件结果为准。':sendPhases[msg.phase])+'</span>'+
        (checkingSend||msg.phase==='waiting'?btn('checkSend','重新核对','refresh','chip',checkingSend?.busy?'disabled':''):'')+'</div>';
}
function outgoingTarget(p){
    const target=letterSource(p);
    return target&&p.pickup==='choose'?{...target,pickup:true}:target;
}
function maySend(p=peers){
    const allowed=p.pickup?p.pickup==='choose'&&p.textOnly===true&&!p.selected&&!p.receiving:p.selected?.text;
    return !!(allowed&&p.control&&letterSource(p)&&!p.sending&&!checkingSend&&p.transfer?.phase!=='waiting');
}
function reviewedSpan(origin){
    draftReady();
    if(origin==='editor'){
        if(page!=='voice')throw Error('请回到原草稿');
        return editorSpan();
    }
    if(page!=='peer'||!['all','range'].includes(origin))throw Error('请重新选择文字');
    const body=draftText(state.draft),selected=origin==='range';
    const range=selected?rememberedRange:{edit:state.edit,start:0,end:body.length};
    if(!range||range.edit!==state.edit||!Number.isInteger(range.start)||!Number.isInteger(range.end)||
        range.start<0||range.end<=range.start||range.end>body.length||(selected&&badSelection===state.edit))
        throw Error('原选区已变化，请重新选择');
    const {start,end}=range;
    const text=body.slice(start,end);
    if(!text.trim())throw Error('请先选择非空文字');
    return {text,start,end,selected,revision:state.revision,edit:state.edit};
}
function sendButton(p,label,origin,primary=true){
    return btn('peerPreview',label,'send',primary?'primary':'chip','data-origin="'+origin+'" data-control="'+h(p.control)+'"'+
        (maySend(p)&&(origin==='editor'||state.draft.trim())?'':' disabled'));
}
function draftToPeer(p){
    let span;
    const range=rememberedRange?.edit===state.edit&&rememberedRange.end>rememberedRange.start;
    if(badSelection!==state.edit&&(!rememberedRange||range))try{span=reviewedSpan(range?'range':'all');}catch{}
    const label=span?.selected?'当前选区 · '+[...span.text].length+' 字':'当前草稿';
    const review=p.pickup==='choose'?(span?.selected?'核对取件选区':'核对取件全文'):(span?.selected?'核对选区并传送':'核对全文并传送');
    const send=span?sendButton(p,review,range?'range':'all'):'';
    const note=span?'<p class="limit" dir="auto" tabindex="0">'+markedText(span.text)+'</p>':
        '<p class="small">'+(state.draft?'请回语音页核对草稿和选区。':'先在语音页准备草稿。')+'</p>';
    return '<div class="split"></div><div class="spread"><h3>'+label+'</h3>'+jump('voice','编辑或选一段')+'</div>'+
        note+'<div class="actions">'+send+(span?.selected?sendButton(p,'另选全文','all',false):'')+'</div>';
}
function mayReview(c,p=peers){
    if(c!==outgoingView||!maySend(p)||!peerReady()||!peerForeground()||
        !dom.dialog.open||!$('#sendReview')||c.page!==page||c.view!==activeView||c.context!==contextVersion||
        c.devices!==inventoryVersion||c.args.editorView!==state.editorView||p.control!==c.args.control||
        c.args.textOnly!==p.textOnly||c.until<=performance.now()||!sameOpening(outgoingTarget(p),c.args.target)||
        !sameOpening(p.transfer??null,c.previous))return false;
    try{return sameOpening(c.args.span,reviewedSpan(c.origin));}catch{return false;}
}
function releaseTransfer(token){
    if(windowToken(token))peerApi('decline',{token}).catch(()=>{});
}
function cancelTransfer(){
    const c=outgoingView;
    if(!c)return;
    outgoingView=null;clearTimeout(c.timer);releaseTransfer(c.token);
    $('#sendReview')?.replaceChildren();
}
function stopTransferReview(c,message){
    if(c!==outgoingView)return;
    const own=dom.dialog.open&&$('#sendReview');
    cancelTransfer();
    if(own)dismiss();
    if(message&&document.hasFocus()&&!document.hidden)notify(message,true);
}
function resetTransferCheck(){
    clearTransferTimers();
    cancelTransfer();checkingSend=null;unverifiedSend=null;
}
function clearTransferTimers(){
    for(const timer of transferPoll?.timers||[])clearTimeout(timer);
    transferPoll=null;
}
function transferReads(info){
    const v=info.transfer;
    if(!validTransfer(v)||v.phase!=='waiting')return [];
    if(!['opening','waiting','delivering'].includes(info.pickup))return [7000];
    // The host rounds remaining seconds down. Read again only after the
    // latest possible end of the original preview. Never extend on refresh.
    const seconds=Number.isInteger(info.remaining)&&info.remaining>=0&&info.remaining<=45?info.remaining:45;
    const finalRead=seconds*1000+1100;
    return finalRead>8000?[7000,finalRead]:[finalRead];
}
function watchTransfer(info){
    const v=info.transfer;
    if(transferPoll&&v?.phase==='waiting'&&v.turn===transferPoll.turn)return;
    clearTransferTimers();
    const times=transferReads(info);
    if(!times.length)return;
    const mark=transferPoll={turn:v.turn,timers:[]};
    const read=()=>{
        if(transferPoll===mark&&peers.transfer?.turn===mark.turn&&peers.transfer.phase==='waiting'&&
           peerReady()&&peerForeground()&&['peer','voice'].includes(page)&&!dom.dialog.open)void checkSend();
    };
    mark.timers=times.map(delay=>setTimeout(read,delay));
}
function paintSendStatus(){
    if(!peerReady()||dom.dialog.open)return;
    if(page==='peer')render();
    if(page==='voice'){
        $('#peerBanner')?.remove();
        dom.page.querySelector('.wrap')?.insertAdjacentHTML('afterbegin',peerBanner());
    }
}
function reflectTransfer(info){
    watchTransfer(info);
    if(validTransfer(info.transfer)){
        if(checkingSend?.turn===info.transfer.turn)checkingSend=null;
        if(unverifiedSend&&numberStamp(info.transfer.turn)>=numberStamp(unverifiedSend.turn))unverifiedSend=null;
    }
    const c=outgoingView;
    if(c&&(!mayReview(c,info)||(c.token&&info.previewing===false)))stopTransferReview(c,'连接或选区已变，请重新核对');
}
function sendDecision(c,offer){
    const proof=offer?.proof;
    if(!windowToken(offer?.token)||numberStamp(offer.turn)==null||numberStamp(offer.turn)===0n||
        !Number.isSafeInteger(offer.remaining)||offer.remaining<=0||offer.remaining>45000||
        typeof offer.text!=='string'||draftText(offer.text)!==c.args.span.text)return false;
    const bytes=new TextEncoder().encode(offer.text).length,{text,...span}=c.args.span;
    return bytes>0&&bytes<=16384&&sameOpening(proof,{span,bytes,previous:c.previous,target:c.args.target,
        editorView:c.args.editorView,textOnly:c.args.textOnly,control:c.args.control});
}
async function checkSend(){
    if(!peerReady()||!peerForeground())return;
    if(!checkingSend&&peers.transfer?.phase==='waiting')checkingSend={...peers.transfer};
    const op=checkingSend;
    if(!op||op.busy)return;
    op.busy=true;
    const result=await peerApi('state').catch(()=>null);
    if(checkingSend!==op)return;
    op.busy=false;
    if(result?.type==='peer')peerState(result);
    if(checkingSend!==op)return;
    op.phase='unknown';
    if(result?.type==='peer'&&result.sending===false&&result.previewing===false&&
        lastPeerRead===numberStamp(result.observation)){
        unverifiedSend=op;checkingSend=null;
    }
    paintSendStatus();
    if(document.hasFocus()&&!document.hidden&&!dom.dialog.open)notify('未核实传送结果。请在收件电脑核对，不会自动重发。',true);
}
async function sendFromDraft(b){
    if(outgoingView||dom.dialog.open||!b.isConnected||!maySend()||!peerReady()||!peerForeground()||
        b.dataset.control!==peers.control)return;
    const origin=b.dataset.origin,span=reviewedSpan(origin);
    if(new TextEncoder().encode(span.text).length>16384)throw Error('每次最多 16 KiB，请回语音页选中需要的段落');
    const args={control:peers.control,textOnly:peers.textOnly,target:outgoingTarget(peers),span,editorView:state.editorView};
    const start=performance.now();
    const c={origin,args,page,view:activeView,context:contextVersion,devices:inventoryVersion,previous:peers.transfer??null,until:start+45000};
    outgoingView=c;
    confirmDialog('核对文字去向','<p id="sendReview" role="status">正在核对这次选择，尚未发送。</p>',null,null,false,'outbound');
    try{
        const offer=await peerApi('preview',{...args,review:true});
        if(outgoingView!==c){releaseTransfer(offer?.token);return;}
        c.token=offer?.token;
        if(!mayReview(c)||!sendDecision(c,offer))throw Error('收件电脑、文字或范围已变化。请重新核对');
        c.until=start+offer.remaining;
        if(c.until<=performance.now())throw Error('确认已过期');
        const name=span.selected?'仅选区':'全文';
        const unsure=!!unverifiedSend||c.previous?.phase==='unknown';
        const body='<div class="stack" id="sendReview">'+fingerprint('收件电脑',args.target)+
            '<p class="small">'+h(args.target.local)+' → '+h(args.target.remote)+' · '+(args.textOnly?'仅传草稿':'已允许传文字')+'</p>'+
            '<section class="panel inset"><div class="spread"><b>'+name+' · '+[...offer.text].length+' 字</b><small>'+
            offer.proof.bytes+' / 16,384 字节</small></div><p tabindex="0" class="limit" dir="auto">'+markedText(offer.text)+'</p></section>'+
            (args.target.pickup?'<p>确认后只允许对方取走这里显示的文字。等待从这张预览打开时算起，最长 45 秒。请保持轻遥在前台。</p>':
            '<p>只发送这里显示的文字。收件人自行决定是否采用。最多 45 秒，过期后要重新核对。</p>')+
            (unsure?'<p class="alert">上次传送没有明确回执，收件电脑可能与这次不同。再次传送可能造成重复。</p>':'')+'</div>'+
            (unsure?peerGrant('lastChecked','我已核对上次的收件电脑，仍需要这次传送。'):'');
        const accept=args.target.pickup?(span.selected?'只开放选区取件':'开放全文取件'):(span.selected?'只传选区':'传送全文');
        confirmDialog(span.selected?'确认传送选中文字':'确认传送全文',body,accept,async()=>{
            if(c.sent)return;
            if(!mayReview(c)||$('#sendReview')?.innerHTML!==c.shown||unsure&&
                (!$('#lastChecked')?.checked||$('#lastChecked').parentElement.textContent!==c.warning)){
                stopTransferReview(c,'原范围或确认已变化，请重新选择');return;
            }
            c.sent=true;outgoingView=null;clearTimeout(c.timer);
            const op=checkingSend={turn:offer.turn,phase:'waiting',here:true};
            const sent=peerApi('confirm',{...args,turn:offer.turn,token:c.token,proof:offer.proof,reviewed:offer.text,
                confirmed:true,checkedPrevious:unsure});
            dismiss();paintSendStatus();
            const info=await sent.catch(()=>null);
            if(checkingSend!==op)return;
            if(info?.type==='peer')peerState(info);
            if(checkingSend===op)await checkSend();
        },false,'outbound');
        c.shown=$('#sendReview').innerHTML;
        if(unsure){
            c.warning=$('#lastChecked').parentElement.textContent;
            const accept=dom.dialog.querySelector('[data-action=accept]');
            accept.disabled=true;
            $('#lastChecked').addEventListener('change',e=>{accept.disabled=!e.target.checked;});
        }
        c.timer=setTimeout(()=>stopTransferReview(c,'传送确认已过期'),Math.max(0,c.until-performance.now()));
    }catch(e){stopTransferReview(c,e.message||'未能核对，请重新选择');}
}
document.addEventListener('visibilitychange',()=>{if(document.hidden)cancelTransferView();});
function cancelTransferView(){if(outgoingView)stopTransferReview(outgoingView);}
