// No network side effects on entry. The Rust host owns the active target,
// receipts and scoped credentials. No untrusted text becomes an action.
let sharingList=null,peerStartPending=null,retiredRecord=null,recordRead=null;
let receiveEpoch=0,pageReception=null,requestingReview=0;
function leavePeerHandshake(){
    if(connectionPending){void stopConnectionStart();return;}
    if(!peerStartPending&&!peers.offering&&!peers.sharing?.length&&!peers.choices?.length&&
        !(peers.pickup&&!peers.receiving&&(document.hidden||peerAway)))return;
    peerStartPending=null;
    peerDo('stop').catch(report);
}
function peerForeground(){return !peerAway&&!document.hidden&&document.hasFocus();}
function currentPeerStart(mark,view){
    return peerStartPending===mark&&activeView===view&&page==='peer'&&peerForeground();
}
function revokePageReception(){
    pageReception=null;receiveEpoch++;peerVersion++;
    paintPermissions();
}
function receivingPermissions(p){
    const enabled=pageReception?.epoch===receiveEpoch&&pageReception.rev===state.revision&&
        pageReception.ctx===contextVersion&&samePageReceiver(p,pageReception.params);
    const pages=enabled?'允许轻遥页面切换':'翻页未确认，当前不会切页';
    return [p.receiving.text?'接收文字草稿':'',p.receiving.pages?pages:''].filter(Boolean).join(' · ');
}
function paintPermissions(){
    const label=$('#peerPermissions');
    if(label&&peers.receiving)label.textContent=receivingPermissions(peers);
}
document.addEventListener('visibilitychange',()=>{if(document.hidden)revokePageReception();});
let peers={},cards=[],peerTimer,peerDeadline=0,peerReview='',peerVersion=0;
// The final host event can precede the reply to save. A pending reply
// still blocks conflicting actions, but cannot make a saved pair look live.
const peerSession=(p=peers)=>!!(taskLink||p.roster||p.offering||p.receiving||p.selected||p.sending||p.pickup);
const peerActive=()=>!!peerStartPending||!!connectionPending||peerSession();
const peerName=()=>peers.other?.name||'另一台电脑';
const pickupLabels={choose:'选择要交给对方的文字',opening:'正在准备取件',waiting:'等待对方取件',delivering:'等待收件回执',
    collecting:'主动收取中',receiving:'正在收取文字',inbox:'待处理来稿'};
const peerSummary=()=>connectionPending?'连接待核对':peers.pickup?pickupLabels[peers.pickup]+' · '+peerName():peers.roster?'本机控制 · 临时待办 · '+peerName():peers.selected?((peers.textOnly?'仅传草稿 · ':'本机操作 · 已连接 ')+peerName()):peers.receiving?'正接收 '+peerName():peers.sending?'正在连接':peers.offering?'配对中':'仅控制本机';
function peerClear(){
    clearPickupRead();
    closeLetter();letterPending=false;
    closeTaskLink();
    revokePageReception();
    sharingList=null;peerStartPending=null;connectionPending=null;retiredRecord=null;recordRead=null;peers={};cards=[];peerReview="";peerVersion++;clearTimeout(peerTimer);resetTransferCheck();
}
function peerReady(){
    return state&&!state.locked&&!state.private&&state.preferences.boundary!=='local';
}
function acceptPairingEvent(info,visible){
    if(!info.offering)return true;
    if(!visible||page!=='peer'||peerAway)return false;
    if(peerStartPending&&info.pairStart===peerStartPending)peerStartPending=null;
    return true;
}
function peerState(info){
    if(!info||info.type!=='peer'||!state||state.locked||state.private)return;
    if(info.observation!=null||lastPeerRead>0n){
        const n=numberStamp(info.observation);
        if(n==null||n<=lastPeerRead)return;
        lastPeerRead=n;
    }
    if(!acceptTaskLink(info)||!acceptPairingEvent(info,!document.hidden))return;
    if(info.pickup&&peerStartPending&&info.pickupStart===peerStartPending)peerStartPending=null;
    if(info.incoming&&(!peerReady()||!peerForeground())){
        letterPending=true;return;
    }
    if(!observedConnection(info))return;
    letterUpdate(info);
    if(!info.receiving?.pages||pageReception&&!samePageReceiver(info,pageReception.params))revokePageReception();
    if(info.interfaces)cards=info.interfaces;
    if(sharingList&&!info.listing){sharingList=null;dismiss();}
    if(!info.checked)cards=[];
    reflectTransfer(info);
    watchPickup(info);
    if(info.reviewing===false&&peerReview){peerReview='';dismiss();}
    const old=peers;
    peerVersion++;
    peers=info;
    clearTimeout(peerTimer);
    if(info.remaining!=null){
        peerDeadline=info.roster&&taskLink?taskLink.until:performance.now()+info.remaining*1000;
        tickPeer();
    }
    if(page==='peer'){
        const field=$('#peerAddress'),current=field?.value,editing=document.activeElement===field;
        render();
        if(field&&$('#peerAddress')&&old.offering&&info.offering){
            $('#peerAddress').value=current;
            if(editing)$('#peerAddress').focus();
        }
    }else{
        renderRail();
        if($('#peerBanner'))$('#peerBanner').remove();
        dom.page.querySelector('.wrap')?.insertAdjacentHTML('afterbegin',peerBanner());
        if(!old.incoming&&info.incoming)notify('收到来稿，可在双机互联中查看');
    }
}
function tickPeer(){
    const s=$('#peerTime');
    if(s)s.textContent='剩余 '+Math.max(0,Math.ceil((peerDeadline-performance.now())/1000))+' 秒';
    if(performance.now()<peerDeadline)peerTimer=setTimeout(tickPeer,1000);
}
function peerBanner(){
    if(page==='peer'||!peerReady())return '';
    const summary=page==='voice'?sentSummary():'';
    if(!connectionPending&&!peerSession())return summary?'<div id="peerBanner">'+summary+'</div>':'';
    const send=page==='voice'&&maySend()?sendButton(peers,'核对传送','editor',false):'';
    return '<div id="peerBanner">'+summary+'<div class="spread route-banner"><div>'+icon('peer',18)+' '+h(peerSummary())+
        (peers.incoming?' · 有新来稿':'')+(peers.roster?'<small id="peerTime">剩余 '+Math.max(0,Math.ceil((peerDeadline-performance.now())/1000))+' 秒</small>':'')+'</div><div class="actions">'+send+jump('peer','查看')+
        (connectionPending?.stopping?'':btn('peerStop','停止','stop','quiet'))+'</div></div></div>';
}
const peerApi=(kind,data={})=>api('peer_'+kind,{revision:state.revision,...data});
async function peerDo(kind,data={}){
    if(['stop','forget','receive','select'].includes(kind))revokePageReception();
    try{const result=await peerApi(kind,data);peerState(result);return result;}
    catch(e){peerState(await peerApi('state').catch(()=>null));throw e;}
}
function peerGrant(id,text,defaultOn=false){
    return '<label class="peer-check"><input type="checkbox" id="'+id+'" '+(defaultOn?'checked':'')+'><span>'+h(text)+'</span></label>';
}
// A virtual adapter can appear before the physical one on both platforms.
// Only reuse an address that is still listed. A missing choice stays empty.
function localNetworkField(id,interfaces,prior){
    const current=prior?interfaces.includes(prior)?prior:'':interfaces.length===1?interfaces[0]:'';
    const options={'':'请选择本机地址',...Object.fromEntries(interfaces.map(ip=>[ip,ip]))};
    return field('本机内网地址',select(id,options,current));
}
function selectedNetwork(id,interfaces){
    const box=$('#'+id),ip=box?.value;
    return ip&&interfaces.includes(ip)&&box.selectedOptions[0]?.textContent===ip?ip:'';
}
function peerInterface(){
    return localNetworkField('peerLocal',cards,peers.local);
}
function resetRouteGrants(){
    for(const id of ['grantText','grantPages','discovery']){
        const grant=$('#'+id);
        if(grant)grant.checked=false;
    }
}
function peerAddress(){
    const previous=cards.includes(peers.local)&&peers.remote||'';
    return field('对方的内网地址',input('peerAddress',previous,'例如 192.168.1.20','autocomplete="off" spellcheck="false"'));
}
const fingerprint=(title,c)=>'<section class="panel inset fingerprint-card"><div class="spread"><h3>'+h(title)+'</h3>'+badge(c.name)+'</div>'+
    '<code class="fingerprint">'+(c.print?.match(/.{1,4}/g)||[]).map(x=>'<span>'+h(x)+'</span>').join('')+'</code></section>';
