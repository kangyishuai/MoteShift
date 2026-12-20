// A snapshot of audio metadata, never a microphone/output selection.
let equipment=null;
const accessCodes={allowed:'已允许',denied:'已拒绝',restricted:'受系统限制',undecided:'尚未决定',unknown:'待核对',unchecked:'需到系统核对'};
const accessLabel=key=>Object.hasOwn(accessCodes,key)?accessCodes[key]:accessCodes.unknown;
const deviceKinds={virtual:'系统标为虚拟',bluetooth:'蓝牙',network:'网络',aggregate:'聚合',other:'系统设备'};
function inspectFormat(row){
    const f=row.format;
    if(!f||!Number.isInteger(f.hz)||f.hz<1000||f.hz>768000||!Number.isInteger(f.channels)||f.channels<1||f.channels>256)return '默认格式未知';
    const sample=typeof f.sample==='string'&&/^[A-Z0-9]{1,16}$/.test(f.sample)?' · '+f.sample:'';
    return (f.hz/1000)+' kHz · '+f.channels+' 声道'+sample;
}
function audioRows(group,input){
    const hints={
        empty:input?'没有列出输入设备。检查系统声音设置里的输入列表，连接后再查。':'没有列出输出设备。接上音箱或耳机，检查系统的声音输出。',
        incomplete:'系统没有给出完整信息。检查连接，稍后再试。',
        changed:'检查期间设备或格式发生变化。稳定后再查。',
        limit:'设备超过 64 个，本次不显示该组。请在系统声音设置中查看。',
        skipped:'本次跳过输入格式查询。先核对麦克风权限，仍可手动编辑。'
    };
    const items=group?.items;
    const known=group?.status==='visible'&&Array.isArray(items)&&items.length>0&&items.length<=64&&
        items.every(r=>r&&Object.hasOwn(deviceKinds,r.kind)&&[true,false].includes(r.repeated)&&
            (r.name===null||typeof r.name==='string'&&r.name.trim()&&[...r.name].length<=128));
    const label=input?'系统输入':'系统输出';
    const rows=known?items.map((r,i)=>{
        const repeat=r.repeated?badge('重名','warn'):'';
        return '<div class="audio-device"><div><bdi>'+markedText(r.name||'名称不可显示 · '+(i+1))+'</bdi>'+
            '<small>'+h(deviceKinds[r.kind])+' · '+h(inspectFormat(r))+'</small></div>'+repeat+'</div>';
    }).join(''):'<p class="tip">'+h(Object.hasOwn(hints,group?.status)?hints[group.status]:hints.incomplete)+'</p>';
    return '<section class="audio-group"><h3>'+label+(known?' · '+items.length:'')+'</h3>'+rows+
        (known&&items.some(v=>v.repeated)?'<small>有同名设备。请在系统里核对或区分名称后再选。</small>':'')+'</section>';
}
function showAudioReport(c,data){
    const where=state.platform==='macos'?'系统设置 → 声音':'设置 → 系统 → 声音';
    const label='电脑麦克风 · '+accessLabel(c.access);
    const actions=c.access!=='allowed'?btn('help','麦克风设置','right','chip','data-key="microphone"'):'';
    const content='<div class="stack" id="equipment"><div class="spread"><b>'+h(label)+'</b>'+actions+'</div>'+
        '<small>本次检查 · '+h(new Date().toLocaleTimeString())+'。换设备时请到「'+where+'」核对。未收音、试听或试连服务。</small>'+
        audioRows(data.inputs,true)+audioRows(data.outputs,false)+
        '<p class="small">清单最多保留 60 秒。实际听写、播放和转接有各自的设备要求，可能只列其中一部分。换设备后请重新检查。</p>'+
        '<div class="actions">'+btn('equipmentSource','选择音源','right','chip')+btn('equipmentService','识别服务','right','chip')+
        btn('equipmentCable','声音转接','right','chip')+'</div></div>';
    confirmDialog('电脑音频设备',content,'重新核对',()=>restartAudio(c));
}
function dropEquipment(){
    const c=equipment;
    equipment=null;
    if(!c)return;
    clearTimeout(c.timer);
    const panel=$('#equipment');
    if(panel)panel.replaceChildren();
    if(c.token&&c.step!=='result')api('equipment_drop',{token:c.token}).catch(()=>{});
}
function closeEquipment(){
    if(!equipment)return;
    const shown=!!$('#equipment');
    dropEquipment();
    if(shown&&dom.dialog.open)dismiss();
}
document.addEventListener('visibilitychange',()=>{if(document.hidden)closeEquipment();});
function equipmentCurrent(c){
    return c&&equipment===c&&activeView===c.view&&state.revision===c.rev&&contextVersion===c.ctx&&
        state.monitored&&inventoryVersion===c.generation&&!state.locked&&!state.private&&
        dom.dialog.open&&!document.hidden&&document.hasFocus()&&performance.now()<c.until;
}
function equipmentTimer(c,until){
    clearTimeout(c.timer);c.until=until;
    c.timer=setTimeout(()=>{
        if(equipment!==c)return;
        closeEquipment();notify(c.step==='reading'?'系统查询未及时返回，请稍后重新检查':'检查已到期，请重新核对');
    },Math.max(0,until-performance.now()));
}
function equipmentReply(info){
    const c=equipment;
    if(!equipmentCurrent(c)||c.token!==info.token||c.step!=='reading'||!$('#equipment'))return;
    if(!info.data||info.access!==c.access||!c.inputs&&info.data.inputs?.status!=='skipped'){
        closeEquipment();notify('权限或范围已改变，请重新检查',true);return;
    }
    c.step='result';
    equipmentTimer(c,performance.now()+60000);
    showAudioReport(c,info.data);
}
async function restartAudio(c){
    if(!equipmentCurrent(c)||c.step!=='result')return;
    dropEquipment();
    await offerAudioCheck();
}
async function offerAudioCheck(){
    if(equipment||!state.monitored||state.private||state.locked||!dom.dialog.open||document.hidden||!document.hasFocus())return;
    const began=performance.now();
    const c={view:activeView,rev:state.revision,ctx:contextVersion,generation:inventoryVersion,step:'prepare'};
    equipment=c;equipmentTimer(c,began+12000);
    confirmDialog('电脑音频设备','<p id="equipment" role="status">正在核对本机授权范围，还没有读取设备清单。</p>',null,null);
    let preview;
    try{preview=await api('equipment_prepare',{revision:c.rev});}
    catch(e){if(equipment===c){closeEquipment();notify(e.message,true);}return;}
    const access=preview?.access,pc=state.platform==='windows';
    const valid=typeof preview?.token==='string'&&/^[a-f0-9]{32}$/.test(preview.token)&&
        Number.isInteger(preview.remaining)&&preview.remaining>0&&preview.remaining<=45000&&
        Object.hasOwn(accessCodes,access)&&pc===(access==='unchecked')&&preview.inputs===(pc||access==='allowed');
    if(!valid||!equipmentCurrent(c)||!$('#equipment')||performance.now()>=began+preview.remaining){
        if(preview?.token)api('equipment_drop',{token:preview.token}).catch(()=>{});
        if(equipment===c){closeEquipment();notify('检查已失效，请返回使用前检查',true);}return;
    }
    Object.assign(c,{step:'review',token:preview.token,access,inputs:preview.inputs});
    equipmentTimer(c,began+preview.remaining);
    const body='<div class="stack" id="equipment"><div class="tip">电脑麦克风 · '+h(accessLabel(access))+'</div>'+
        '<p>只在这台电脑查询'+(c.inputs?'输入和输出设备':'输出设备')+'的名称、类型和默认格式。名称可能包含个人信息。</p>'+
        (!c.inputs?'<small>当前权限未确认，跳过输入格式查询。</small>':'')+
        '<small>不录音，不播放，不连接服务，不修改默认设备。关闭、失焦或到期后清空。清单不会加入诊断。</small></div>';
    confirmDialog('核对本机音频设备',body,'读取设备信息',async()=>{
        if(!equipmentCurrent(c)||c.step!=='review'||$('#equipment')?.innerHTML!==shown)
            throw Error('音频检查已失效');
        c.step='reading';equipmentTimer(c,performance.now()+12000);
        confirmDialog('正在读取设备信息','<p id="equipment" role="status">正在比对两次设备信息。可随时关闭，关闭后不显示迟到的结果。</p>',null,null);
        try{
            await api('equipment_check',{token:c.token,access:c.access,inputs:c.inputs,revision:c.rev,confirmed:true});
        }catch(e){
            if(equipment===c&&c.step==='reading'){closeEquipment();notify(e.message,true);}
        }
    });
    const shown=$('#equipment').innerHTML;
    dom.dialog.querySelector('[data-action=dismiss]')?.focus();
}
function audioSettings(panel){
    if(!equipmentCurrent(equipment)||equipment.step!=='result')return;
    guideLocation(panel);
}
