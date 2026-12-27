// Separate counters: foreground key events are never proof of HID source.
let checkRun=null,checkSerial=0,shortcut='off',releaseBlocked=false,practiceRelease=null;
const keyOrder=['up','down','left','right','ok','back','home','menu','voice','volumeUp','volumeDown','tv'];
const osKeys=()=>state.platform==='macos'?'Control + Shift + ':'Ctrl + Shift + ';
function keySettings(){
    if(shortcut==='uncertain')return '<section class="panel stack"><h2>快捷键未确认释放</h2>'+
        '<p>请先处理草稿，再完全退出轻遥。关窗后仍会保留工作区，本次不能再登记快捷键。</p></section>';
    const on=shortcut!=='off';
    return '<section class="panel stack"><div class="spread"><h2>本次运行的快捷键</h2>'+badge(on?'已注册':'未开启',on?'good':'')+'</div>'+
        '<p class="small">只注册两组实体键盘组合键。松开唤起键打开主页，按下急停键停止当前操作。退出后自动释放。</p>'+
        '<div class="cols">'+field('打开轻遥',select('wakeKey',Object.fromEntries(['M','J','K'].map(k=>[k,osKeys()+k])),on?shortcut:'M',on?'disabled':''))+
        field('急停',input('stopKey',osKeys()+'F8','','readonly'))+'</div>'+
        '<div class="actions end">'+btn('shortcuts',on?'停用两组快捷键':'开启快捷键',on?'close':'bolt','',!on&&state.private?'disabled':'')+'</div></section>';
}
// Device observations and window counters have independent clocks and
// sources. Never infer one from the other or promote an absence to success.
function captionForKey(n,active){
    if(!n)return '未观察';
    const issues=[];
    if(n.held&&active)issues.push('按住中');
    else if(n.press>n.pairs)issues.push('缺松开 '+(n.press-n.pairs));
    if(n.orphan)issues.push('缺按下 '+n.orphan);
    if(n.repeats)issues.push('连发 '+n.repeats);
    if(n.hold)issues.push('长按 '+n.hold);
    return issues.join(' · ')||(n.pairs?'按放完整':'未收到');
}
// The practice illustration remains inert. A table link can open a
// setting only after an explicit click and a fresh read of the stopped run.
const practiceLinks=new WeakMap();
function recordedKey(hid,key){
    if(!hid||hid.active!==false||hid.reviewable!==true||hid.uncertain||!keyOrder.includes(key)||!Array.isArray(hid.rows))return null;
    const rows=hid.rows.filter(v=>v.key===key),r=rows[0];
    return rows.length===1&&r.held===false&&Number.isSafeInteger(r.pairs)&&r.pairs>0&&r.pairs===r.press&&r.orphan===0?r:null;
}
function canOpenRecorded(run){
    const origin=run?.origin;
    return !!origin&&run===checkRun&&run.generation===inventoryVersion&&origin.view===activeView&&
        origin.ctx===contextVersion&&origin.editor===state.editorView&&origin.revision===state.revision&&
        origin.page===page&&(page==='home'||page==='remote')&&device.matched===true&&!needsKeyAccess()&&
        !releaseBlocked&&!savingKeyForm&&!savingPrefs&&
        !state.locked&&!state.private&&dom.dialog.open&&!!$('#practice');
}
function measuredPosition(run,key){
    const name=h(positionNames[key]);
    if(!canOpenRecorded(run)||run.waiting||!recordedKey(run.hid,key))return name;
    return '<button type="button" data-action="measuredKey" data-position="'+key+'" class="measured-key" aria-label="查看'+name+'的键位设置">'+
        '<span>'+name+'</span>'+icon('right',13)+'</button>';
}
function matchingObservation(previous,fresh,key){
    const a=recordedKey(previous,key),b=recordedKey(fresh,key);
    return !!a&&!!b&&fresh.type==='practice'&&fresh.epoch===previous.epoch&&fresh.run===previous.run&&
        fresh.sequence===previous.sequence&&a.pairs===b.pairs&&a.hold===b.hold&&a.repeats===b.repeats;
}
function intervalRemaining(remaining,elapsed,wall){
    return Number.isSafeInteger(remaining)&&remaining>0&&remaining<=90000&&
        Number.isFinite(elapsed)&&Number.isFinite(wall)&&elapsed>=0&&wall>=0&&
        Math.max(elapsed,wall)<remaining;
}
function focusMeasuredSetting(){
    const field=$('#bind-tap');
    if(!field)return;
    // Keep navigation inside the editor. The next direction should move
    // focus, not silently change the highlighted option.
    field.setAttribute('aria-describedby','currentPosition');
    fromPad=true;
    lastFocus=field;
    field.focus({preventScroll:true});
    field.scrollIntoView({block:'nearest'});
}
async function openRecordedKey(button){
    const selected=practiceLinks.get(button);
    if(!selected||button.disabled)return;
    const {run,hid,key}=selected;
    const current=()=>canOpenRecorded(run)&&run.hid===hid&&!!recordedKey(hid,key)&&
        document.hasFocus()&&!document.hidden&&button.isConnected&&$('#keyCounts')?.contains(button)&&
        button.dataset.position===key&&button.textContent===positionNames[key];
    if(run.waiting||!current())return;
    const request={kind:'position'};
    $('#practiceHint').textContent='正在核对这轮的设备计数…';
    run.waiting=request;
    for(const b of $$('#keyCounts .measured-key'))b.disabled=true;
    practiceAvailability(run);
    try{
        const start=performance.now(),wall=Date.now();
        const sample=await api('practice_summary',{run:run.id,epoch:hid.epoch});
        if(run.waiting!==request||!current())return;
        if(!matchingObservation(hid,sample,key)||
            !intervalRemaining(sample.remaining,performance.now()-start,Date.now()-wall)){
            hid.reviewable=false;
            run.hint='无法复核这轮的设备计数，请重新验键。';
            return;
        }
        run.waiting=null;
        closePractice();
        chosen=key;
        go('remote');
        focusMeasuredSetting();
    }catch{
        if(run.waiting===request&&current())run.hint='未收到核对结果，仍在练习页。可以稍后重试。';
    }finally{
        if(run===checkRun&&run.waiting===request){
            run.waiting=null;
            refreshPractice();
            if(run.hid===hid&&dom.dialog.open&&document.hasFocus()){
                const retry=$('#keyCounts [data-position="'+key+'"]');
                (retry||$('#practice'))?.focus({preventScroll:true});
            }
        }
    }
}
function checkRows(highlight){
    if(!checkRun)return '';
    const hid=checkRun.hid;
    const seen=keyOrder.filter((k,i)=>i<5||checkRun.window[k]||hid?.rows?.some(n=>n.key===k&&(n.press||n.orphan)));
    return '<table class="keyCounts"><thead><tr><th>位置</th><th>窗口</th><th>遥控器</th><th>设备观察</th></tr></thead><tbody>'+
        seen.map(k=>{
            const raw=hid?.rows?.find(v=>v.key===k),data=checkRun.window[k];
            const odd=data&&((data.press>data.pairs&&!data.held)||data.orphan||data.repeats);
            return '<tr '+(highlight===k?'class="latest"':'')+'><th scope="row">'+measuredPosition(checkRun,k)+'</th>'+
                '<td>'+h(data?.pairs??0)+(odd?'<small>'+h(captionForKey(data,!hid||hid.active))+'</small>':'')+'</td>'+
                '<td>'+h(raw?.pairs??'—')+'</td><td>'+h(captionForKey(raw,hid?.active))+'</td></tr>';
        }).join('')+'</tbody></table>';
}
function practiceOverview(){
    const hid=checkRun.hid,t=hid?.summary;
    if(releaseBlocked||hid?.uncertain)return '<p class="badtext" role="alert">未确认停止。'+
        h(checkRun.issue||'未能核实设备已释放。')+'此轮不可导出。</p>';
    if(hid&&!hid.active&&hid.reviewable===false)
        return '<p class="small">本轮已中断，保留的计数仅供参考。请重新核对前台、连接与读键权限。</p>';
    if(!t){
        const next=device?.matched&&!state.private&&!state.locked&&!checkRun.waiting&&
            !practiceRelease&&!needsKeyAccess()?' 点「只读核对遥控器」，看到「停止并查看」后再按键。':'';
        return '<p class="small">当前只计窗口事件，普通键盘也会计入。'+next+'</p>';
    }
    const first=keyOrder.slice(0,5);
    const needed=first.filter(k=>!hid.rows.some(n=>n.key===k&&n.pairs>0));
    const mismatched=keyOrder.filter(k=>(checkRun.window[k]?.pairs||0)!==(hid.rows.find(n=>n.key===k)?.pairs||0));
    const flags=[];
    if(t.missingDown)flags.push('缺按下 '+t.missingDown+' 次');
    if(t.missingUp)flags.push((hid.active?'等待松开 ':'缺松开 ')+t.missingUp+' 次');
    if(t.repeats)flags.push('连发 '+t.repeats+' 次');
    const advice=needed.length?'尚未收到完整按放 · '+needed.map(k=>positionNames[k]).join('、'):
        '四个方向和确认键均有完整按放。';
    return '<div class="spread"><b>设备完整按放 '+h(t.paired)+' 次</b>'+badge(t.positions+' 个位置')+'</div>'+
        '<p class="small">'+h(advice)+'</p>'+(flags.length?'<p class="small">'+h(flags.join(' · '))+'</p>':'')+
        (mismatched.length&&!hid.active?'<p class="small">两列次数不同 · '+h(mismatched.map(k=>positionNames[k]).join('、'))+'。不能据此推断漏键或按键隔离。</p>':'');
}
function needsKeyAccess(){
    return state.platform==='macos'&&device.matched&&device.read===false&&!state.private&&!state.locked;
}
function practiceAvailability(run){
    const hint=$('#practiceAccess'),action=$('#practiceAction');
    const blocked=releaseBlocked||!!run.hid?.uncertain;
    const limited=needsKeyAccess()&&!run.hid?.active&&!blocked;
    const busy=!!run.waiting||!!practiceRelease;
    hint.hidden=!limited;
    if(limited)$('#practiceAccessTitle').textContent=run.hid?
        '上一轮设备计数已停止，本轮未开始':'仅窗口计数，普通键盘也会计入';
    $('#keyOverview').hidden=limited&&!run.hid;
    for(const b of hint.querySelectorAll('button'))b.disabled=busy;
    // Move focus before disabling the clicked button. WebView2 may
    // otherwise select the adjacent dismiss action during a pending start.
    if((busy||blocked)&&document.activeElement===action)$('#practice').focus({preventScroll:true});
    action.hidden=blocked;
    $('#practiceQuit').hidden=!blocked;
    action.textContent=practiceRelease?'正在确认停止':run.hid?.active?'停止并查看':
        limited?'重新检查权限':run.hid?'重新验键':'只读核对遥控器';
    action.disabled=blocked||busy||(!run.hid?.active&&(!device.matched||state.private||state.locked));
    const preview=$('#practiceReport');
    preview.hidden=limited||releaseBlocked||!run.hid?.reviewable||run.hid.active||!!run.hid.uncertain||run.generation!==inventoryVersion;
    preview.disabled=busy;
}
// The live indicator follows exactly one column. A foreground keyboard
// press can never light a device key, even with identical timing.
function practiceDisplay(run){
    const remote=!!run.hid;
    if(releaseBlocked||run.hid?.uncertain)return {source:'未确认停止',key:null,count:null,held:false};
    if(remote&&!run.hid.active&&run.hid.reviewable===false)
        return {source:'遥控器 · 已中断',key:null,count:null,held:false,interrupted:true};
    const get=k=>remote?run.hid.rows?.find(v=>v.key===k):run.window[k];
    const count=keyOrder.slice(0,5).filter(k=>get(k)?.pairs>0).length;
    const key=keyOrder.includes(run.last)&&get(run.last)?run.last:null;
    const row=key&&get(key);
    const held=!!row?.held&&(!remote||run.hid.active);
    const source=remote?run.hid.active?'遥控器':'遥控器 · 已停止':'窗口';
    return {source,key,count,held};
}
function paintPracticeFace(run){
    const info=practiceDisplay(run);
    for(const cap of $$('#practiceFace [data-key]')){
        const current=cap.dataset.key===info.key;
        cap.classList.toggle('chosen',current);
        cap.classList.toggle('pressed',current&&info.held);
    }
    $('#practiceSource').textContent=info.source;
    $('#practiceFive').textContent=info.count==null?'暂不可用':info.count+' / 5';
    $('#practiceFive').setAttribute('aria-label',info.count==null?'计数待核对':
        info.source+'，四个方向和中间确认中有 '+info.count+' 个位置收到了完整按放');
    $('#practiceKey').textContent=info.interrupted?'本轮已中断':info.count==null?'请退出轻遥':info.key?positionNames[info.key]+(info.held?' · 按住中':''):
        run.hid&&!run.hid.active?'本轮已停止':run.waiting?.kind==='start'?'正在准备':'请轻按方向键';
    return info.key;
}
// Display a device measurement only. The window and its repeat events
// never supply a duration, a gap or an action during practice.
function shortPressGap(run,key){
    const hid=run.hid,g=hid?.gap;
    if(!g||run.waiting||run.generation!==inventoryVersion||state.private||state.locked||
        releaseBlocked||hid.uncertain||(!hid.active&&!hid.reviewable)||key==='voice'||!keyOrder.includes(key)||
        g.key!==key||hid.key!==key||!Number.isSafeInteger(g.ms)||g.ms<0||g.ms>=60000||
        !Number.isSafeInteger(g.limit)||g.limit<150||g.limit>500)return '';
    const row=hid.rows?.find(v=>v.key===key);
    if(!row||row.held!==false||hid.rows.some(v=>v.held)||!Number.isSafeInteger(row.pairs)||row.pairs<2||
        row.press!==row.pairs||!Number.isSafeInteger(row.hold)||row.hold<0||row.hold>row.pairs-2)return '';
    const interval=g.ms===0?'0 毫秒（时间戳相同）':g.ms+' 毫秒';
    return '两次短按 · 松开到再按 '+interval+'，'+(g.ms<=g.limit?'未超过':'超过')+'双击设置的 '+g.limit+' 毫秒。';
}
function refreshPractice(){
    if(!checkRun||!$('#practice'))return;
    const hid=checkRun.hid,key=paintPracticeFace(checkRun);
    $('#keyCounts').innerHTML=checkRows(key);
    const links=$$('#keyCounts .measured-key');
    for(const button of links)practiceLinks.set(button,{run:checkRun,hid,key:button.dataset.position});
    $('#practiceFooter').textContent=links.length?'带箭头的位置有完整设备按放。查看不会改键。如需保存计数，请先预览。':
        '图示仅显示位置，不能点击。设备观察最多 60 秒。停止后可单独预览设备计数。';
    $('#keyOverview').innerHTML=practiceOverview();
    const raw=hid?.rows?.find(v=>v.key===key);
    $('#practiceHint').textContent=checkRun.hint||(links.length?
        '已停止。点表中位置可查看键位设置，离开后清空本轮计数。':'已停止计数。两列只比较完整按放。');
    if(releaseBlocked||hid?.uncertain){
        $('#practiceHint').textContent='请先松开按键，再点「退出轻遥…」确认退出。';
        $('#practiceFooter').textContent='关闭练习只会离开本页。也可以通过菜单栏或托盘退出轻遥。';
    }
    const gap=$('#practiceGap'),interval=shortPressGap(checkRun,key);
    gap.hidden=!interval;gap.textContent=interval;
    const complete=raw?.duration!=null&&!raw.held&&raw.pairs===raw.press;
    $('#deviceHint').textContent=(hid?.label||'仅观察窗口')+(complete?' · 最近一次按住 '+raw.duration+' 毫秒':'');
    practiceAvailability(checkRun);
}
function windowPractice(row,down,repeat){
    if(down){
        if(repeat||row.held)row.repeats++;
        else{row.held=true;row.press++;}
    }else if(row.held){row.held=false;row.pairs++;}
    else row.orphan++;
}
function explainPracticeMenu(){
    const run=checkRun;
    if(!run||!$('#practice')||run.hid||run.waiting||releaseBlocked||practiceRelease||
        run.window.menu?.held||$('#modalError')?.textContent)return;
    $('#practiceHint').textContent='收到菜单请求。单凭这个请求不计按键，来源请看遥控器列。';
}
// A conflicting key-up ends the matching physical hold, never a pair.
// A lost edge must remain visible instead of joining the next press.
function discardPracticeRelease(code){
    const run=checkRun,key=keyMap[code];
    if(!run||!$('#practice')||!keyOrder.includes(key))return;
    run.ignore?.delete(key);
    run.navigation?.delete(key);
    const row=run.window[key];
    if(!row?.held)return;
    row.held=false;
    refreshPractice();
}
function observePractice(e,down){
    if(!checkRun||!$('#practice'))return false;
    if(e.key==='Escape'){e.preventDefault();if(down)dismiss();return true;}
    const menuOnly=e.key==='ContextMenu'&&(!e.code||e.code==='Unidentified');
    const key=e.key==='Enter'?'ok':menuOnly?'menu':keyMap[e.code];
    if(!key)return false;
    const held=checkRun.ignore??=new Set();
    if(held.has(key)||['start','stop','ending','discard'].includes(checkRun.waiting?.kind)||
        (releaseBlocked||checkRun.hid?.uncertain)&&document.activeElement===$('#practice')){
        e.preventDefault();e.stopPropagation();
        if(down)held.add(key);
        else{
            held.delete(key);
            // A release while stop is pending ends physical ownership,
            // but is too late to complete a pair in the closed interval.
            if(checkRun.window[key]?.held)checkRun.window[key].held=false;
        }
        return true;
    }
    if(releaseBlocked||checkRun.hid&&!checkRun.hid.active||checkRun.navigation?.has(key)){
        // The stopped table remains navigable, but the held press belongs
        // to navigation until its release. Do not attach it to a new trial.
        const held=checkRun.navigation??=new Set();
        if(down)held.add(key);else held.delete(key);
        return false;
    }
    e.preventDefault();e.stopPropagation();
    const row=checkRun.window[key]??={held:false,pairs:0,press:0,repeats:0,orphan:0};
    windowPractice(row,down,e.repeat);
    if(!checkRun.hid)checkRun.last=key;
    checkRun.hint=checkRun.hid?'窗口收到「'+positionNames[key]+'」。图示只跟随遥控器报告。':
        down?(e.repeat?'窗口收到连发':'窗口收到按下'):'窗口收到松开。没有触发动作。';
    refreshPractice();return true;
}
function closeWindowPresses(run){
    for(const [key,row] of Object.entries(run.window)){
        if(row.held)(run.ignore??=new Set()).add(key);
        row.held=false;
    }
}
function practiceEvent(data){
    if(data?.uncertain){releaseBlocked=true;notify('未确认释放遥控器，请退出轻遥',true);refreshPractice();}
    const run=checkRun;
    if(!run||!dom.dialog.open||run.waiting?.kind==='discard'||!$('#practice')||data?.type!=='practice'||
        typeof data.epoch!=='string'||!data.epoch||!Number.isSafeInteger(data.sequence)||data.sequence<0||
        typeof data.active!=='boolean'||!Array.isArray(data.rows)||!data.summary)return;
    const start=run.waiting?.kind==='start'?run.waiting:null;
    if(start){
        if(data.run!==start.run||start.generation!==inventoryVersion)return;
        if(!data.active&&!data.reviewable||data.uncertain){
            void endFailedPractice(run,start);
            return;
        }
        // An input update can precede the start reply. Change both columns
        // once, on the first accepted observation, never on a button click.
        clearTimeout(run.expiry);
        run.id=start.run;run.generation=start.generation;run.window={};run.last=null;run.hid=null;
        run.origin={page,view:activeView,ctx:contextVersion,editor:state.editorView,revision:state.revision};
        run.hint='设备已确认，窗口与遥控器分别计数。';
        if($('#modalError'))$('#modalError').textContent='';
    }
    if(data.run!==run.id||run.generation!==inventoryVersion)return;
    const old=run.hid;
    if(old&&(old.epoch!==data.epoch||!old.active||data.sequence<=old.sequence))return;
    const stopping=['stop','ending'].includes(run.waiting?.kind)?run.waiting.since:null;
    run.hid=data;
    if(!data.active||run.waiting?.kind==='start'){
        run.waiting=null;
        clearTimeout(run.timeout);
        $('#practice')?.focus({preventScroll:true});
    }
    if(data.key&&keyOrder.includes(data.key))run.last=data.key;
    if(data.active)run.hint='图示只跟随遥控器报告，不触发自定义动作。';
    if(!data.active){
        if(data.uncertain){run.hint='未确认停止，请从托盘或菜单栏退出轻遥。';refreshPractice();return;}
        closeWindowPresses(run);
        run.hint=data.reviewable===false?'已停止计数。本轮不能导出。':'';
        clearTimeout(run.expiry);
        run.expiry=setTimeout(()=>{
            if(checkRun!==run||run.hid!==data)return;
            run.hid=null;run.window={};run.last=null;run.generation=null;run.hint='验键结果已过期。';
            refreshPractice();
        },Math.max(0,90000-(stopping==null?0:Math.max(0,performance.now()-stopping))));
    }
    refreshPractice();
    if(start&&data.active){
        const viewport=dom.dialog.querySelector('.dialog-body>.stack').getBoundingClientRect();
        const pad=$('#practice').getBoundingClientRect();
        if(pad.top<viewport.top||pad.bottom>viewport.bottom)
            $('.practice-board').scrollIntoView({block:'start',inline:'nearest'});
    }
}
function closePractice(){
    if(!checkRun)return;
    const run=checkRun;checkRun=null;clearTimeout(run.expiry);clearTimeout(run.timeout);
    const pending=['start','discard'].includes(run.waiting?.kind)?run.waiting:null;
    if(run.hid?.active||pending){
        const target=pending?.run??run.id;
        const reply=api('practice_stop',{run:target,epoch:pending?pending.epoch:run.hid?.epoch,discard:true});
        practiceRelease=reply;
        reply.catch(()=>null).then(data=>{
            if(practiceRelease===reply)practiceRelease=null;
            if(data?.uncertain!==false){
                releaseBlocked=true;notify('未确认释放遥控器，请退出轻遥',true);
            }else if(!checkRun)notify('只读核对已停止');
            refreshPractice();
        });
    }
    if(run.hid?.epoch&&!run.hid.active)api('practice_forget',{run:run.id,epoch:run.hid.epoch}).catch(()=>{});
}
async function reviewKeys(){
    const run=checkRun,hid=run?.hid,view=activeView,ctx=contextVersion,revision=state.revision;
    if(releaseBlocked||!hid?.reviewable||hid.active||hid.uncertain||run.waiting||run.generation!==inventoryVersion)return;
    const start=performance.now();
    run.waiting=true;refreshPractice();
    try{
        const result=await api('practice_report',{run:run.id,epoch:hid.epoch,revision});
        const left=result.remaining-(performance.now()-start);
        if(run!==checkRun||run.hid!==hid||revision!==state.revision||view!==activeView||ctx!==contextVersion||
           run.generation!==inventoryVersion||!Number.isFinite(left)||left<=0||left>90000||
           !document.hasFocus()||document.hidden||state.private||state.locked||!dom.dialog.open||!$('#practice')){
            await api('diagnostic_drop',{token:result.token});return;
        }
        const data=JSON.parse(result.preview);
        if(data.kind!=='practice'||data.source!=='selected_hid'||data.schema!==1||data.rows?.length!==12){
            await api('diagnostic_drop',{token:result.token});throw Error('摘要格式异常，无法保存');
        }
        const generation=inventoryVersion;
        const summary=practiceOverview();
        run.waiting=false;closePractice();
        reportReview=result.token;
        confirmDialog('核对验键摘要','<section id="keyReportPreview" class="stack"><div class="panel inset">'+summary+'</div>'+
            '<p>文件只含遥控器 12 个候选位置的计数。窗口列、设备编号、原始按键和时间均不写入。请先检查完整内容。</p>'+
            '<pre class="limit" dir="ltr">'+h(result.preview)+'</pre>'+
            '<label class="peer-check"><input type="checkbox" id="keyReportAccepted">已核对内容，保存到我选择的位置</label></section>',
            '选择保存位置',async()=>{
                if(reportReview!==result.token||generation!==inventoryVersion||state.revision!==revision||ctx!==contextVersion||
                   view!==activeView||state.private||state.locked||!document.hasFocus()||!$('#keyReportAccepted')?.checked||
                   $('#keyReportPreview pre')?.textContent!==result.preview||performance.now()-start>=result.remaining)throw Error('请重新核对这份摘要');
                const saved=api('diagnostic_export',{token:result.token,preview:result.preview,confirmed:true});
                reportReview=null;dismiss();
                const response=await saved;
                if(response.ok&&!state.private&&!state.locked)notify('验键摘要已保存');
            });
        const button=dom.dialog.querySelector('[data-action=accept]');
        button.disabled=true;
        $('#keyReportAccepted').addEventListener('change',e=>{button.disabled=!e.target.checked;});
        setTimeout(()=>{if(reportReview===result.token){dropReport();dismiss();notify('验键摘要已过期');}},left);
    }finally{run.waiting=false;if(checkRun===run)refreshPractice();}
}
function practice(){
    closePractice();
    checkRun={id:++checkSerial,generation:null,hint:'只计数，不触发自定义动作。',window:{}};
    confirmDialog('练习按键',
        '<p class="alert">系统仍可能响应原键。请不要按电源和音量键。失焦或按 Esc 会停止。</p>'+
        '<div class="practice-board"><div id="practiceFace" aria-hidden="true" inert>'+handset(false,null,true)+'</div>'+
        '<div id="practice" tabindex="0" class="panel inset" role="group" aria-label="按键练习区">'+
        '<div class="spread"><b><span class="key-source-intro">图示来源 · </span><span id="practiceSource"></span></b>'+
        '<span title="上、下、左、右、中间确认各至少一次完整按放"><span class="key-source-intro">方向与确认 </span><span id="practiceFive"></span></span></div>'+
        '<div role="status" aria-atomic="true"><h2 id="practiceKey"></h2><p id="practiceHint" class="small"></p>'+
        '<p id="practiceGap" class="small" hidden></p></div></div>'+
        '<div class="practice-detail stack">'+
        '<div class="spread key-trial"><div><b>设备核对</b><p id="deviceHint" class="small"></p></div><div class="actions">'+
        btn('keyReport','预览设备计数','note','chip','id="practiceReport" hidden')+'</div></div>'+
        '<div id="practiceAccess" class="tip stack" hidden><b id="practiceAccessTitle">仅窗口计数，普通键盘也会计入</b>'+
        '<p class="small">这份轻遥缺少输入监控权限。把访达中选中的应用拖入「输入监控」，由你确认授权。离开窗口会清空本页计数。</p>'+runningBuild()+
        '<div class="actions">'+btn('help','在访达中显示轻遥','folder','chip','data-key="show_app"')+
        btn('help','打开输入监控','right','chip','data-key="read"')+'</div></div>'+
        '<div id="keyOverview" class="tip"></div><div id="keyCounts"></div>'+
        '<p id="practiceFooter" class="small"></p></div></div>',null,null);
    const footer=dom.dialog.querySelector('.dialog-body>.actions');
    footer.querySelector('[data-action=dismiss]').textContent='关闭练习';
    footer.insertAdjacentHTML('afterbegin',
        btn('observeKeys','只读核对遥控器','','primary','id="practiceAction"')+
        btn('quitPractice','退出轻遥…','','danger','id="practiceQuit" hidden'));
    refreshPractice();$('#practice').focus({preventScroll:true});
}
async function endFailedPractice(run,request,send=api,schedule=setTimeout){
    if(checkRun!==run||run.waiting!==request)return;
    clearTimeout(run.timeout);
    const previous=request.kind==='start'?run.hid:null;
    const stopping=request.kind==='stop';
    const abort={kind:stopping?'ending':'discard',run:request.run,epoch:request.epoch,since:request.since};
    run.waiting=abort;
    run.hint='核对中断，正在确认已停止…';refreshPractice();
    const now=()=>checkRun===run&&run.waiting===abort;
    const uncertain=issue=>{
        if(!now())return;
        run.waiting=null;run.generation=null;releaseBlocked=true;run.issue=issue;
        run.hid={active:false,uncertain:true,reviewable:false,label:'未确认停止，请退出轻遥'};
        $('#practice').focus({preventScroll:true});
        refreshPractice();
    };
    run.timeout=schedule(()=>uncertain('等待停止确认超时。'),3500);
    try{
        // A lost Stop reply is different from closing a pending start.
        // Request only the same run. The host returns the finished summary
        // if already stopped, or ends that observation if it is still active.
        const end=await send('practice_stop',{run:request.run,epoch:request.epoch,discard:!stopping});
        if(!now())return;
        if(stopping&&end?.type==='practice'&&end.active===false){
            practiceEvent(end);
            if(!now())return;
        }
        if(end?.uncertain!==false){
            uncertain(end?.uncertain===true?'系统未确认释放。':'停止回执不完整。');return;
        }
        clearTimeout(run.timeout);
        if(request.kind==='start'){
            // If a start succeeded but its reply was lost, the host has
            // already retired the prior report. Never extend its deadline.
            if(previous&&run.hid===previous){
                abort.kind='verify';
                const retained=await send('practice_summary',{run:run.id,epoch:previous.epoch}).catch(()=>null);
                if(!now())return;
                if(run.hid===previous){
                    previous.reviewable=previous.reviewable===true&&retained?.reviewable===true&&
                        retained.type==='practice'&&retained.active===false&&!retained.uncertain&&
                        retained.run===run.id&&retained.epoch===previous.epoch&&retained.sequence===previous.sequence&&
                        run.generation===inventoryVersion;
                }
            }
            run.hint=run.hid?'本次未开始，显示上一轮已停止的计数。':'未开始新一轮，保留原窗口计数。';
        }else{
            closeWindowPresses(run);
            run.last=null;run.hid=null;run.generation=null;
            run.hint='已确认停止，未取得完整设备结果。仅保留窗口计数。';
        }
        run.waiting=null;refreshPractice();
    }catch{uncertain('未收到可用的停止回执。');}
    finally{if(checkRun===run&&run.waiting==null)clearTimeout(run.timeout);}
}
async function recheckKeyAccess(run,afterFailure=false){
    const request={kind:'check'};
    run.waiting=request;refreshPractice();
    try{
        const current=await api('device');
        if(checkRun!==run||run.waiting!==request||!document.hasFocus()||document.hidden||state.locked||state.private)return;
        if(!acceptInventory(current))return;
        paintInventory();
        if(checkRun!==run)return;
        if(needsKeyAccess())run.hint=run.hid?'还没有读键权限，显示上一轮已停止的结果。':'还没有读键权限。窗口计数已保留。';
        else if(!afterFailure)run.hint=device.matched?'可以开始新一轮。点击只读核对后再按键。':'请先核对连接。';
    }catch{
        if(checkRun===run)run.hint='未能核对权限，保留原有计数。';
    }finally{
        if(checkRun===run&&run.waiting===request){run.waiting=null;refreshPractice();}
    }
}
function keyActions(){return {
    practice,keyReport:reviewKeys,measuredKey:openRecordedKey,
    quitPractice:b=>{
        if(!checkRun||!releaseBlocked||!dom.dialog.open||b!==$('#practiceQuit')||b.hidden)return;
        closePractice();
        actions.quitDesktop();
    },
    observeKeys:async()=>{
        const run=checkRun;
        if(!run||releaseBlocked||practiceRelease||run.waiting||run.hid?.uncertain)return;
        const stop=!!run.hid?.active;
        if($('#modalError'))$('#modalError').textContent='';
        if(!stop&&needsKeyAccess())return recheckKeyAccess(run);
        if(!stop&&(run.ignore?.size||run.navigation?.size||Object.values(run.window).some(v=>v.held)))
            throw Error('请先松开当前按键，再开始新一轮。');
        const request={kind:stop?'stop':'start',run:stop?run.id:++checkSerial,generation:inventoryVersion,
            since:performance.now(),epoch:stop?run.hid.epoch:undefined};
        if(!stop)run.hint='等待设备确认。确认开始后，两列会重新计数。';
        run.waiting=request;refreshPractice();
        const valid=()=>checkRun===run&&run.waiting===request&&request.generation===inventoryVersion&&!!$('#practice');
        run.timeout=setTimeout(()=>{if(valid())void endFailedPractice(run,request);},5000);
        try{
            const result=await api(stop?'practice_stop':'practice_start',{confirmed:true,run:request.run,epoch:request.epoch});
            if(!valid())return;
            if(result?.type==='practice')practiceEvent(result);
            if(valid()&&stop&&!result?.uncertain){
                const final=await api('practice_summary',{run:request.run,epoch:request.epoch});
                if(valid()&&final)practiceEvent(final);
            }
            if(valid())await endFailedPractice(run,request);
        }catch(error){
            if(!valid())return;
            await endFailedPractice(run,request);
            if(checkRun===run&&!run.hid?.uncertain){
                if(!stop&&state.platform==='macos'&&!run.waiting)await recheckKeyAccess(run,true);
                if(checkRun===run&&!run.waiting&&!needsKeyAccess())throw error;
            }
        }
    },
    shortcuts:()=>{
        if(shortcut==='uncertain')throw Error('快捷键未确认释放，请完全退出轻遥');
        const next=shortcut!=='off'?'off':$('#wakeKey').value;
        const body=next==='off'?'注销打开轻遥和急停两组快捷键。':
            osKeys()+next+' 打开主页，'+osKeys()+'F8 急停。注册后其他应用可能无法再使用这些组合。唤起时只在本机核对来源应用，用于专属键位及私密清单判断。';
        confirmDialog('本次运行的快捷键','<p>'+h(body)+'</p>',next==='off'?'停用':'确认注册',async()=>{
            try{
                const out=await api('shortcut_save',{confirmed:true,value:next});
                shortcut=out.value;render();notify(next==='off'?'已注销快捷键':'本次运行有效');
            }catch(error){
                const status=await api('shortcut_state').catch(()=>null);
                if(status?.value==='uncertain'){
                    shortcut='uncertain';
                    if(!state.locked&&!state.private)render();
                }
                throw error;
            }
        });
    }
};}

document.addEventListener('visibilitychange',()=>{
    if(!document.hidden)return;
    if($('#keyReportPreview')){dropReport();dismiss();}
    if(checkRun){closePractice();if($('#practice'))dismiss();}
});