async function inspectRecord(kind){
    if(recordRead?.busy||peerActive()||sharingList||!peerForeground()||state.private||state.locked||
        page!=='peer'||dom.dialog.open||kind==='prepare'&&!peerReady())return;
    const previous=rememberRoute(),view=activeView,context=contextVersion,revision=state.revision;
    const checking=recordRead={busy:true,prior:peers.recordId};
    render();
    const here=()=>recordRead===checking&&view===activeView&&context===contextVersion&&
        state.revision===revision&&page==='peer'&&peerForeground()&&!state.locked&&!state.private;
    let result,error;
    try{result=await peerApi(kind,{confirmed:true});}
    catch(e){
        error=e;
        if(here())result=await peerApi('state').catch(()=>null);
    }
    if(recordRead!==checking)return;
    checking.busy=false;
    // An unconfirmed read may only offer a fresh inspection. Never fall
    // back to an old removal ID or to an earlier "paired" message.
    if(!here()||result?.type!=='peer'||!(numberStamp(result.observation)>lastPeerRead)||
        result.pairUnconfirmed||peerSession(result)||!(result.checked===true&&result.paired===false||
            windowToken(result.recordId)&&checking.prior!==result.recordId)){
        if(page==='peer'&&!state.locked&&!state.private)render();
        return;
    }
    recordRead=null;
    peerState(kind==='record'||error?{...result,interfaces:[]}:result);
    if(kind==='prepare'&&!error)restoreRoute(previous);
    if(error&&!result.recordId)throw error;
}
function reviewedPair(p=peers){
    if(recordRead||!windowToken(p.recordId)||retiredRecord===p.recordId||p.pairUnconfirmed!==false||peerSession(p)||sharingList)return null;
    if(p.paired===false&&p.checked===false&&!p.other&&!p.mine)return {id:p.recordId,mine:null,other:null};
    if(p.paired!==true||p.checked!==true||
        ![p.mine,p.other].every(card=>card?.name&&typeof card.print==='string'&&/^[A-F0-9]{64}$/.test(card.print)))return null;
    return {id:p.recordId,mine:{...p.mine},other:{...p.other}};
}
function reviewPairRemoval(button){
    const record=reviewedPair();
    if(!record||peerActive()||page!=='peer'||!button?.isConnected||button.dataset.record!==record.id)
        throw Error('请先停止当前双机操作，并重新检查本机配对');
    const preview=record.other?fingerprint('本机',record.mine)+fingerprint('对方',record.other):
        '<p class="alert">本机有一份无法辨认的记录。请先检查版本。如果需要保留原来的配对，请取消。</p>';
    return peerApproval('forget',{record},'移除本机配对',preview+
        '<p>将重新读取并移除这一份记录。另一台电脑的记录会保留。再次连接需要两台电脑重新配对。</p>'+
        '<p class="small">不会移除遥控器的蓝牙配对。系统可能提示访问凭据库。</p>','移除本机配对',true);
}
function peer(){
    const p=taskLink&&!peers.roster?{...peers,local:taskLink.route.local,remote:taskLink.route.remote,
        status:'本次仅核对待办，控制目标仍是本机。'}:peers;
    const head=title('双机互联','遥控器留在手边，连接另一台电脑上的轻遥。',
        connectionPending?btn('peerStop','停止连接','stop','danger',connectionPending.stopping?'disabled':''):
        peerSession(p)?btn('peerStop',p.selected?'返回本机并停止':'停止连接','stop','danger'):'');
    if(state.private)return head+empty('lock','隐私模式已开启','退出隐私模式后再连接其他电脑。');
    if(connectionPending)return head+connectionPanel();
    if(recordRead&&!peerSession(p)){
        return head+empty('refresh',recordRead.busy?'正在核对本机配对':'配对状态未确认',
            recordRead.busy?'正读取系统保管的记录，不会修改配对。':'请在本机重新读取。不会移除记录或连接另一台电脑。',
            recordRead.busy?'':btn('peerRecord','核对本机配对','refresh','primary'));
    }
    if(retiredRecord&&p.recordId===retiredRecord){
        // The entire previous status, including paired aliases, is stale.
        return head+'<section class="panel stack"><h2 role="status">移除结果未确认</h2>'+
            '<p>只读取本机记录，不会再次移除或连接对方。</p><div class="actions">'+
            btn('peerRecord','核对本机配对','refresh','primary')+'</div></section>';
    }
    const idle=!peerSession(p);
    const status='<div class="peer-route panel"><div class="line">'+tile('peer')+'<div><h2>'+h(p.mine?.name||hostName())+
        '</h2><p class="small">'+h(!idle&&p.local||'本机')+'</p></div></div><div class="peer-track"><i></i>'+icon(p.selected||p.receiving?'check':'arrow',20)+
        '<i></i></div><div class="line">'+tile('windows','violet')+'<div><h2>'+h(peerName())+'</h2><p class="small">'+h(!idle&&p.remote||(p.paired?'已配对':'等待确认'))+
        '</p></div></div></div>';
    const record=reviewedPair(p);
    const access=record?btn('peerForget',record.other?'移除配对':'移除无法辨认的记录','trash','quiet','data-record="'+h(record.id)+'"'):'';
    const note='<div class="spread"><p class="small" role="status">'+h(p.status||'双机功能默认关闭。')+'</p>'+
        (p.remaining!=null?'<span class="small" id="peerTime">剩余 '+h(p.remaining)+' 秒</span>':access)+'</div>';
    let body;
    if(!peerReady()){
        body='<section class="panel stack"><div class="line">'+tile('lock')+'<h2>当前仅在本机处理</h2></div>'+
            '<p>两台电脑打开轻遥，使用可信的内网。先允许局域网处理，再由你选择是否打开配对。</p>'+
            '<p class="small">也可以只查看本机保存的配对。读取系统凭据库可能出现权限提示。</p>'+
            '<div class="actions">'+btn('allowLan','允许局域网处理','peer','primary')+
            btn('peerRecord','核对本机配对','refresh')+'</div></section>';
    }else if(!p.checked||!cards.length){
        body='<section class="panel stack"><h2>准备两台电脑</h2><p>查看这台电脑可用的内网地址和系统保管的配对记录。不会打开端口或自动连接。</p>'+
            (p.checked?'<p class="alert">请重新检查本机内网地址。若仍无可用的 IPv4 地址，请核对网络连接。</p>':'')+
            '<div class="actions">'+btn('peerPrepare',p.checked?'重新检查':'检查本机','refresh','primary')+'</div></section>';
    }else if(taskLink&&!p.roster){
        body=empty('agents',taskLink.mode==='prepare'?'正在核对本机登记与许可':'正在开启临时待办',
            '可以点「停止连接」或按 Esc 结束。已传出的内容无法收回。');
    }else if(p.roster){
        body=rosterPanel(p.roster);
    }else if(p.candidate){
        body='<section class="panel stack" id="pairCards"><h2>两台电脑上的指纹要一一对应</h2>'+
            '<p>'+h(p.pairMode==='join'?'本机主动配对。':p.pairMode==='wait'?'本机等待对方。':'本机已开放邀请。')+
            '请对照两台屏幕的本机指纹和对方指纹，两组都要核对。名称相同也要核对。</p>'+
            '<div class="cols">'+fingerprint('本机',p.mine)+fingerprint('对方',p.other)+'</div>'+
            peerGrant('printsAgree','已当面对照两组完整指纹，确认是这台电脑')+
            '<div class="actions">'+btn('peerStop','不匹配，停止')+btn('peerTrust','确认配对','check','primary','disabled')+'</div></section>';
    }else if(p.pickup){
        body=pickupPanel(p);
    }else if(p.offering&&p.sending){
        const connecting=p.pairMode==='join'||p.pairMode==='open'&&p.remote;
        body=empty('refresh',connecting?'正在主动连接':'正在准备配对','交换公开身份后还需核对完整指纹。');
    }else if(p.sending){
        body=empty('refresh','正在等待对方','可以请求停止。已经交付的内容不能撤回。');
    }else if(p.offering&&p.remote){
        body=empty('peer','等待对方主动配对','在另一台电脑上填入 '+p.local+'，选择「主动配对」。保持本窗口在前台。');
    }else if(p.offering){
        body='<section class="panel stack"><h2>已开启配对邀请</h2><p>让对方填写本机地址并主动配对。双方都开启邀请时，请只在一端选择候选地址或填写对方地址。</p>'+
            '<div class="actions">'+p.nearby.map(ip=>btn('peerFill',ip,'peer','','data-ip="'+h(ip)+'"')).join('')+'</div>'+
            peerAddress()+'<div class="actions">'+btn('peerExchange','请求配对','arrow','primary')+'</div></section>';
    }else if(!p.paired){
        body='<section class="panel stack" id="pairSetup" data-view="'+activeView+'" data-revision="'+state.revision+'"><div class="spread"><h2>第一次配对</h2>'+btn('peerPrepare','刷新网卡','refresh','quiet')+'</div>'+
            '<div class="cols">'+peerInterface()+field('本机别名',input('peerAlias',hostName(),'对方会看到这个名字','maxlength="24" autocomplete="off"'))+'</div>'+
            peerAddress()+'<p class="small">两台电脑都选同一内网的地址。一台先选「等待对方」，另一台再选「主动配对」。主动的一端无需开放接收端口。</p>'+
            '<div class="actions">'+btn('peerWait','等待对方','peer')+btn('peerJoin','主动配对','arrow','primary')+'</div>'+
            '<details class="pair-options"><summary>其他方式 · 开放配对邀请</summary><div class="stack">'+
            '<p class="small">允许网络中的其他电脑请求配对，不限制对方地址。仍需分别核对指纹。</p>'+
            peerGrant('discovery','在所选网络发现附近的轻遥')+
            '<div class="actions">'+btn('peerInvite','开放两分钟','peer')+'</div></div></details></section>';
    }else if(p.receiving&&p.sharing?.length){
        body='<section class="panel stack"><div class="spread"><h2>允许对方切一次窗口</h2>'+badge('仅此次','good')+'</div>'+
            '<p>对方可以从以下短名里选一个窗口，切换后连接会结束。</p>'+
            p.sharing.map(w=>'<div class="line">'+tile('windows','violet')+'<b>'+h(w.label)+'</b></div>').join('')+
            '<p class="small">保持轻遥在前台。切走、锁定或停止时收回本次许可。</p></section>';
    }else if(p.receiving){
        body='<section class="panel stack"><div class="spread"><h2>正在接收</h2>'+badge('本机仍有控制权','good')+'</div>'+
            '<p id="peerPermissions" role="status">'+h(receivingPermissions(p))+'</p>'+
            (p.incoming?incomingCard(p.incoming):
                '<p class="small">保持轻遥在前台。在发送端选「仅传草稿」或「更多控制」。停止时会清空未采用的来稿。</p>')+'</section>';
    }else if(p.selected&&!p.textOnly&&p.choices?.length){
        body='<section class="panel"><div class="spread"><h2>切换「'+h(peerName())+'」的窗口</h2>'+badge('一次有效','good')+'</div>'+
            '<p class="small">对方只共享了这些短名。选择后还要核对一次，不会代替你输入按键。</p>'+
            p.choices.map((w,i)=>row('chooseWindow','windows',w.label,'在对方电脑上切到前台','data-pos="'+i+'"','violet')).join('')+'</section>';
    }else if(p.selected){
        body='<section class="panel stack"><div class="spread"><h2>'+h(peerName())+'</h2>'+badge(p.textOnly?'仅传草稿':'双向身份已核验','good')+'</div>'+
            (p.textOnly?'<p>本次连接已关闭翻页和切窗。UU 或其他软件的按键直通仍由原软件管理。</p>':'')+
            pageControls(p)+
            (p.selected.text?draftToPeer(p):'')+'</section>';
    }else{
        body='<section id="peerSetup" data-form="'+h(p.recordForm||'')+'" data-source="'+h(p.other?.print)+'" data-mine="'+h(p.mine?.print)+'" data-view="'+activeView+'" data-revision="'+state.revision+'" class="panel stack"><h2>选择方向</h2><div class="cols">'+peerInterface()+peerAddress()+'</div>'+
            '<h3>只取一份草稿</h3><p class="small">发送方先选「让对方来取」，核对文字后开放取件。收件方再选「主动收取」，无需开放接收端口。只传文字。</p>'+
            '<div class="actions">'+btn('offerOne','让对方来取','send')+btn('collectOne','主动收取','download')+'</div>'+
            '<div class="split"></div><h3>常规收发</h3>'+
            '<p class="small">常规模式下先在收件端选择权限并开启接收。发送端同时使用远控时，请选「仅传草稿」。</p>'+
            '<div class="cols">'+peerGrant('grantText','本机接收文字到收件区')+peerGrant('grantPages','允许对方切换轻遥页面')+'</div>'+
            '<div class="actions">'+btn('peerReceive','本机接收','download')+btn('peerPrepare','刷新网卡','refresh','quiet')+'</div>'+
            '<div class="split"></div><h3>连接对方</h3><div class="actions">'+btn('peerTextOnly','仅传草稿','note','primary')+btn('peerSelect','更多控制','arrow')+'</div>'+
            '<small>更多控制可按对方许可逐次申请翻页或切窗。方向键只用于本机，不会直接发送给对方。</small></section>'+
            '<section class="panel stack"><h2>临时待办</h2><p class="small">在上方填好双方地址。分享方先选任务和短名，另一方再连接。浏览不切机，不传原编号或消息。</p>'+
            (state.monitored?'<div class="actions">'+btn('offerRoster','选择本机待办','agents')+btn('readRoster','查看对方待办','peer')+'</div>':'<p class="alert">请先启用系统锁定保护。</p>')+'</section>'+
            '<section class="panel">'+row('pickWindows','windows','允许对方切一次窗口','先在本机选择窗口并起短名。单独授权，最多两分钟。','','violet')+'</section>';
    }
    const help=letterNotice();
    return head+'<div class="stack">'+status+note+(peerReady()?sentSummary(p):'')+'<div id="letterStatus" role="status" '+(help?'':'hidden')+'>'+help+'</div>'+body+'</div>';
}

