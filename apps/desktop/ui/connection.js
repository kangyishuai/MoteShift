// An ordinary connection spends one local review. If its reply is lost,
// request only the host's current state. That read cannot arm page control.
let connectionPending=null;

function connectionPanel(){
    const c=connectionPending;
    const heading=c.unknown?(c.stopping?'停止结果未确认':'连接结果未确认'):
        c.stopping?'正在停止连接':c.reading?'正在核对本机状态':'正在核对本次连接';
    const detail=c.unknown?'只查询本机的连接状态，不会重新连接。仍不确定时请使用急停。':
        '请稍候。本次确认只使用一次。停止时会清除尚未采用的来稿。';
    return '<section id="connectionPending" class="panel stack" role="status"><h2>'+heading+'</h2>'+
        '<p>'+detail+'</p>'+(c.unknown?'<div class="actions">'+
            btn('checkConnection','重新核对连接','refresh','primary')+'</div>':'')+'</section>';
}
function connectionMatches(c,info){
    const p=c.params;
    if(!info||info.type!=='peer'||!info.checked||!info.paired||info.connectionStart!==c.id||
        info.local!==p.local||info.remote!==p.remote||info.other?.print!==p.fingerprint||
        info.mine?.print!==c.mine||info.offering||info.roster||info.pickup)return false;
    if(c.action==='select')return info.textOnly===p.textOnly&&!info.receiving&&!!(info.selected||info.sending);
    if(!info.receiving||info.selected||info.sending)return false;
    if(p.windows)return !info.receiving.text&&!info.receiving.pages&&Array.isArray(info.sharing)&&
        p.windows.length===info.sharing.length&&p.windows.every((w,i)=>w.label===info.sharing[i].label);
    return !info.sharing?.length&&info.receiving.text===p.text&&info.receiving.pages===p.pages;
}
function observedConnection(info){
    const c=connectionPending;
    if(!c||!peerSession(info))return true;
    if(c.stopping||!peerReady()||!peerForeground()||!connectionMatches(c,info))return false;
    connectionPending=null;
    return true;
}
function sameRequest(c){
    return connectionPending===c||!connectionPending&&peers.connectionStart===c.id;
}
function paintConnection(){
    if(page==='peer'&&state&&!state.locked&&!state.private)render();
    else if(state&&!state.locked&&!state.private){
        renderRail();
        $('#peerBanner')?.remove();
        dom.page.querySelector('.wrap')?.insertAdjacentHTML('afterbegin',peerBanner());
    }
}
function applyConnectionStatus(c,reply){
    const stamp=numberStamp(reply?.observation);
    if(reply?.type!=='peer'||stamp==null||stamp<=c.after||!sameRequest(c))return false;
    const current=stamp>lastPeerRead?reply:peers;
    if(current!==reply&&numberStamp(current.observation)!==lastPeerRead)return false;
    if(peerSession(current)){
        if(c.stopping||!peerReady()||!connectionMatches(c,current))return false;
    }else{
        if(typeof current.checked!=='boolean'||current.sending!==false||current.offering!==false||
            ['connectionStart','incoming','receiving','selected','pickup','roster'].some(k=>current[k]!==null))return false;
        if(connectionPending===c)connectionPending=null;
    }
    if(current===reply)peerState(reply);
    else if(!connectionPending)paintConnection();
    return !connectionPending;
}
async function readConnection(c,stopping){
    if(!sameRequest(c)||c.stopping!==stopping||c.reading)return;
    c.reading=true;c.unknown=false;
    if(connectionPending===c)paintConnection();
    const reply=await peerApi('state').catch(()=>null);
    if(!sameRequest(c)||c.stopping!==stopping)return;
    c.reading=false;
    if(!applyConnectionStatus(c,reply)&&connectionPending===c){
        c.unknown=true;paintConnection();
    }
}
async function checkConnection(){
    const c=connectionPending;
    // A local status check must remain available after LAN permission is withdrawn.
    if(c?.unknown&&page==='peer'&&state&&!state.locked&&!state.private&&peerForeground()&&!dom.dialog.open)
        await readConnection(c,c.stopping);
}
async function stopConnectionStart(){
    const c=connectionPending;
    if(!c||c.stopping)return;
    c.stopping=true;c.unknown=false;c.reading=false;c.after=lastPeerRead;
    revokePageReception();paintConnection();
    const reply=await peerApi('stop').catch(()=>null);
    if(connectionPending===c&&!applyConnectionStatus(c,reply))await readConnection(c,true);
}
async function startConnection(action,params,id){
    if(connectionPending||!windowToken(id))throw Error('本次连接未确认，请重新核对');
    revokePageReception();
    const epoch=receiveEpoch,view=activeView,ctx=contextVersion,rev=state.revision;
    const c=connectionPending={action,params,id,mine:peers.mine?.print,after:lastPeerRead,
        reading:false,unknown:false,stopping:false};
    paintConnection();
    let reply;
    try{reply=await peerApi(action,{grant:id,confirmed:true});}
    catch(e){
        if(c.stopping||!sameRequest(c))return;
        await readConnection(c,false);
        if(c.stopping||connectionPending||!peerForeground()||view!==activeView||ctx!==contextVersion)return;
        if(connectionMatches(c,peers)){
            if(params.pages&&!pageReception)notify((peers.incoming?'请先处理来稿。':'已开启接收，翻页未确认。')+
                '如需翻页，请停止本轮再单独授权。',true);
        }else if(!peerSession())throw e;
        return;
    }
    if(c.stopping||!sameRequest(c))return;
    if(!applyConnectionStatus(c,reply)){
        await readConnection(c,false);return;
    }
    if(!params.pages||epoch!==receiveEpoch||view!==activeView||ctx!==contextVersion||
        rev!==state.revision||page!=='peer'||!peerReady()||!peerForeground())return;
    const proof={...params,connectionStart:id};
    // The direct reply and the latest host event must agree. A newer
    // incoming draft can already have replaced the setup form.
    if(samePageReceiver(reply,proof)&&samePageReceiver(peers,proof)){
        pageReception={epoch,rev,ctx,params:proof};paintPermissions();
    }
}
