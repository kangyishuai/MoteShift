// Foreground pointer surface. It never issues button-down events. Window
// movement advances by one verified step, even if the user holds a direction.
let pointSequence=0,pointObservation=0n,requestingPoint=false;
let pointing={},pointMode='move',pointSpeed=16,pointPress=null;
const pointModes={move:'指针',scroll:'滚动',window:'移动窗口'};
const pointNames={up:'向上',down:'向下',left:'向左',right:'向右'};
function pointerEvent(data){
    if(page!=='pointer'||!state||state.private||state.locked||!data)return;
    if(data.observation!=null){
        const n=numberStamp(data.observation);
        if(n==null||n<=pointObservation)return;
        pointObservation=n;
    }
    if(data.active&&(!document.hasFocus()||document.hidden||!requestingPoint&&!pointing.active))return;
    if(!data.active&&requestingPoint){requestingPoint=false;pointSequence++;}
    const choice=$('#pointerChoice');
    if(choice&&dom.dialog.open&&(!data.active||data.token!==choice.dataset.list))dismiss();
    const refocus=$('#pointKeys')===document.activeElement||(!pointing.selected&&data.selected);
    if(Array.isArray(data.windows)&&data.windows.length){
        const unique=distinctWindows(data.windows);
        data={...data,windows:unique,status:unique.length===data.windows.length?data.status:'已隐藏无法区分的同名窗口。请先改名或手动切换。'};
    }
    pointing=data;pointPress=null;
    if(!pointing.selected)pointMode='move';
    render();if(refocus)$('#pointKeys')?.focus({preventScroll:true});
}
function leavePointer(){
    const pending=pointing.active||pointing.busy||requestingPoint;
    pointSequence++;requestingPoint=false;
    pointing={};pointMode='move';pointPress=null;
    if(pending)api('pointer_stop').catch(report);
}
function pointer(){
    const p=pointing,selected=p.selected;
    const head=title('指针与窗口','先选择本机窗口，再将焦点放到方向键区。',p.active?
        btn('pointOff','结束控制','stop','danger'):jump('windows','窗口列表'));
    if(state.private)return head+empty('lock','隐私模式已开启','暂时不能控制外部窗口。');
    const status='<p class="small" role="status">'+h(p.status)+'</p>';
    if(!selected){
        const scan=btn('pointList',p.active?'重新查找':'选择窗口','windows','primary',p.busy?'disabled':'');
        return head+'<div class="stack">'+status+'<section class="panel"><div class="spread"><h2>仅限明确的普通窗口</h2>'+scan+'</div>'+
            (p.windows?.length?p.windows.map(t=>row('pointChoose','windows',t.title||t.app,t.app,'data-id="'+h(t.id)+'"')).join(''):
                '<p>请让目标窗口的一部分保持可见。系统不允许准确定位、目标被遮挡或在私密清单中时，不发送点击。</p>')+
            '</section><p class="small">不接管系统原键。不会模拟持续按下鼠标，也不支持拖拽文件。请勿把远程桌面选为目标。</p></div>';
    }
    const button=k=>btn('stepPointer',pointNames[k],k,'','data-dir="'+k+'" '+(p.busy||pointMode==='scroll'&&['left','right'].includes(k)?'disabled':''));
    const proof=p.proof;
    const center=pointMode==='window'?btn('releaseWindow','放下','check','primary'):
        btn('probePointer',proof?'再次确认':'核对按钮',proof?'check':'target',proof?'primary':'',p.busy?'disabled':'');
    return head+'<div class="stack"><section class="panel stack"><div class="spread"><div class="line">'+tile('windows')+
        '<div><h2>'+h(selected.title||selected.app)+'</h2><p class="small">'+h(selected.app)+'</p></div></div>'+badge(pointModes[pointMode],'good')+'</div>'+
        '<div class="spread"><div class="pillbar" role="group" aria-label="指针操作方式">'+Object.entries(pointModes).map(([id,label])=>btn('pointMode',label,'','','data-mode="'+id+'" aria-pressed="'+(id===pointMode)+'"'+(p.busy?' disabled':''))).join('')+'</div>'+
        select('pointSpeed',{4:'精细 · 4',16:'常用 · 16',48:'快速 · 48',96:'大步 · 96'},pointSpeed,'aria-label="每次移动的距离" class="point-speed"')+'</div>'+
        '<div class="stack panel inset" tabindex="0" role="group" id="pointKeys" aria-label="指针方向键区">'+
        '<div class="spread"><strong>方向键区</strong><small>'+h(p.point?(p.windowPosition?'窗口左上角':'指针')+' ('+p.point.join(', ')+')':'位置待核对')+'</small></div>'+
        '<div class="pad">'+button('up')+button('left')+center+button('right')+button('down')+'</div>'+
        '<p class="small">点空白处后按方向键。长按 OK 切到移动窗口，轻按 OK 放下。指针模式轻按 OK 查看下方按钮。</p></div>'+
        (proof?'<div class="alert">将请求点击「'+h(proof.label)+'」。保持指针不动，8 秒内再按一次 OK。请勿在授权、交易或发送界面使用。</div>':'')+
        status+'</section><p class="small">移动、点击和滚动都仅针对所选窗口。失焦或 90 秒到期会停止。按 Esc 退出。</p></div>';
}
async function pointCall(action,params={}){
    if(pointing.busy||requestingPoint||page!=='pointer'||state.private||state.locked||!document.hasFocus()||document.hidden)return;
    const view=activeView,ctx=contextVersion,seq=++pointSequence;
    requestingPoint=true;
    for(const button of $$('[data-action=pointMode]'))button.disabled=true;
    const scan=$('[data-action=pointList]');
    if(scan)scan.disabled=true;
    const current=()=>seq===pointSequence&&view===activeView&&ctx===contextVersion&&page==='pointer'&&!state.private&&!state.locked&&document.hasFocus()&&!document.hidden;
    try{
        const revision=state.revision;
        const result=action==='list'?await api('pointer_list',{confirmed:true,revision}):
            await api('pointer_action',{action,id:pointing.selected?.id,token:pointing.token,revision,...params});
        if(current())pointerEvent(result);
    }catch(error){
        if(!current())return;
        api('pointer_stop').catch(()=>{});
        if(current()){pointing={};render();throw error;}
    }finally{
        if(seq===pointSequence){
            requestingPoint=false;
            if(scan?.isConnected)scan.disabled=false;
            if(!pointing.busy)for(const button of $$('[data-action=pointMode]'))button.disabled=false;
        }
    }
}
function pointStep(direction){
    if(pointMode==='scroll'&&['left','right'].includes(direction))return;
    return pointCall(pointMode,{direction,step:pointSpeed});
}
function modeSwitch(mode){
    if(!Object.hasOwn(pointModes,mode)||pointing.busy||requestingPoint)return;
    pointMode=mode;pointPress=null;pointing.proof=null;
    render();$('#pointKeys')?.focus({preventScroll:true});
}
function pointButton(){
    if(pointMode==='window'){modeSwitch('move');return;}
    const proof=pointing.proof;
    return proof?pointCall('press',{proof:proof.token,label:proof.label,confirmed:true}):pointCall('probe');
}
function pointerKey(e,down){
    if(page!=='pointer'||!pointing.active||dom.dialog.open||state.locked||state.private){
        pointPress=null;return false;
    }
    if(e.key==='Escape'){
        e.preventDefault();pointPress=null;
        if(down&&!e.repeat)actions.pointOff().catch(report);return true;
    }
    if(e.target.id!=='pointKeys'||e.isComposing||e.metaKey||e.altKey||e.ctrlKey||e.shiftKey){
        pointPress=null;return false;
    }
    const key=({ArrowLeft:'left',ArrowRight:'right',ArrowUp:'up',ArrowDown:'down',Enter:'ok'})[e.key];
    if(!key){pointPress=null;return false;}
    e.preventDefault();
    if(down){
        if(!e.repeat&&!pointing.busy)pointPress={key,started:performance.now(),token:pointing.token,target:e.target};
    }else{
        const start=pointPress;pointPress=null;
        if(start?.key!==key||start.token!==pointing.token||start.target!==e.target||!document.hasFocus())return true;
        if(key!=='ok')pointStep(key)?.catch(report);
        else if(performance.now()-start.started>=state.preferences.hold_ms)modeSwitch(pointMode==='window'?'move':'window');
        else pointButton()?.catch(report);
    }
    return true;
}
function pointerActions(){return {
    pointList:()=>pointCall('list'),
    pointChoose:b=>{
        const t=shownWindow(b,pointing.windows);
        if(!t||pointing.busy||requestingPoint||dom.dialog.open)return;
        const picked=pointing.token;
        confirmDialog('选择目标窗口','<div id="pointerChoice" data-list="'+h(picked)+'"><b>'+markedText(t.app)+'</b><p>'+markedText(t.title)+'</p></div>'+
            '<p>允许前台移动指针、滚动和逐步移动这个窗口。按钮点击还会单独确认。请先保存工作，并露出目标窗口。</p>',
            '开始控制',()=>{
                if(picked!==pointing.token||shownWindow(b,pointing.windows)!==t||$('#pointerChoice')?.outerHTML!==shown)throw Error('窗口列表已变化，请重新选择');
                const view=activeView,token=pointing.token,ctx=contextVersion;
                dom.dialog.addEventListener('close',()=>{
                    if(page==='pointer'&&!state.private&&!state.locked&&view===activeView&&pointing.token===token&&ctx===contextVersion&&
                        !dom.dialog.open&&document.hasFocus()&&shownWindow(b,pointing.windows)===t)
                        pointCall('select',{id:t.id,choice:t,confirmed:true}).catch(report);
                },{once:true});
                dismiss();
            });
        const shown=$('#pointerChoice').outerHTML;
    },
    pointMode:b=>modeSwitch(b.dataset.mode),releaseWindow:()=>modeSwitch('move'),
    stepPointer:b=>pointStep(b.dataset.dir),
    probePointer:pointButton,pointOff:async()=>{
        const seq=++pointSequence;requestingPoint=false;pointing={};pointPress=null;render();
        const result=await api('pointer_stop');if(seq===pointSequence)pointerEvent(result);
    }
};}

function hidePointerPage(){
    if(page!=='pointer')return;
    leavePointer();
    if(dom.dialog.open)dismiss();
    render();
}
window.addEventListener('blur',hidePointerPage);
document.addEventListener('visibilitychange',()=>{if(document.hidden)hidePointerPage();});