let pickupRead=null;
function clearPickupRead(){
    clearTimeout(pickupRead?.timer);pickupRead=null;
}
function readingPickup(p){
    return ['collecting','receiving'].includes(p.pickup)&&windowToken(p.pickupStart);
}
function watchPickup(p){
    if(!readingPickup(p)){clearPickupRead();return;}
    if(pickupRead?.start===p.pickupStart)return;
    clearPickupRead();
    const mark=pickupRead={start:p.pickupStart};
    const left=Number.isInteger(p.remaining)&&p.remaining>=0&&p.remaining<=20?p.remaining:20;
    mark.timer=setTimeout(()=>{if(pickupRead===mark)void readPickup();},left*1000+1100);
}
async function readPickup(){
    const mark=pickupRead,view=activeView;
    const current=()=>mark&&mark===pickupRead&&mark.start===peers.pickupStart&&view===activeView&&
        letterHere()&&!dom.dialog.open&&readingPickup(peers);
    if(!current()||mark.busy)return;
    mark.busy=true;
    const data=await peerApi('state').catch(()=>null);
    mark.busy=false;
    if(!current())return;
    if(data?.type==='peer'&&numberStamp(data.observation)>lastPeerRead)peerState(data);
    else{
        mark.unknown=true;
        render();
    }
}
function pickupPanel(p){
    const heading=pickupLabels[p.pickup];
    if(!heading)return empty('lock','未确认本轮状态','请停止连接后重新核对。');
    const copy={
        choose:'可选全文或只交出一段。下一步会显示收件电脑和原文，确认后才开放取件。',
        opening:'请等待本机就绪。如果提示没有更新，请点「重新核对」。',
        waiting:'请在对方电脑点「主动收取」。时间从预览开始算，编辑草稿或切走窗口会停止等待。',
        delivering:'已交出本次文字。收件结果不明时请到对方电脑核对。',
        collecting:'仅向已核对的电脑请求一份文字。收件前请保持本窗口在前台。',
        receiving:'身份已核对。只接收这一份，不会自动写入本机草稿。',
        inbox:'本轮已停止收取。采用或丢弃后结束，失焦时清空未采用内容。'
    };
    const review=p.pickup==='choose'?draftToPeer(p):p.pickup==='inbox'&&p.incoming?incomingCard(p.incoming):'';
    const read=readingPickup(p)?'<div class="actions">'+btn('checkPickup','重新核对收件区','refresh')+'</div>':'';
    const unknown=read&&pickupRead?.start===p.pickupStart&&pickupRead.unknown;
    return '<section class="panel stack"><div class="spread"><h2>'+h(unknown?'收件结果未知':heading)+'</h2>'+badge('只传一份')+'</div>'+
        '<p>'+h(unknown?'请重新核对本机收件区，不会向对方再次请求。停止会清空未采用的来稿。':copy[p.pickup])+'</p>'+read+review+'</section>';
}
function pickupFields(){
    const route=routes();
    if(!$('#peerSetup')||!peers.paired||peerActive()||!route.local||!route.remote||
        route.local===route.remote||!peers.other?.name||![route.fingerprint,peers.mine?.print].every(x=>typeof x==='string'&&/^[A-F0-9]{64}$/.test(x)))return null;
    return {...route,name:peers.other.name,mine:peers.mine.print};
}
function oneDraft(action){
    const args=pickupFields(),offer=action==='offer';
    if(!args)throw Error('请核对配对身份和双方地址，先停止其他连接');
    if(offer&&!state.draft.trim())throw Error('请先在语音页准备一份草稿');
    return peerApproval(action,args,offer?'让对方来取一份':'主动收取一份',
        fingerprint(offer?'收件电脑':'发送电脑',peers.other)+
        '<p>'+h(args.local)+(offer?' → ':' ← ')+h(args.remote)+'</p>'+
        (offer?'<p>先准备这一份文字。核对原文并确认后才开放取件，最多等到原预览的 45 秒期限。</p>':
        '<p>请确认对方已在等待。本机只主动连接，不开放端口。收件后仍需确认才能放入本机草稿。</p>')+
        '<p class="small">仅此次文字，不发按键或声音。保持两端在前台，任何一端中断都不自动重试。</p>',
        offer?'核对草稿':'只收这一份');
}
const routes=()=>({local:selectedNetwork('peerLocal',cards),remote:$('#peerAddress')?.value.trim(),fingerprint:peers.other?.print});
function pairProof(p,shown,agreed){
    if(!agreed||!p.candidate||!p.offering||!p.local||!p.remote||shown.length!==2||
        ![p.mine,p.other].every((c,i)=>typeof c?.print==='string'&&/^[0-9A-F]{64}$/.test(c.print)&&c.print===shown[i]))return null;
    return {local:p.local,remote:p.remote,mine:p.mine.print,fingerprint:p.other.print};
}
function pairingFields(action,mode){
    if(action==='trust')return pairProof(peers,$$('#pairCards .fingerprint').map(el=>el.textContent),$('#printsAgree')?.checked);
    const remote=$('#peerAddress')?.value.trim();
    if(action==='exchange')return peers.offering&&!peers.candidate&&!peers.remote?{remote}:null;
    if(!$('#pairSetup')||peers.offering||peers.paired)return null;
    const entry={local:selectedNetwork('peerLocal',cards),name:$('#peerAlias')?.value.trim()};
    if(!entry.local)return null;
    if(action==='invite')return $('#pairSetup details')?.open?{...entry,discover:$('#discovery')?.checked}:null;
    return action==='pair'&&['wait','join'].includes(mode)?{...entry,remote,mode}:null;
}
function directPair(mode){
    const args=pairingFields('pair',mode);
    if(!args?.local||!args.remote||args.local===args.remote||!args.name)throw Error('请核对两台电脑的不同内网地址和本机别名');
    const wait=mode==='wait',title=wait?'等待对方配对':'主动配对';
    return peerApproval('pair',args,title,
        '<p>本机 '+h(args.name)+' · '+h(args.local)+'</p><p>对方 '+h(args.remote)+'</p>'+
        (wait?'<p>本机仅等待这个地址。请等本机显示「等待对方主动配对」后，在另一台电脑点「主动配对」。</p>':
            '<p>请先确认对方已在等待。本机只主动连接一次，不开放接收端口。</p>')+
        '<p class="small">仅交换别名与公开证书。两分钟内还要核对指纹，离开双机页或失焦即停。</p>',
        wait?'等待两分钟':'交换公开身份');
}
async function peerApproval(action,params,heading,body,accept,danger=false){
    if(peerStartPending||connectionPending)throw Error('正在核对上一步的结果，请稍候');
    if(requestingReview||peerReview)return;
    requestingReview++;
    try{await preparePeerReview(action,params,heading,body,accept,danger);}
    finally{requestingReview--;}
}
function sameConnection(action,params){
    const route=routes();
    if(!peerReady()||peerActive()||!$('#peerSetup')||!peers.paired||!route.local||!route.remote||
        !route.fingerprint||!['local','remote','fingerprint'].every(k=>route[k]===params[k]))return false;
    if(action==='select'||params.windows)return true;
    return params.text===$('#grantText')?.checked&&params.pages===$('#grantPages')?.checked;
}
async function preparePeerReview(action,params,heading,body,accept,danger){
    const view=activeView,rev=state.revision,focus=focusCycle,prior=dialogCommit,ctx=contextVersion;
    const pairing=['invite','pair','exchange','trust'].includes(action);
    const pickup=action==='offer'||action==='collect';
    const connection=action==='receive'||action==='select';
    const sameWindow=()=>action!=='focus'||(!peers.textOnly&&peers.selected&&!peers.sending&&peers.control===params.control&&
        peers.choices?.some(w=>w.ticket===params.ticket&&w.label===params.label));
    const sameScreen=()=>page==='peer'&&view===activeView&&rev===state.revision&&ctx===contextVersion&&!state.private&&!state.locked&&peerForeground();
    const valid=()=>sameScreen()&&sameWindow()&&
        (!pairing||peerReady()&&sameOpening(params,pairingFields(action,params.mode)))&&
        (!pickup||peerReady()&&sameOpening(params,pickupFields()))&&
        (!connection||sameConnection(action,params))&&
        (action!=='forget'||!peerActive()&&sameOpening(params.record,reviewedPair()))&&
        (action!=='page'||pageAllowed(peers,params.control)&&params.fingerprint===peers.other?.print);
    const p=await peerApi('review',{action:'peer_'+action,params});
    if(!p.grant||!valid()||focus!==focusCycle||prior!==dialogCommit){
        await peerApi('cancel_review',{grant:p.grant});return;
    }
    if(action==='receive'&&params.windows)sharingList=null;
    peerReview=p.grant;
    const windowReview=pairing||pickup||action==='focus';
    const review=windowReview||connection||action==='forget';
    const details=connection?fingerprint('已配对的电脑',peers.other)+
        '<p>本机 '+h(params.local)+(action==='receive'?' ← ':' → ')+h(peerName())+' · '+h(params.remote)+'</p>'+body:body;
    confirmDialog(heading,review?'<div class="stack" id="peerWindowReview">'+details+'</div>':body,accept,async()=>{
        if(peerReview!==p.grant||!dom.dialog.open||!valid()||(review&&$('#peerWindowReview')?.innerHTML!==shown))throw Error('地址、许可或预览已变化，请重新核对');
        peerReview='';dismiss();
        if(action==='forget'){
            retiredRecord=params.record.id;render();
            await peerDo(action,{grant:p.grant,confirmed:true});
        }else if(connection)await startConnection(action,params,p.grant);
        else if(windowReview)await startPeerAction(action,p.grant,view);
        else await peerDo(action,{grant:p.grant,confirmed:true});
    },danger);
    const shown=$('#peerWindowReview')?.innerHTML;
    dom.dialog.querySelector('[data-action="dismiss"]')?.focus();
}
function readSamePair(before,after){
    if(!before.candidate||before.paired||!before.offering||!after?.checked||!after.paired||
        after.pairUnconfirmed!==false||peerSession(after)||!before.local||!before.remote||
        after.local!==before.local||after.remote!==before.remote)return false;
    return ['mine','other'].every(key=>/^[0-9A-F]{64}$/.test(before[key]?.print)&&before[key].print===after[key]?.print);
}
async function startPeerAction(action,mark,view,send=peerApi){
    const before=peers;
    peerStartPending=mark;
    try{
        const result=await send(action,{grant:mark,confirmed:true});
        if(currentPeerStart(mark,view)){peerStartPending=null;peerState(result);}
    }catch(e){
        if(!currentPeerStart(mark,view))return;
        const snapshot=await send('state').catch(()=>null);
        if(!currentPeerStart(mark,view))return;
        peerStartPending=null;peerState(snapshot);
        if(action==='trust'&&snapshot===peers&&readSamePair(before,snapshot)){
            notify('已读到这组配对，接收仍然关闭。请核对另一端。');return;
        }
        if(snapshot?.pairStart!==mark&&snapshot?.pickupStart!==mark&&!dom.dialog.open)throw e;
    }finally{if(peerStartPending===mark)peerStartPending=null;}
}
function releaseWindowList(){
    if(!sharingList)return;
    const list=sharingList.stamp;
    sharingList=null;
    peerApi('release_windows',{list}).catch(()=>{});
}
function sharedWindowDetails(windows,labels){
    return windows.map(w=>'<div class="panel inset"><b>'+h(w.label)+'</b><p class="small limit" tabindex="0">本机对应 '+h(labels[w.id])+'</p></div>').join('');
}
async function pickWindows(){
    const route=routes(),view=activeView,ctx=contextVersion,revision=state.revision;
    if(!route.local||!route.remote||!route.fingerprint)throw Error('请先核对两端的地址和配对');
    if(peerActive()||sharingList)throw Error('请先停止当前连接');
    const inventory=await peerApi('windows',{confirmed:true});
    const valid=()=>page==='peer'&&activeView===view&&contextVersion===ctx&&state.revision===revision&&peerReady()&&document.hasFocus();
    if(!valid()||dom.dialog.open){await peerApi('release_windows',{list:inventory.list});return;}
    const candidates=distinctWindows(inventory.items);
    if(!candidates.length){
        await peerApi('release_windows',{list:inventory.list});
        throw Error('没有可区分的普通窗口，请先调整重名标题');
    }
    const local=sharingList={stamp:inventory.list};
    const labels=Object.fromEntries(candidates.map(w=>[w.id,w.app+' · '+w.title]));
    const slots=['A','B','C'].map((tag,i)=>
        '<div class="window-slot">'+field('本机窗口 '+tag,select('slot'+i,{'':'不共享',...labels},''))+
        field('对方看到的短名',input('alias'+i,'窗口 '+tag,'不含隐私','maxlength="24" autocomplete="off"'))+'</div>').join('');
    confirmDialog('选择本机窗口','<p>90 秒内选择一到三个普通窗口。同应用同标题、私密、最小化或无法核对的窗口不能使用。</p>'+
        slots+'<p class="small">窗口标题只留在本机。请使用与内容无关的简短名字，例如「演示」或「窗口 A」。</p>',
        '核对共享范围',async()=>{
            if(!valid()||sharingList!==local)throw Error('窗口清单已过期');
            const windows=[0,1,2].map(i=>({id:$('#slot'+i).value,label:$('#alias'+i).value.trim()})).filter(v=>v.id);
            if(!windows.length)throw Error('请至少选一个窗口');
            for(const i of [0,1,2]){
                const box=$('#slot'+i);
                if(box.value&&!matchesWindowOption(box,labels))
                    throw Error('窗口名称已变化，请重新选择');
            }
            const names=windows.map(w=>shareLabel(w.label,60));
            if(names.some(v=>!v)||new Set(windows.map(w=>w.id)).size!==windows.length||
                new Set(names).size!==windows.length)throw Error('请选择不同窗口，填写容易区分的短名。限 24 字、60 字节。');
            const details=sharedWindowDetails(windows,labels);
            const body='<p>「'+h(peerName())+'」可在两分钟内选其中一个窗口。轻遥会向系统请求置顶它，一次后停止。</p>'+
                details+'<p class="alert">窗口内容可能出现在本机屏幕上。只给对方发送短名和临时编号，不发送标题、文件路径或画面。本次不接收文字和翻页。</p>';
            await peerApproval('receive',{...route,list:inventory.list,windows},'允许对方切一次窗口',body,'仅允许这一次',true);
        });
}
function chooseSharedWindow(b){
    const target=shownWindow(b,peers.choices);
    if(!target||peers.textOnly||!peers.selected||!peers.control||peers.sending||page!=='peer'||dom.dialog.open)return;
    const body='<p>将请求在「'+h(peerName())+'」切到以下窗口。</p><div class="tip"><b>'+h(target.label)+'</b></div>'+
        '<p class="small">请先关闭其他远程桌面的同键直通。不会发送按键或文字，操作后回到本机。结果须在对方屏幕核对。</p>';
    return peerApproval('focus',{ticket:target.ticket,label:target.label,control:peers.control},'核对一次切窗',body,'请求切窗',true);
}
function paired(action,textOnly=false){
    const route=routes(),receive=action==='receive';
    if(!route.local||!route.remote)throw Error('请先核对双方地址');
    const grants=receive?{text:$('#grantText').checked,pages:$('#grantPages').checked}:{textOnly};
    if(receive&&!grants.text&&!grants.pages)throw Error('请先勾选本机要接收的内容');
    const body=receive?'<p>本次允许 '+[grants.text?'接收文字草稿':'',grants.pages?'轻遥页面切换':''].filter(Boolean).join('、')+'</p>'+
        '<p class="small">最多 15 分钟。失焦、锁定或停止会清除未采用的来稿。对方无法替你点击按钮或批准请求。</p>':
        textOnly?'<p>只允许传送单独确认的文字，不发送按键，也不能请求翻页或切窗。对方未允许收件时会停止。</p>':
        '<p>按对方授权，可核对文字或逐次请求切页、切窗。连接本身不发操作。使用 UU 时请返回选择「仅传草稿」。</p>';
    return peerApproval(action,{...route,...grants},receive?'本机接收':textOnly?'仅传草稿':'连接并核对权限',body,receive?'开启接收':'核对并连接');
}
function samePageReceiver(p,confirmed){
    return p?.type==='peer'&&numberStamp(p.observation)>0n&&p.checked&&p.paired&&
        windowToken(confirmed.connectionStart)&&p.connectionStart===confirmed.connectionStart&&
        p.local===confirmed.local&&p.remote===confirmed.remote&&p.other?.print===confirmed.fingerprint&&
        p.receiving?.pages===true&&p.receiving.text===confirmed.text;
}
function validPageReply(result,elapsed){
    return !!result&&['next','previous'].includes(result.direction)&&Number.isInteger(result.remaining)&&
        result.remaining>0&&result.remaining<=1250&&Number.isFinite(elapsed)&&elapsed>=0&&elapsed<result.remaining;
}
async function peerNavigate(token){
    const lease=pageReception,target=document.activeElement,focus=focusCycle,context=contextVersion;
    const view=activeView,v=peerVersion,start=performance.now();
    const usable=()=>lease&&lease===pageReception&&lease.epoch===receiveEpoch&&lease.rev===state?.revision&&
        lease.ctx===context&&contextVersion===context&&activeView===view&&peerVersion===v&&focus===focusCycle&&
        peerReady()&&samePageReceiver(peers,lease.params)&&!dom.dialog.open&&document.hasFocus()&&!document.hidden&&
        target===document.activeElement&&!target.matches('textarea,input,select,[contenteditable]')&&!pressed&&!pendingTap;
    if(!usable())return;
    let result;
    try{result=await peerApi('accept_page',{token});}catch(e){if(usable())throw e;return;}
    if(!usable()||!validPageReply(result,performance.now()-start))return;
    const list=['home','remote','peer','settings'];
    const current=list.indexOf(page);
    go(current<0?'home':list[(current+list.length+(result.direction==='next'?1:-1))%list.length]);
}
// Raw arrows are never a cross-machine action. Send only the semantic
// direction after a separate, single-use review on this foreground view.
function pageAllowed(p,control){
    return p.textOnly===false&&p.selected?.pages===true&&!p.sending&&!!control&&p.control===control&&!!p.other?.print;
}
function pageControls(p){
    if(!pageAllowed(p,p.control))return '';
    const tag=' data-control="'+h(p.control)+'"';
    return '<h3>切换对方的轻遥页面</h3>'+
        '<p class="small">先选方向，再确认一次。左右键在本机移动焦点。未确认远程桌面已停止直通时，请勿用同一把遥控器操作。</p>'+
        '<div class="actions">'+btn('sendPage','上一页','left','','data-dir="previous"'+tag)+btn('sendPage','下一页','right','','data-dir="next"'+tag)+'</div>';
}
function sendPage(button){
    const direction=button.dataset.dir,control=button.dataset.control;
    if(!button.isConnected||!pageAllowed(peers,control)||page!=='peer'||dom.dialog.open||
        !peerReady()||!document.hasFocus()||!['previous','next'].includes(direction))return;
    const title=direction==='next'?'下一页':'上一页';
    return peerApproval('page',{direction,control,fingerprint:peers.other.print},'核对一次翻页',
        '<p>请求「'+h(peerName())+'」的轻遥切到<b>'+title+'</b>。</p>'+
        '<p class="small">只切轻遥页面，不发送系统按键。请先确认没有远程软件同时直通这些按键。接收端仍可拒绝，未确认结果不会补发。</p>',
        '请求'+title);
}
function peerActions(){
    return {
        allowLan:()=>confirmDialog('允许局域网处理','<p>将处理范围从仅本机扩大到局域网。仍需单独选择网卡、配对和授权。已配置的局域网服务也可在你确认后使用。</p>','允许局域网',()=>update({boundary:'lan'})),
        peerPrepare:()=>inspectRecord('prepare'),checkConnection,
        ...rosterActions(),
        peerStop:async()=>{
            if(connectionPending)return stopConnectionStart();
            if(taskLink)return stopTaskLink();
            if(peers.incoming)return stopIncoming();
            peerStartPending=null;cancelTransfer();await peerDo('stop');
        },
        peerForget:reviewPairRemoval,
        peerRecord:()=>inspectRecord('record'),
        peerWait:()=>directPair('wait'),peerJoin:()=>directPair('join'),
        peerInvite:()=>{
            const data=pairingFields('invite');
            if(!data)throw Error('请先选择本机内网地址，再核对邀请范围');
            return peerApproval('invite',data,'开放配对邀请','<p>'+h(data.name)+' · '+h(data.local)+'</p><p>两分钟内允许所选网络中的其他电脑交换公开身份，不限对方地址。'+(data.discover?'会广播临时发现信息。':'没有开启附近发现。')+'</p>','开放两分钟');
        },
        peerFill:b=>{$('#peerAddress').value=b.dataset.ip;$('#peerAddress').focus();},
        peerExchange:()=>{
            const data=pairingFields('exchange');
            if(!data?.remote)throw Error('请先填写对方地址');
            return peerApproval('exchange',data,'请求配对','<p>与 '+h(data.remote)+' 交换公开证书和设备别名。核对前不会授予控制权限。</p>','交换身份');
        },
        peerTrust:()=>{
            const proof=pairingFields('trust');
            if(!proof)throw Error('请核对两组完整指纹');
            return peerApproval('trust',proof,'保存配对',fingerprint('本机 · '+proof.local,peers.mine)+fingerprint('对方 · '+proof.remote,peers.other)+
                '<p>仅保存身份。传文字、翻页还要单独授权。</p>','保存到系统凭据库');
        },
        pickWindows,chooseWindow:chooseSharedWindow,
        offerOne:()=>oneDraft('offer'),collectOne:()=>oneDraft('collect'),checkPickup:readPickup,
        peerReceive:()=>paired('receive'),
        peerTextOnly:()=>paired('select',true),peerSelect:()=>paired('select',false),
        sendPage,
        peerPreview:sendFromDraft,checkSend,
        refreshLetter:checkLetter,peerAdopt:b=>reviewLetter(b,true),peerDiscard:b=>reviewLetter(b,false)
    };
}
