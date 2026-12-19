// No automatic scan. A direct media command needs the currently selected
// native target, its latest capability list and a fresh receipt token.
let deck={},deckPress=null;
const transportLabels={play:'播放',pause:'暂停',backward:'后退 10 秒',forward:'前进 10 秒',lower:'降低音量',raise:'提高音量',mixer:'核对应用音量'};
function playerEvent(status){
    if(page!=='players'||state.locked||state.private||!status)return;
    const keep=$('#deckKeys')===document.activeElement;
    deck=status;deckPress=null;
    render();
    if(keep&&deck.selected)$('#deckKeys')?.focus({preventScroll:true});
}
function leavePlayers(){
    const active=deck.active||deck.busy;
    deck={};deckPress=null;
    if(active)api('player_stop').catch(report);
}
function formatDuration(seconds){
    const n=Math.max(0,Math.floor(seconds));
    return Math.floor(n/60)+':'+String(n%60).padStart(2,'0');
}
function players(){
    const windows=state.platform==='windows',items=deck.items||[],selected=items.find(t=>t.id===deck.selected);
    const info=deck.facts||{},allowed=info.allowed||[];
    const head=title('媒体控制','只操作你在这台电脑上选定的播放器。',deck.active||deck.busy?
        btn('playerOff','停止控制','stop','danger'):jump('routines','快捷操作'));
    if(state.private)return head+empty('lock','隐私模式已开启','停止控制并隐藏播放器信息。');
    const scan=btn('playerScan',items.length?'刷新播放器':'查找播放器','refresh',items.length?'':'primary',deck.busy?'disabled':'');
    if(!items.length)return head+'<section class="panel">'+empty('play',deck.busy?'正在检查…':'选择正在播放的应用',
        deck.status||(windows?'支持提供系统媒体会话的播放器。关闭同名会话后再选择。':'支持已打开的音乐和 QuickTime Player。QuickTime 仅控制当前已保存的影片。'),scan)+'</section>';
    const choices='<section class="panel"><div class="spread"><h2>本机播放器</h2>'+scan+'</div>'+
        items.map(t=>row('playerChoose','play',t.name,t.ambiguous?'同名会话，暂不控制':t.id===deck.selected?'已选择 · 可重新读取状态':'选择并核对状态',
            'data-target="'+h(t.id)+'" '+(t.ambiguous||deck.busy?'disabled':''),t.id===deck.selected?'':'violet')).join('')+'</section>';
    const status='<p role="status" class="small">'+h(deck.status)+'</p>';
    if(!selected)return head+'<div class="stack">'+status+choices+'</div>';
    const button=(key,icon,style='')=>btn('playerOp',transportLabels[key],icon,style,'data-op="'+key+'" '+(deck.busy||!allowed.includes(key)?'disabled':''));
    const current=info.playing===true?'正在播放':info.playing===false?'未播放':'状态未知';
    const elapsed=info.duration!=null&&info.position!=null?'<div class="progress-track"><i style="width:'+Math.max(0,Math.min(100,100*info.position/Math.max(1,info.duration)))+'%"></i></div>'+
        '<div class="spread"><small>'+formatDuration(info.position)+'</small><small>'+formatDuration(info.duration)+'</small></div>':'';
    const sound=allowed.includes('mixer')?'<div class="actions">'+button('mixer','settings')+'<small>需单独确认应用的音频会话</small></div>':
        allowed.includes('lower')?'<div class="spread"><span>应用音量 · '+h(info.volume)+'%</span><div class="actions">'+button('lower','minus')+button('raise','plus')+'</div></div>':
        '<p class="small">没有唯一且可调节的音频目标。系统总音量保持不变。</p>';
    return head+'<div class="stack">'+status+'<section class="panel stack"><div class="spread"><div class="line">'+tile('play')+'<h2>'+h(selected.name)+'</h2></div>'+badge(current,info.playing?'good':'')+'</div>'+
        elapsed+'<div class="actions">'+button('backward','left')+button('play','play','primary')+button('pause','pause')+button('forward','right')+'</div>'+
        sound+'<div class="split"></div><div class="panel inset" id="deckKeys" tabindex="0" role="group" aria-label="播放器方向键区">'+
        '<h3>遥控器操作区</h3><p class="small">点这里后，左右调整进度，上下调整已授权的音量，确认键切换播放状态。原生音量键沿用系统行为。</p></div>'+
        '<p class="small">显示最近一次读取的状态，失焦或 90 秒未操作会断开。切换媒体后请重新选择。</p></section>'+choices+'</div>';
}

async function playCommand(action,id,confirmed=false){
    if(deck.busy||page!=='players'||state.private||state.locked)return;
    const view=activeView;
    try{
        const result=await api('player_command',{action,id,token:deck.token,confirmed});
        if(view===activeView)playerEvent(result);
    }catch(e){
        if(view===activeView){await api('player_stop').catch(()=>{});deck={};render();}
        throw e;
    }
}
function playerKey(e,down){
    if(page!=='players'||dom.dialog.open||e.target.id!=='deckKeys'||!deck.selected||state.private||state.locked){
        deckPress=null;return false;
    }
    if(e.metaKey||e.shiftKey||e.ctrlKey||e.altKey||e.isComposing){deckPress=null;return false;}
    const commands={ArrowLeft:'backward',ArrowRight:'forward',ArrowUp:'raise',ArrowDown:'lower',Enter:deck.facts?.playing===true?'pause':deck.facts?.playing===false?'play':null};
    if(!Object.hasOwn(commands,e.key)){deckPress=null;return false;}
    e.preventDefault();
    if(down){
        if(!e.repeat&&!deck.busy)deckPress={key:e.key,token:deck.token,target:e.target};
        return true;
    }
    const previous=deckPress;deckPress=null;
    if(previous?.key!==e.key||previous.target!==e.target||previous.token!==deck.token||!document.hasFocus())return true;
    const action=commands[e.key];
    if(!deck.facts?.allowed?.includes(action)){notify('当前播放器没有开放这个动作');return true;}
    playCommand(action,deck.selected).catch(report);
    return true;
}
function playerActions(){return {
    playerScan:()=>playCommand('list',null,true),
    playerChoose:b=>{
        const id=b.dataset.target;
        const item=deck.items?.find(t=>t.id===id);
        if(!item||item.ambiguous)return;
        const scope=state.platform==='macos'?'按已打开的应用控制当前媒体。系统可能需要你授予自动化权限。首次允许后如失焦，请重新选择。':
            '仅操作这个系统播放会话。应用音量另行确认。';
        confirmDialog('选择 '+item.name,'<p>'+scope+'</p><p class="small">只读核对播放状态及可用操作。不会自动播放或修改音量。</p>','选择并检查',
            ()=>playCommand('inspect',id,true));
    },
    playerOp:b=>{
        const op=b.dataset.op,id=deck.selected;
        if(!id||!deck.facts?.allowed?.includes(op))return;
        if(op!=='mixer')return playCommand(op,id);
        const app=deck.items.find(t=>t.id===id);
        confirmDialog('允许控制应用音量','<p>'+h(app.name)+'</p><p>调整该应用唯一可核对的活动音频会话，可能影响此应用其他标签页。不会调整系统总音量。</p>','允许本次调节',()=>playCommand('mixer',id,true));
    },
    playerOff:async()=>playerEvent(await api('player_stop'))
};}
