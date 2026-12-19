// Separate counters: foreground key events are never proof of HID source.
let checkRun=null,checkSerial=0,shortcut='off';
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
function batteryText(){
    const value=voiceStatus.battery,age=voiceStatus.batteryAge;
    if(value==null||!device.matched)return '电量未知 · 连接语音服务后尝试读取';
    const at=new Date(Date.now()-Number(age||0)*1000);
    return (value<=20?'电量偏低 · ':'电量 ')+value+'% · '+at.toLocaleTimeString([],{hour:'2-digit',minute:'2-digit',second:'2-digit'})+' 读取';
}
function checkRows(){
    if(!checkRun)return '';
    const hardware=checkRun.hid?.rows||[];
    const seen=keyOrder.filter((k,i)=>i<5||checkRun.window[k]||hardware.some(n=>n.key===k&&(n.press||n.orphan)));
    return '<table class="keyCounts"><thead><tr><th>位置</th><th>窗口</th><th>遥控器</th><th>连发</th><th>长按</th></tr></thead><tbody>'+
        seen.map(k=>{
            const raw=hardware.find(v=>v.key===k);
            const data=checkRun.window[k];
            return '<tr '+(checkRun.last===k?'class="latest"':'')+'><th>'+h(positionNames[k])+'</th><td>'+h(data?.pairs||0)+'</td>'+
                [raw?.pairs,raw?.repeats,raw?.hold].map(n=>'<td>'+h(n??'—')+'</td>').join('')+'</tr>';
        }).join('')+'</tbody></table>';
}
function refreshPractice(){
    if(!checkRun||!$('#practice'))return;
    $('#keyCounts').innerHTML=checkRows();
    const key=checkRun.last;
    const raw=checkRun.hid?.rows?.find(v=>v.key===key);
    $('#practiceKey').textContent=key?positionNames[key]:'请轻按方向键';
    $('#practiceHint').textContent=checkRun.hint;
    $('#deviceHint').textContent=(checkRun.hid?.label||'仅观察本窗口，无法区分遥控器和普通键盘。')+
        (raw?.duration!=null?' · 最近一次 '+raw.duration+' 毫秒':'')+(raw?.orphan?' · 有未配对的松开事件':'');
    const b=$('#practiceAction');
    b.textContent=checkRun.hid?.active?'停止只读验键':'只读核对遥控器';
    b.disabled=!!checkRun.waiting||(!checkRun.hid?.active&&(!device.matched||state.private||state.locked));
}
function observePractice(e,down){
    if(!checkRun||!$('#practice'))return false;
    if(e.key==='Escape'){e.preventDefault();if(down)dismiss();return true;}
    const key=keyMap[e.code];
    if(!key)return false;
    e.preventDefault();e.stopPropagation();
    const group=checkRun.window;
    const row=group[key]??={held:false,pairs:0};
    if(down)row.held=true;
    else if(row.held){row.held=false;row.pairs++;}
    checkRun.last=key;
    checkRun.hint=down?(e.repeat?'窗口收到连发':'窗口收到按下'):'窗口收到松开。没有触发自定义动作。';
    refreshPractice();return true;
}
function practiceEvent(data){
    if(data.uncertain)notify('未确认释放遥控器，请退出轻遥',true);
    if(!checkRun||!$('#practice')||!data)return;
    if(checkRun.hid?.epoch!==data.epoch)return;
    checkRun.hid=data;
    if(data.key)checkRun.last=data.key;
    refreshPractice();
}
function closePractice(){
    if(!checkRun)return;
    const run=checkRun;checkRun=null;
    if(run.hid?.active||run.waiting){
        notify('正在停止只读核对');
        api('practice_stop',{run:run.id}).then(data=>{
            if(data?.uncertain)notify('未确认释放遥控器，请退出轻遥',true);
            else if(!checkRun)notify('只读核对已停止');
        }).catch(()=>notify('未收到停止回执，请退出轻遥',true));
    }
}
function practice(){
    closePractice();
    checkRun={id:++checkSerial,hint:'仅本窗口计数，不触发动作。',window:{}};
    confirmDialog('练习按键',
        '<div id="practice" tabindex="0" class="panel inset" role="group" aria-label="按键练习区"><h2 id="practiceKey"></h2><p id="practiceHint" class="small" role="status"></p></div>'+
        '<div id="keyCounts"></div><div class="spread"><p id="deviceHint" class="small"></p>'+
        btn('observeKeys','只读核对遥控器','','chip','id="practiceAction"')+'</div>'+
        '<p class="small">窗口和遥控器分别统计完整的按下与松开。只读核对限前台 60 秒，需要唯一的 RC003。</p>'+
        '<p class="alert">系统仍可能响应原键。请不要按电源和音量键。失焦或按 Esc 会停止。</p>',null,null);
    refreshPractice();$('#practice').focus();
}
function keyActions(){return {
    practice,
    observeKeys:async()=>{
        const run=checkRun;if(!run||run.waiting)return;
        run.waiting=true;refreshPractice();
        const stop=run.hid?.active;
        try{
            if(!stop)run.id=++checkSerial;
            const result=await api(stop?'practice_stop':'practice_start',{confirmed:true,run:run.id});
            if(checkRun!==run||!$('#practice'))return;
            if(result?.uncertain)notify('未确认释放遥控器，请退出轻遥',true);
            if(result?.type==='practice')run.hid=result;
            else if(stop&&run.hid)run.hid={...run.hid,active:false,label:result?.uncertain?'未确认释放，请退出轻遥':'观察已停止'};
            if(!stop){run.window={};run.last=null;}
            $('#practice').focus();
        }finally{run.waiting=false;refreshPractice();}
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
