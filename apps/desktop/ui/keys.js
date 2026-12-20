// Separate counters: foreground key events are never proof of HID source.
let checkRun=null,checkSerial=0,shortcut='off',releaseBlocked=false;
const keyOrder=['up','down','left','right','ok','back','home','menu','voice','volumeUp','volumeDown','tv'];
const osKeys=()=>state.platform==='macos'?'Control + Shift + ':'Ctrl + Shift + ';
function keySettings(){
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
function checkRows(){
    if(!checkRun)return '';
    const hid=checkRun.hid;
    const seen=keyOrder.filter((k,i)=>i<5||checkRun.window[k]||hid?.rows?.some(n=>n.key===k&&(n.press||n.orphan)));
    return '<table class="keyCounts"><thead><tr><th>位置</th><th>窗口</th><th>遥控器</th><th>设备观察</th></tr></thead><tbody>'+
        seen.map(k=>{
            const raw=hid?.rows?.find(v=>v.key===k),data=checkRun.window[k];
            const odd=data&&((data.press>data.pairs&&!data.held)||data.orphan||data.repeats);
            return '<tr '+(checkRun.last===k?'class="latest"':'')+'><th scope="row">'+h(positionNames[k])+'</th>'+
                '<td>'+h(data?.pairs??0)+(odd?'<small>'+h(captionForKey(data,!hid||hid.active))+'</small>':'')+'</td>'+
                '<td>'+h(raw?.pairs??'—')+'</td><td>'+h(captionForKey(raw,hid?.active))+'</td></tr>';
        }).join('')+'</tbody></table>';
}
function practiceOverview(){
    const hid=checkRun.hid,t=hid?.summary;
    if(releaseBlocked||hid?.uncertain)return '<p class="badtext">未确认停止，请退出轻遥再检查。此轮不可导出。</p>';
    if(!t)return '<p class="small">只统计窗口事件，未核对来源。普通键盘也会计入。</p>';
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
function refreshPractice(){
    if(!checkRun||!$('#practice'))return;
    const hid=checkRun.hid,key=checkRun.last;
    $('#keyCounts').innerHTML=checkRows();
    $('#keyOverview').innerHTML=practiceOverview();
    const raw=hid?.rows?.find(v=>v.key===key);
    $('#practiceKey').textContent=key?positionNames[key]:hid&&!hid.active?'本轮已停止':'请轻按方向键';
    $('#practiceHint').textContent=checkRun.hint;
    $('#deviceHint').textContent=(hid?.label||'仅观察窗口')+(raw?.duration!=null?' · 最近一次按住 '+raw.duration+' 毫秒':'');
    const b=$('#practiceAction');
    b.textContent=releaseBlocked?'请先退出轻遥':hid?.active?'停止并查看':hid?'重新验键':'只读核对遥控器';
    b.disabled=releaseBlocked||!!checkRun.waiting||!!hid?.uncertain||(!hid?.active&&(!device.matched||state.private||state.locked));
    const preview=$('#practiceReport');
    preview.hidden=releaseBlocked||!hid?.reviewable||hid.active||!!hid.uncertain||checkRun.generation!==inventoryVersion;
    preview.disabled=!!checkRun.waiting;
}
function windowPractice(row,down,repeat){
    if(down){
        if(repeat||row.held)row.repeats++;
        else{row.held=true;row.press++;}
    }else if(row.held){row.held=false;row.pairs++;}
    else row.orphan++;
}
function observePractice(e,down){
    if(!checkRun||!$('#practice'))return false;
    if(e.key==='Escape'){e.preventDefault();if(down)dismiss();return true;}
    if(checkRun.hid&&!checkRun.hid.active)return false;
    const key=e.key==='Enter'?'ok':keyMap[e.code];
    if(!key)return false;
    e.preventDefault();e.stopPropagation();
    const row=checkRun.window[key]??={held:false,pairs:0,press:0,repeats:0,orphan:0};
    windowPractice(row,down,e.repeat);
    checkRun.last=key;
    checkRun.hint=down?(e.repeat?'窗口收到连发':'窗口收到按下'):'窗口收到松开。没有触发动作。';
    refreshPractice();return true;
}
function practiceEvent(data){
    if(data?.uncertain){releaseBlocked=true;notify('未确认释放遥控器，请退出轻遥',true);refreshPractice();}
    const run=checkRun;
    if(!run||!dom.dialog.open||run.waiting?.kind==='discard'||!$('#practice')||data?.type!=='practice'||data.run!==run.id||
        run.generation!==inventoryVersion||!data.epoch||!Number.isSafeInteger(data.sequence)||data.sequence<0)return;
    const old=run.hid;
    if(old&&(old.epoch!==data.epoch||!old.active||data.sequence<=old.sequence))return;
    run.hid=data;
    if(!data.active||run.waiting?.kind==='start'){
        run.waiting=null;
        clearTimeout(run.timeout);
        $('#practice')?.focus({preventScroll:true});
    }
    if(data.key)run.last=data.key;else if(data.active)run.hint="仅计数，不触发自定义动作。";
    if(!data.active){
        if(data.uncertain){run.hint='未确认停止，请从托盘或菜单栏退出轻遥。';refreshPractice();return;}
        for(const row of Object.values(run.window))row.held=false;
        run.hint='已停止计数。两列只比较完整按放。';
        clearTimeout(run.expiry);
        run.expiry=setTimeout(()=>{
            if(checkRun!==run||run.hid!==data)return;
            run.hid=null;run.window={};run.last=null;run.generation=null;run.hint='验键结果已过期。';
            refreshPractice();
        },90000);
    }
    refreshPractice();
}
function closePractice(){
    if(!checkRun)return;
    const run=checkRun;checkRun=null;clearTimeout(run.expiry);clearTimeout(run.timeout);
    if(run.hid?.active||run.waiting){
        api('practice_stop',{run:run.id,epoch:run.hid?.epoch,discard:true}).then(data=>{
            if(data?.uncertain)notify('未确认释放遥控器，请退出轻遥',true);
            else if(!checkRun)notify('只读核对已停止');
        }).catch(()=>notify('未收到停止回执，请退出轻遥',true));
    }else if(run.hid)api('practice_forget',{run:run.id,epoch:run.hid.epoch}).catch(()=>{});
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
        '<div id="practice" tabindex="0" class="panel inset" role="group" aria-label="按键练习区"><h2 id="practiceKey"></h2><p id="practiceHint" class="small" role="status"></p></div>'+
        '<div class="spread key-trial"><div><b>设备核对</b><p id="deviceHint" class="small"></p></div><div class="actions">'+
        btn('observeKeys','只读核对遥控器','','chip','id="practiceAction"')+
        btn('keyReport','预览设备计数','note','chip','id="practiceReport" hidden')+'</div></div>'+
        '<div id="keyOverview" class="tip"></div><div id="keyCounts"></div>'+
        '<p class="small">窗口与遥控器分别统计完整按放。设备观察最多 60 秒。点击停止后可单独预览设备计数。</p>',null,null);
    refreshPractice();$('#practice').focus();
}
async function endFailedPractice(run,request){
    if(checkRun!==run||run.waiting!==request)return;
    clearTimeout(run.timeout);
    const abort={kind:'discard'};
    run.waiting=abort;
    run.hint='核对中断，正在确认已停止…';refreshPractice();
    const now=()=>checkRun===run&&run.waiting===abort;
    const uncertain=()=>{
        if(!now())return;
        run.waiting=null;run.generation=null;releaseBlocked=true;
        run.hid={active:false,uncertain:true,reviewable:false,label:'未确认停止，请退出轻遥'};
        run.hint='请从菜单栏或托盘退出轻遥，再核对遥控器状态。';
        refreshPractice();
    };
    run.timeout=setTimeout(uncertain,3500);
    try{
        const end=await api('practice_stop',{run:run.id,epoch:run.hid?.epoch,discard:true});
        if(!now())return;
        if(end?.uncertain!==false){uncertain();return;}
        run.waiting=null;run.hid=null;run.generation=null;
        run.hint='本次未完成，已确认停止。仅统计窗口事件。';
        refreshPractice();
    }catch{uncertain();}
    finally{if(checkRun===run&&run.waiting==null)clearTimeout(run.timeout);}
}
function keyActions(){return {
    practice,keyReport:reviewKeys,
    observeKeys:async()=>{
        const run=checkRun;if(!run||releaseBlocked||run.waiting||run.hid?.uncertain)return;
        const stop=run.hid?.active;
        if(!stop){
            clearTimeout(run.expiry);
            run.id=++checkSerial;run.generation=inventoryVersion;run.window={};run.last=null;run.hid=null;
            run.hint='等待设备确认。窗口和遥控器分开计数。';
        }
        const request={kind:stop?'stop':'start'};
        run.waiting=request;refreshPractice();
        const valid=()=>checkRun===run&&run.waiting===request&&run.generation===inventoryVersion&&!!$('#practice');
        run.timeout=setTimeout(()=>{if(valid())endFailedPractice(run,request);},5000);
        try{
            const result=await api(stop?'practice_stop':'practice_start',{confirmed:true,run:run.id,epoch:run.hid?.epoch});
            if(!valid())return;
            if(result?.type==='practice')practiceEvent(result);
            if(valid()&&stop&&!result?.uncertain){
                const final=await api('practice_summary',{run:run.id,epoch:run.hid?.epoch});
                if(valid()&&final)practiceEvent(final);
            }
            if(valid())await endFailedPractice(run,request);
        }catch(error){
            if(!valid())return;
            await endFailedPractice(run,request);
            if(checkRun===run&&!run.hid?.uncertain)throw error;
        }
    },
    shortcuts:()=>{
        const next=shortcut!=='off'?'off':$('#wakeKey').value;
        const body=next==='off'?'注销打开轻遥和急停两组快捷键。':
            osKeys()+next+' 打开主页，'+osKeys()+'F8 急停。注册后其他应用可能无法再使用这些组合。唤起时只在本机核对来源应用，用于专属键位及私密清单判断。';
        confirmDialog('本次运行的快捷键','<p>'+h(body)+'</p>',next==='off'?'停用':'确认注册',async()=>{
            const out=await api('shortcut_save',{confirmed:true,value:next});
            shortcut=out.value;render();notify(next==='off'?'已注销快捷键':'本次运行有效');
        });
    }
};}

document.addEventListener('visibilitychange',()=>{
    if(!document.hidden)return;
    if($('#keyReportPreview')){dropReport();dismiss();}
    if(checkRun){closePractice();if($('#practice'))dismiss();}
});
