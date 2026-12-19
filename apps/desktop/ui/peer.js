// No network side effects on entry. The Rust host owns the active target,
// receipts and scoped credentials. No untrusted text becomes an action.
let sharingList=null,windowGrantPending=null;
let peers={},cards=[],peerTimer,peerDeadline=0,peerConfirm='',peerPress=null,peerReview='',peerVersion=0;
const peerActive=()=>peers.offering||peers.receiving||peers.selected||peers.sending;
const peerName=()=>peers.other?.name||'另一台电脑';
const peerSummary=()=>peers.selected?(page==='peer'&&peers.selected.pages?'翻页目标 '+peerName():'本机操作 · 已连接 '+peerName()):peers.receiving?'正接收 '+peerName():peers.sending?'正在连接':peers.offering?'配对中':'仅控制本机';
function peerClear(){
    sharingList=null;windowGrantPending=null;peers={};cards=[];peerReview="";peerVersion++;clearTimeout(peerTimer);peerPress=null;peerConfirm='';
}
function peerReady(){
    return state&&!state.locked&&!state.private&&state.preferences.boundary!=='local';
}
function peerState(info){
    if(!info||info.type!=='peer'||!state||state.locked||state.private)return;
    if(info.interfaces)cards=info.interfaces;
    if(sharingList&&!info.listing){sharingList=null;dismiss();}
    if(!info.checked)cards=[];
    if((!info.selected||info.previewing===false)&&peerConfirm){peerConfirm='';dismiss();}
    if(info.reviewing===false&&peerReview){peerReview='';dismiss();}
    const old=peers;
    peerVersion++;
    peers=info;peerPress=null;
    clearTimeout(peerTimer);
    if(info.remaining!=null){
        peerDeadline=performance.now()+info.remaining*1000;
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
    if(page==='peer'||!peerActive()||!peerReady())return '';
    return '<div class="spread route-banner" id="peerBanner"><div>'+icon('peer',18)+' '+h(peerSummary())+
        (peers.incoming?' · 有新来稿':'')+'</div><div class="actions">'+jump('peer','查看')+btn('peerStop','停止','stop','quiet')+'</div></div>';
}
const peerApi=(kind,data={})=>api('peer_'+kind,{revision:state.revision,...data});
async function peerDo(kind,data={}){
    try{const result=await peerApi(kind,data);peerState(result);return result;}
    catch(e){peerState(await peerApi('state').catch(()=>null));throw e;}
}
function peerGrant(id,text,defaultOn=false){
    return '<label class="peer-check"><input type="checkbox" id="'+id+'" '+(defaultOn?'checked':'')+'><span>'+h(text)+'</span></label>';
}
function peerInterface(){
    return field('本机网络地址',select('peerLocal',Object.fromEntries(cards.map(ip=>[ip,ip])),peers.local||cards[0]));
}
const peerAddress=()=>field('对方的内网地址',input('peerAddress',peers.remote||'','例如 192.168.1.20','autocomplete="off" spellcheck="false"'));
const fingerprint=(title,c)=>'<section class="panel inset"><div class="spread"><h3>'+h(title)+'</h3>'+badge(c.name)+'</div>'+
    '<code class="fingerprint">'+(c.print?.match(/.{1,4}/g)||[]).map(x=>'<span>'+h(x)+'</span>').join('')+'</code></section>';
function peer(){
    const p=peers;
    const head=title('双机互联','遥控器留在手边，连接另一台电脑上的轻遥。',
        peerActive()?btn('peerStop',p.selected?'返回本机并停止':'停止连接','stop','danger'):'');
    if(state.private)return head+empty('lock','隐私模式已开启','退出隐私模式后再连接其他电脑。');
    const status='<div class="peer-route panel"><div class="line">'+tile('peer')+'<div><h2>'+h(p.mine?.name||hostName())+
        '</h2><p class="small">'+h(p.local||'本机')+'</p></div></div><div class="peer-track"><i></i>'+icon(p.selected||p.receiving?'check':'arrow',20)+
        '<i></i></div><div class="line">'+tile('windows','violet')+'<div><h2>'+h(peerName())+'</h2><p class="small">'+h(p.remote||(p.paired?'已配对':'等待确认'))+
        '</p></div></div></div>';
    const access=p.checked&&p.paired?btn('peerForget','移除配对','trash','quiet'):'';
    const note='<div class="spread"><p class="small" role="status">'+h(p.status||'双机功能默认关闭。')+'</p>'+
        (p.remaining!=null?'<span class="small" id="peerTime">剩余 '+h(p.remaining)+' 秒</span>':access)+'</div>';
    let body;
    if(!peerReady()){
        body='<section class="panel stack"><div class="line">'+tile('lock')+'<h2>当前仅在本机处理</h2></div>'+
            '<p>两台电脑打开轻遥，使用可信的内网。先允许局域网处理，再由你选择是否打开配对。</p>'+
            '<div class="actions">'+btn('allowLan','允许局域网处理','peer','primary')+'</div></section>';
    }else if(!p.checked||!cards.length){
        body='<section class="panel stack"><h2>准备两台电脑</h2><p>查看这台电脑可用的内网地址和系统保管的配对记录。不会打开端口或自动连接。</p>'+
            (p.checked?'<p class="alert">没有找到可用的内网 IPv4 地址。请检查连接后再试。</p>':'')+
            '<div class="actions">'+btn('peerPrepare',p.checked?'重新检查':'检查本机','refresh','primary')+
            (!p.checked?btn('peerForget','清除失效配对','trash','quiet'):'')+'</div></section>';
    }else if(p.candidate){
        body='<section class="panel stack"><h2>两台电脑上的指纹要一一对应</h2>'+
            '<p>本机指纹应与另一台屏幕中的对方指纹相同。请核对两组完整数字和字母，名称相同也要核对。</p>'+
            '<div class="cols">'+fingerprint('本机',p.mine)+fingerprint('对方',p.other)+'</div>'+
            peerGrant('printsAgree','已当面对照两组完整指纹，确认是这台电脑')+
            '<div class="actions">'+btn('peerStop','不匹配，停止')+btn('peerTrust','确认配对','check','primary','disabled')+'</div></section>';
    }else if(p.sending){
        body=empty('refresh','正在等待对方','可以请求停止。已经交付的内容不能撤回。');
    }else if(p.offering){
        body='<section class="panel stack"><h2>只需在一端发起连接</h2><p>在两边开启配对。选择下方的候选地址，或填写另一台屏幕上的本机网络地址。</p>'+
            '<div class="actions">'+p.nearby.map(ip=>btn('peerFill',ip,'peer','','data-ip="'+h(ip)+'"')).join('')+'</div>'+
            peerAddress()+'<div class="actions">'+btn('peerExchange','请求配对','arrow','primary')+'</div></section>';
    }else if(!p.paired){
        body='<section class="panel stack"><h2>第一次配对</h2><div class="cols">'+peerInterface()+
            field('本机别名',input('peerAlias',hostName(),'给自己看的名字','maxlength="24" autocomplete="off"'))+'</div>'+
            peerGrant('discovery','在所选网络发现附近的轻遥，关闭后可以手动填地址')+
            '<p class="small">对方会看到别名和公开证书。配对窗口最多开放 2 分钟，离开窗口自动关闭。</p>'+
            '<div class="actions">'+btn('peerInvite','开启配对','peer','primary')+btn('peerPrepare','刷新网卡','refresh','quiet')+'</div></section>';
    }else if(p.receiving&&p.sharing?.length){
        body='<section class="panel stack"><div class="spread"><h2>允许对方切一次窗口</h2>'+badge('仅此次','good')+'</div>'+
            '<p>对方可以从以下短名里选一个窗口，切换后连接会结束。</p>'+
            p.sharing.map(w=>'<div class="line">'+tile('windows','violet')+'<b>'+h(w.label)+'</b></div>').join('')+
            '<p class="small">保持轻遥在前台。切走、锁定或停止时收回本次许可。</p></section>';
    }else if(p.receiving){
        body='<section class="panel stack"><div class="spread"><h2>正在接收</h2>'+badge('本机仍有控制权','good')+'</div>'+
            '<p>'+h([p.receiving.text?'接收文字草稿':'',p.receiving.pages?'允许轻遥页面切换':''].filter(Boolean).join(' · '))+'</p>'+
            (p.incoming?'<div class="panel inset"><h3>来自 '+h(peerName())+' 的文字</h3><p class="limit">'+h(p.incoming.text)+'</p></div>'+
                '<div class="actions">'+btn('peerDiscard','丢弃')+btn('peerAdopt','放入本机草稿','note','primary')+'</div>':
                '<p class="small">保持轻遥在前台。在对方电脑点击「控制对方」。停止时会清空未采用的来稿。</p>')+'</section>';
    }else if(p.selected&&p.choices?.length){
        body='<section class="panel"><div class="spread"><h2>切换「'+h(peerName())+'」的窗口</h2>'+badge('一次有效','good')+'</div>'+
            '<p class="small">对方只共享了这些短名。选择后还要核对一次，不会代替你输入按键。</p>'+
            p.choices.map((w,i)=>row('chooseWindow','windows',w.label,'在对方电脑上切到前台','data-pos="'+i+'"','violet')).join('')+'</section>';
    }else if(p.selected){
        body='<section class="panel stack"><div class="spread"><h2>控制 '+h(peerName())+'</h2>'+badge('双向身份已核验','good')+'</div>'+
            (p.selected.pages?'<p>在此页轻按 ← 或 →，只在对方的轻遥里切页。请确保没有同时直通按键到远程桌面。</p>'+
                '<div class="actions">'+btn('sendPage','上一页','left','','data-dir="previous"')+btn('sendPage','下一页','right','','data-dir="next"')+'</div>':'')+
            (p.selected.text?'<div class="split"></div><div class="spread"><h3>当前草稿</h3>'+jump('voice','编辑')+'</div><p class="limit">'+
                h(state.draft||'暂无文字，先准备草稿。')+'</p><div class="actions">'+btn('peerPreview','核对并传送','send','primary',state.draft.trim()?'':'disabled')+'</div>':'')+'</section>';
    }else{
        body='<section class="panel stack"><h2>选择方向</h2><div class="cols">'+peerInterface()+peerAddress()+'</div>'+
            '<p class="small">先在接收端开放需要的权限。再在遥控器旁的电脑点击「控制对方」。</p>'+
            '<div class="cols">'+peerGrant('grantText','本机接收文字到收件区')+peerGrant('grantPages','允许对方切换轻遥页面')+'</div>'+
            '<div class="actions">'+btn('peerReceive','本机接收','download')+btn('peerSelect','控制对方','arrow','primary')+btn('peerPrepare','刷新网卡','refresh','quiet')+'</div></section>'+
            '<section class="panel">'+row('pickWindows','windows','允许对方切一次窗口','先在本机选择窗口并起短名。单独授权，最多两分钟。','','violet')+'</section>';
    }
    return head+'<div class="stack">'+status+note+body+'</div>';
}

const routes=()=>({local:$('#peerLocal')?.value,remote:$('#peerAddress')?.value.trim(),fingerprint:peers.other?.print});
async function peerApproval(action,params,heading,body,accept,danger=false){
    const view=activeView,rev=state.revision,focus=focusCycle,prior=dialogCommit;
    const p=await peerApi('review',{action:'peer_'+action,params});
    if(!p.grant||view!==activeView||rev!==state.revision||focus!==focusCycle||prior!==dialogCommit||state.private||state.locked||!document.hasFocus()){
        await peerApi('cancel_review',{grant:p.grant});return;
    }
    if(action==='receive'&&params.windows)sharingList=null;
    peerReview=p.grant;
    confirmDialog(heading,body,accept,async()=>{
        if(peerReview!==p.grant)throw Error('许可已过期，请重新操作');
        peerReview='';dismiss();
        if((action==='receive'&&params.windows)||action==='focus'){
            const mark=p.grant;
            windowGrantPending=mark;
            try{
                const result=await peerApi(action,{grant:mark,confirmed:true});
                if(windowGrantPending===mark&&activeView===view&&page==='peer')peerState(result);
            }catch(e){
                if(windowGrantPending===mark&&page==='peer')peerState(await peerApi('state').catch(()=>null));
                throw e;
            }finally{if(windowGrantPending===mark)windowGrantPending=null;}
        }else await peerDo(action,{grant:p.grant,confirmed:true});
    },danger);
}
function releaseWindowList(){
    if(!sharingList)return;
    const list=sharingList.stamp;
    sharingList=null;
    peerApi('release_windows',{list}).catch(()=>{});
}
async function pickWindows(){
    const route=routes(),view=activeView,ctx=contextVersion,revision=state.revision;
    if(!route.local||!route.remote||!route.fingerprint)throw Error('请先核对两端的地址和配对');
    if(peerActive()||sharingList||windowGrantPending)throw Error('请先停止当前连接');
    const inventory=await peerApi('windows',{confirmed:true});
    const valid=()=>page==='peer'&&activeView===view&&contextVersion===ctx&&state.revision===revision&&peerReady()&&document.hasFocus();
    if(!valid()||dom.dialog.open){await peerApi('release_windows',{list:inventory.list});return;}
    const local=sharingList={stamp:inventory.list};
    const labels=Object.fromEntries(inventory.items.map(w=>[w.id,w.app+' · '+w.title]));
    const slots=['A','B','C'].map((tag,i)=>
        '<div class="window-slot">'+field('本机窗口 '+tag,select('slot'+i,{'':'不共享',...labels},''))+
        field('对方看到的短名',input('alias'+i,'窗口 '+tag,'不含隐私','maxlength="24" autocomplete="off"'))+'</div>').join('');
    confirmDialog('选择本机窗口','<p>90 秒内选择一到三个普通窗口。同应用同标题、私密、最小化或无法核对的窗口不能使用。</p>'+
        slots+'<p class="small">窗口标题只留在本机。请使用与内容无关的简短名字，例如「演示」或「窗口 A」。</p>',
        '核对共享范围',async()=>{
            if(!valid()||sharingList!==local)throw Error('窗口清单已过期');
            const windows=[0,1,2].map(i=>({id:$('#slot'+i).value,label:$('#alias'+i).value.trim()})).filter(v=>v.id);
            if(!windows.length)throw Error('请至少选一个窗口');
            if(windows.some(w=>!w.label)||new Set(windows.map(w=>w.id)).size!==windows.length||
                new Set(windows.map(w=>w.label.toLowerCase())).size!==windows.length)throw Error('请选择不同窗口并给每个窗口填写不同的短名');
            const details=windows.map(w=>'<div class="panel inset"><b>'+h(w.label)+'</b><p class="small limit">本机对应 '+h(labels[w.id])+'</p></div>').join('');
            const body='<p>「'+h(peerName())+'」可在两分钟内选其中一个窗口。轻遥会向系统请求置顶它，一次后停止。</p>'+
                details+'<p class="alert">窗口内容可能出现在本机屏幕上。只给对方发送短名和临时编号，不发送标题、文件路径或画面。本次不接收文字和翻页。</p>';
            await peerApproval('receive',{...route,list:inventory.list,windows},'允许对方切一次窗口',body,'仅允许这一次',true);
        });
}
function chooseSharedWindow(b){
    const target=peers.choices?.[Number(b.dataset.pos)];
    if(!target||!peers.selected||!peers.control||peers.sending)return;
    const body='<p>将请求在「'+h(peerName())+'」切到以下窗口。</p><div class="tip"><b>'+h(target.label)+'</b></div>'+
        '<p class="small">请先关闭其他远程桌面的同键直通。不会发送按键或文字，操作后回到本机。结果须在对方屏幕核对。</p>';
    return peerApproval('focus',{ticket:target.ticket,label:target.label,control:peers.control},'核对一次切窗',body,'请求切窗',true);
}
function paired(action){
    const route=routes(),receive=action==='receive';
    if(!route.local||!route.remote)throw Error('请先核对双方地址');
    const grants=receive?{text:$('#grantText').checked,pages:$('#grantPages').checked}:{};
    if(receive&&!grants.text&&!grants.pages)throw Error('请先勾选本机要接收的内容');
    const body='<p>'+h(route.local)+(receive?' ← ':' → ')+h(peerName())+' · '+h(route.remote)+'</p>'+
        (receive?'<p>本次允许 '+[grants.text?'接收文字草稿':'',grants.pages?'轻遥页面切换':''].filter(Boolean).join('、')+'</p>'+
        '<p class="small">最多 15 分钟。失焦、锁定或停止会清除未采用的来稿。对方无法替你点击按钮或批准请求。</p>':
        '<p>先确认对方已开启接收。选中后，可在双机页用左右键翻页。请先关闭其他远控软件的同键直通。</p>');
    return peerApproval(action,{...route,...grants},receive?'本机接收':'控制对方',body,receive?'开启接收':'核对并连接');
}
async function peerNavigate(token){
    const usable=()=>peerReady()&&peers.receiving?.pages&&!dom.dialog.open&&document.hasFocus()&&
        !document.activeElement.matches('textarea,input,select,[contenteditable]')&&!pressed&&!pendingTap;
    if(!usable())return;
    const view=activeView,v=peerVersion,start=performance.now();
    const result=await peerApi('accept_page',{token});
    if(!usable()||activeView!==view||peerVersion!==v||performance.now()-start>=result.remaining)return;
    const list=['home','remote','peer','settings'];
    const current=list.indexOf(page);
    go(current<0?'home':list[(current+list.length+(result.direction==='next'?1:-1))%list.length]);
}
function sendPage(direction){
    if(peers.sending||!peers.selected?.pages||!peers.control||page!=='peer'||dom.dialog.open)return;
    return peerDo('page',{direction,control:peers.control});
}
function peerKey(event,down){
    if(event.isComposing||event.metaKey||event.ctrlKey||event.altKey||event.shiftKey){peerPress=null;return false;}
    if(down&&peerPress&&event.code!==peerPress.code)peerPress=null;
    if(page!=='peer'||!['ArrowLeft','ArrowRight'].includes(event.code)||dom.dialog.open||!peerReady()||
       event.target.matches('input,textarea,select,[contenteditable]')||!peers.selected?.pages)return false;
    event.preventDefault();
    if(down){
        if(!event.repeat&&!peers.sending&&!peerPress){
            cancelGestures();
            peerPress={code:event.code,target:document.activeElement,token:peers.control};
        }
    }else{
        const p=peerPress;peerPress=null;
        if(p?.code===event.code&&p.token===peers.control&&p.target===document.activeElement&&document.hasFocus()){
            sendPage(event.code==='ArrowLeft'?'previous':'next')?.catch(report);
        }
    }
    return true;
}
function peerActions(){
    return {
        allowLan:()=>confirmDialog('允许局域网处理','<p>将处理范围从仅本机扩大到局域网。仍需单独选择网卡、配对和授权。已配置的局域网服务也可在你确认后使用。</p>','允许局域网',()=>update({boundary:'lan'})),
        peerPrepare:()=>peerDo('prepare'),
        peerStop:async()=>{
            if(peers.incoming){
                confirmDialog('停止并清空来稿','<p>这段文字还没放入草稿。停止后将清空它。</p>','停止并丢弃',()=>peerDo('stop'),true);
                return;
            }
            peerConfirm='';await peerDo('stop');
        },
        peerForget:()=>peerApproval('forget',{},'移除本机配对','<p>停止双机操作并删除本机保存的配对身份。对方以后必须与本机重新配对，未采用的来稿会清除。</p>','停止并移除',true),
        peerInvite:()=>{
            const data={local:$('#peerLocal').value,name:$('#peerAlias').value.trim(),discover:$('#discovery').checked};
            return peerApproval('invite',data,'开启配对','<p>'+h(data.name)+' · '+h(data.local)+'</p><p>在所选网络接受配对请求，最多两分钟。'+(data.discover?'会广播临时发现信息。':'没有开启附近发现。')+'</p>','开启两分钟');
        },
        peerFill:b=>{$('#peerAddress').value=b.dataset.ip;$('#peerAddress').focus();},
        peerExchange:()=>{
            const remote=$('#peerAddress').value.trim();
            return peerApproval('exchange',{remote},'请求配对','<p>与 '+h(remote)+' 交换公开证书和设备别名。核对前不会授予控制权限。</p>','交换身份');
        },
        peerTrust:async()=>{
            const p=peers;
            if(!$('#printsAgree')?.checked||!p.candidate)throw Error('请核对指纹');
            return peerApproval('trust',{fingerprint:p.other.print},'保存配对',fingerprint('你已核对的电脑',p.other)+'<p>仅保存身份。传文字、翻页还要单独授权。</p>','保存到系统凭据库');
        },
        pickWindows,chooseWindow:chooseSharedWindow,
        peerReceive:()=>paired('receive'),
        peerSelect:()=>paired('select'),
        sendPage:b=>sendPage(b.dataset.dir),
        peerPreview:async()=>{
            const control=peers.control,view=activeView;
            const data=await peerApi('preview',{text:state.draft,control});
            if(!peerReady()||peers.control!==control||view!==activeView||state.draft!==data.text){await peerDo('decline');return;}
            peerConfirm=data.token;
            confirmDialog('传给 '+data.to,'<p class="limit">'+h(data.text)+'</p><p>只进对方轻遥的收件区，由对方决定是否采用。45 秒内有效。</p>',
                '确认传送',async()=>{
                    if(peerConfirm!==data.token||peers.control!==control)throw Error('确认已失效');
                    peerConfirm='';dismiss();
                    await peerDo('confirm',{token:data.token,control,confirmed:true});
                });
        },
        peerAdopt:()=>{
            const offer=peers.incoming,body=state.draft;
            confirmDialog('放入本机草稿','<p class="limit">'+h(offer.text)+'</p><p>'+(body?'追加到当前草稿末尾':'作为一份新草稿')+'，不会向其他应用输入。</p>','放入草稿',
                async()=>{
                    await peerDo('adopt',{token:offer.token,before:body,confirmed:true});
                    state=await api('snapshot');go('voice');
                });
        },
        peerDiscard:()=>{
            const token=peers.incoming.token;
            confirmDialog('丢弃来稿','<p>从本机收件区清除这段文字。</p>','丢弃',()=>peerDo('discard',{token}),true);
        }
    };
}
