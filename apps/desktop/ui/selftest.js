// Loaded only by --self-test, in an isolated database and invisible WebView.
// Use the real IPC, DOM renderer and callback path with synthetic text.
class CheckFailure extends Error {}
function offlineReason(issue){
    if(issue instanceof BridgeFailure){
        if(!['timeout','refused'].includes(issue.kind)||!Number.isSafeInteger(issue.id)||issue.id<=0)return 'ipc';
        return 'ipc-'+issue.kind+'-'+issue.id;
    }
    return issue instanceof CheckFailure&&/^[a-zA-Z0-9_-]{1,63}$/.test(issue.message)?issue.message:'ipc';
}
async function checkLocalView(){
    const check=(ok,step)=>{if(!ok)throw new CheckFailure(step);};
    async function denied(method,params={},request=api){
        try{await request(method,params);}catch(e){
            if(e instanceof BridgeFailure&&e.kind==='refused')return;
            throw e;
        }
        throw new CheckFailure('unexpected-'+method);
    }
    // A rejected Promise alone is not a verified refusal. No IPC is sent
    // by these fixtures and the normal sequence numbers remain unchanged.
    const timeout=new BridgeFailure('timeout',18,'fixture');
    const rejected=new BridgeFailure('refused',15,'fixture');
    await denied('fake',{},async()=>{throw rejected;});
    check(offlineReason(timeout)==='ipc-timeout-18'&&offlineReason(rejected)==='ipc-refused-15',
        'fixed-ipc-labels');
    check(offlineReason(Error('private'))==='ipc'&&offlineReason(new CheckFailure('invalid detail'))==='ipc'&&
        offlineReason(new CheckFailure('dictionary-json'))==='dictionary-json'&&
        offlineReason(new BridgeFailure('detail',19,'hidden'))==='ipc','fixed-error-labels');
    for(const issue of [timeout,Error('local transport')]){
        let caught;
        try{await denied('fake',{},async()=>{throw issue;});}catch(e){caught=e;}
        check(caught===issue,'no-false-refusal');
    }
    check(!state.capture&&state.draft===''&&state.preferences.boundary==='local','initial');
    for(const key of Object.keys(pages)){
        page=key;render();
        check($('h1')?.textContent===pages[key],'render-'+key);
        if(key==='home'||key==='remote')checkHandset(check,dom.page,'key');
        if(key==='home')checkHomeHints(check);
        check($$('button[data-action]').every(b=>typeof actions[b.dataset.action]==='function'),'button-'+key);
    }
    check(state.asrStatus==='configured','guide-config');
    testRecognizerPoint(check);
    {
        const link=$('a.skip'),start=location.href;
        const click=new MouseEvent('click',{bubbles:true,cancelable:true});
        link.focus();link.dispatchEvent(click);
        check(click.defaultPrevented&&document.activeElement===dom.page&&location.href===start&&
            dom.page.scrollTop===0,'main-content-without-reload');
    }
    checkVoiceOffers(check);
    await checkReadingTrial(check);
    checkSwitchChoices(check);
    for(const cmd of ['windows','leave_windows','focus','switch_list','switch_focus','pointer_list','pointer_action']){
        await denied(cmd,{confirmed:true,read:true,revision:state.revision,id:'offline'});
    }
    {
        const baseOpen={config:state.revision,editorView:state.editorView,choice:{app:'codex',link:false,task:null}};
        await denied('launch',{app:'codex'});
        await denied('task_open',{id:'test',revision:1});
        const openingId=newOpenOwner();
        check(/^open-[0-9a-f]{32}$/.test(openingId)&&newOpenOwner()!==openingId,'opening-address');
        await denied('task_open_prepare',{...baseOpen,owner:openingId,review:true});
        await api('task_open_drop',{owner:openingId});
        await denied('task_open_confirm',{...baseOpen,owner:'open-'+'a'.repeat(32),confirmed:true});
        check(Object.values((await api('apps')).installed).every(v=>!v),'app-check-offline');
        const taskStub={id:'stub',revision:1,provider:'codex',reference:'item',title:'示例',state:'unknown',project:'项目'};
        const choice=openChoice('codex',taskStub);
        check(choice.link===(state.platform==='macos')&&!openChoice('codex',{...taskStub,pinned:true}).link&&
            !openChoice('codex').link&&!sameOpening(choice,{...choice,extra:'a'}),'local-app-intent');
        check(openingMatches({choice},{items:[taskStub]})&&!openingMatches({choice},{items:[{...taskStub,revision:2}]}),'app-original-task');
    }
    await checkDictionaryBridge(check,denied);
    await checkRestoreBridge(check,denied);
    await checkHistoryBridge(check,denied);
    await checkPromptBridge(check,denied);
    await checkFlows(check,denied);
    await denied('recognizer_point',{operation:'remember',confirmed:true,revision:state.revision});
    check(deviceKind(device)==='absent'&&deviceKind({})==='uncertain'&&deviceKind({matched:true,count:2})==='multiple','guide-device');
    const found={matched:true,count:1};
    const guideItems=(extra,d=found)=>checklist({...state,platform:'macos',...extra},d);
    check(guideItems({}).some(i=>i.action==='bluetooth')&&guideItems({}).some(i=>i.action==='read'),'guide-access');
    check(guideItems({platform:'windows'}).every(i=>!['read','bluetooth','accessibility'].includes(i.action)),'guide-win');
    check(guideItems({platform:'windows',preferences:{...state.preferences,microphone:'computer'}}).some(i=>i.action==='voice'&&i.flag==='权限未检测'),'guide-mic');
    check(guideItems({private:true}).every(i=>i.action==='privacy')&&!guideItems({locked:true}).length,'guide-private');
    check(guideItems({asrStatus:'blocked'}).some(i=>i.flag==='设置不匹配'),'guide-scope');
    check(guideItems({asrStatus:'missing'}).some(i=>i.flag==='未选择'),'guide-missing');
    showGuide();
    check(!!$('#guide [data-key=pairing]')&&!$('#guide [data-key=practice]'),'guide-action');
    checkAccessGuide(check);
    dismiss();
    checkPairingHelp(check);
    await checkRadioGuide(check);
    soundPanel={};
    const soundKey=down=>voiceKey(new KeyboardEvent(down?'keydown':'keyup',{code:'F5',key:'F5',cancelable:true}),down);
    check(soundKey(true),'sound-hold');
    soundPanel=null;
    check(soundKey(false)&&!soundKey(false),'sound-release');
    checkSoundRecovery(check);
    const sampleCheck={released:true,first_us:165100,last_us:3690100,max_gap_us:15000,
        held_us:3705000,packets:236,samples:56640,peak:32768,clipped:1};
    check(soundReading(sampleCheck)&&soundResult(sampleCheck).includes('3.540 秒')&&
        soundResult(sampleCheck).includes('165.1 毫秒'),'meter-local-facts');
    check(!soundReading({...sampleCheck,held_us:6000000})&&!soundReading({...sampleCheck,released:false})&&
        !soundReading({...sampleCheck,body:'not permitted'})&&!soundReading({...sampleCheck,packets:235}),'meter-failed-shape');
    const quietCheck={...sampleCheck,peak:0,clipped:0};
    const emptyCheck={...quietCheck,first_us:null,last_us:null,max_gap_us:null,packets:0,samples:0};
    const singleCheck={...quietCheck,packets:1,samples:240,first_us:10000,last_us:10000,max_gap_us:null,held_us:10000};
    const tiedCheck={...singleCheck,packets:2,samples:480,max_gap_us:0};
    const tailCheck={...tiedCheck,last_us:89999,max_gap_us:79999};
    check(soundReading(singleCheck)&&soundResult(singleCheck).includes('仅一包')&&
        soundResult(singleCheck).includes('与松键通知同一微秒')&&soundDurations(singleCheck).includes('少 5.0 毫秒')&&
        soundReading(tiedCheck)&&soundResult(tiedCheck).includes('0.0 毫秒')&&
        soundReading(tailCheck)&&lastPacket(tailCheck)==='松键通知后 79.999 毫秒'&&
        lastPacket(sampleCheck)==='松键通知前 14.9 毫秒'&&soundDurations(sampleCheck).includes('多 165.0 毫秒')&&
        soundDurations(emptyCheck)===''&&lastPacket(emptyCheck)==='未收到'&&
        soundMillis(1)==='0.001 毫秒','meter-gap-cases');
    const lastTick={...quietCheck,first_us:0,last_us:5985000,max_gap_us:15000,
        packets:400,samples:96000,held_us:5999999};
    const plusOne={...singleCheck,held_us:15001};
    check(soundReading(lastTick)&&soundResult(lastTick).includes('5.999999 秒')&&
        soundResult(lastTick).includes('6.000 秒')&&soundDurations(lastTick).includes('少 0.001 毫秒')&&
        soundReading(plusOne)&&soundResult(plusOne).includes('0.015001 秒')&&
        soundDurations(plusOne).includes('多 0.001 毫秒'),'meter-no-rounding-at-cutoff');
    const edgeCheck={...tiedCheck,packets:3,samples:720,last_us:40001,max_gap_us:15001};
    check(soundReading(edgeCheck)&&!soundReading({...edgeCheck,max_gap_us:15000})&&
        !soundReading({...tailCheck,last_us:90000,max_gap_us:80000})&&
        !soundReading({...sampleCheck,last_us:6000000,held_us:5999999,max_gap_us:5000000})&&
        !soundReading({...singleCheck,max_gap_us:0})&&!soundReading({...tiedCheck,max_gap_us:1})&&
        !soundReading({...emptyCheck,last_us:0})&&!soundReading({...sampleCheck,max_gap_us:'15000'})&&
        !soundReading({...sampleCheck,last_us:165099})&&!soundReading({...sampleCheck,max_gap_us:null}),
        'meter-impossible-intervals');
    check(soundReading(quietCheck)&&soundReading(emptyCheck)&&soundResult(quietCheck).includes('静音')&&
        soundResult(emptyCheck).includes('未收到音频包'),'meter-empty-distinct');
    await denied('soundcheck_prepare',{revision:state.revision,editorView:state.editorView});
    await denied('soundcheck_confirm',{token:'none',revision:state.revision,editorView:state.editorView,permission:false,confirmed:true});
    await api('soundcheck_drop',{token:'none'});
    await denied('equipment_prepare',{revision:state.revision});
    await denied('equipment_check',{token:'closed',confirmed:true,revision:state.revision});
    check(accessLabel('denied')==='已拒绝'&&accessLabel('undecided')==='尚未决定'&&deviceAccessLabel({radioAccess:'restricted'},'bluetooth')==='受系统限制','audio-permission');
    const sampleDevice={name:'<img src=x>',kind:'virtual',format:{hz:48000,channels:2,sample:'I16'},repeated:true};
    const sampleAudio=audioRows({status:'visible',items:[sampleDevice]},false);
    check(sampleAudio.includes('重名')&&sampleAudio.includes('48 kHz · 2 声道 · I16')&&!sampleAudio.includes('<img'),'audio-equipment');
    check(audioRows({status:'skipped',items:[sampleDevice]},true).includes('跳过输入')&&
        !audioRows({status:'changed',items:[sampleDevice]},true).includes('48 kHz')&&
        inspectFormat({...sampleDevice,format:{hz:1,channels:0}})==='默认格式未知','audio-change');
    page='settings';tab='general';render();
    const macBuild={source:'0123456789abcdef'.repeat(4),platform:'macos',profile:'release',arch:'aarch64'};
    const pcBuild={source:null,platform:'windows',profile:'debug',arch:'x86_64'};
    check(developmentLabel(macBuild,'macos')==='提交 0123456789ab · Mac arm64 · 优化版'&&
        developmentLabel(pcBuild,'windows')==='本地源码 · 未标注提交 · Windows x64 · 调试版','running-build-label');
    check(developmentLabel({...macBuild,source:'<img>'.repeat(8)},'macos').startsWith('本地源码')&&
        developmentLabel(macBuild,'windows')==='构建信息未核对'&&
        developmentLabel({...pcBuild,profile:'other'},'windows')==='构建信息未核对','running-build-invalid');
    check(developmentLabel({...pcBuild,source:'local-0123456789ab'},'windows').startsWith('本地编号 0123456789ab'),'running-build-local');
    const running=developmentLabel(state.build,state.platform);
    check(running!=='构建信息未核对'&&(!runningBuild()||$('#page .running-build')?.textContent.includes(running)),'running-build-general');
    const pickedMic=$('#mic'),oldValue=pickedMic.value;
    pickedMic.value=oldValue==='remote'?'computer':'remote';
    showGuide();guideLocation('general');
    check(pickedMic===$('#mic')&&pickedMic.value!==oldValue&&!dom.dialog.open,'audio-preserve-settings');
    showGuide();guideLocation('service');
    check(dom.dialog.open&&$('#dialogTitle').textContent==='离开通用设置'&&$('#mic')===pickedMic,'audio-unsaved');
    dismiss();
    await denied('help',{key:'pairing'});await denied('help',{key:'arbitrary'});
    await denied('help',{key:'show_app'});
    check(!!$('#page [data-key=show_app]')===(state.platform==='macos'),'reveal-own-package');
    page='settings';tab='data';render();
    check(state.version!=='0.0.0'||$('#page .running-build')?.textContent.includes(running),'running-build-versions');
    check($('[data-action="updateOnline"]').disabled&&!$('[data-action="updateLocal"]').disabled,'manual-check');
    for(const kind of ['online','local','other']){
        await denied('update_prepare',{kind,revision:state.revision,current:state.version,version:'1.2.3',digest:'1'.repeat(64),choose:true});
    }
    await denied('update_confirm',{token:'none',confirmed:true});
    await denied('pickUpdate');
    await denied('update_choose',{choose:true,revision:state.revision,current:state.version,version:'1.2.3',digest:'1'.repeat(64)});
    check(state.nextLight===false,'default-resident');
    await checkPreferenceReplies(check,denied);
    const service=state.preferences.services[0];
    page='settings';tab='service';render();
    check(!!$('#probeStatus')&&!!$('[data-action="addModelHost"]'),'service-list');
    check(modelLabel({id:'demo',providerID:'sample',variant:'tiny'})==='sample · demo · tiny','model-label');
    check(!isModelHost(service)&&modelHosts().length===0,'no-auto-host');
    check(!realtimeService({...service,model:streamMarker})&&!!$('[data-action=addLive]'),'no-auto-stream');
    registerRealtime();
    check(!$('#liveEndpoint').value&&!$('#svcKind')&&!$('#svcMapping'),'stream-blank');
    $('#liveEndpoint').value='ws://example.invalid:7000/';
    let invalidStream=false;
    try{await dialogCommit();}catch{invalidStream=true;}
    check(invalidStream,'stream-address');
    dismiss();
    for(const type of ['live_prepare','live_confirm'])await denied(type,{confirmed:true,revision:state.revision,service:'missing'});
    serviceDialog();
    const ttsKind=$('#svcKind');
    ttsKind.value='tts';ttsKind.dispatchEvent(new Event('change'));
    check(!$('#svcMapping')&&$('#svcURL').placeholder.endsWith('/audio/speech')&&serviceForm('example').kind==='tts','tts-form');
    dismiss();
    for(const kind of ['tts_prepare','tts_generate','tts_outputs','tts_play'])await denied(kind,{confirmed:true,job:'unknown',revision:state.revision});
    const sampleSpeech=voiceStatus;
    state.readAloud=true;
    voiceStatus={phase:'idle',speech:{phase:'request',job:'test',service:'sample',voice:'example'}};
    check(!narrationControls().includes('outputChoice')&&narrationControls().includes('停止生成'),'tts-wait');
    voiceStatus.speech.phase='ready';voiceStatus.speech.duration=1200;
    check(narrationControls().includes('outputChoice')&&!narrationControls().includes('tts_play'),'tts-ready');
    state.readAloud=false;voiceStatus=sampleSpeech;
    const sample={id:'example',providerID:'demo'},other={...sample,variant:'light'};
    const modelTask={state:'running',catalog:{identity:'demo',until:performance.now()+55000,models:{selected:sample,choices:[sample,other]}}};
    const boundary=state.preferences.boundary;
    check(!modelSwitchControls(modelTask,'').includes('nextModel'),'model-local');
    state.preferences.boundary='cloud';
    const box=document.createElement('div');
    const sideA='🌲 先别发 Git 参数 -0.05 <button>🌲',sideB='🌲 先发 JIT 参数 0.5 <button>🌲';
    const details=[{kind:'quantity',label:'数字',before:{part:1,text:'-0.05'},after:{part:1,text:'0.5'}},{kind:'negative',label:'否定词',before:{part:1,text:'别发'}}];
    box.innerHTML=comparison(sideA,sideB,details);
    const sides=box.querySelectorAll('.comparison p');
    check(sides[0].textContent===sideA&&sides[1].textContent===sideB&&box.querySelectorAll('del').length>=2&&!box.querySelector('.comparison button')&&box.querySelectorAll('button').length===2,'review-visible');
    check(markedText('a\u202Eb').includes('U+202E')&&!markedText('<b>').includes('<b>')&&textDiff('甲'.repeat(850),'乙'.repeat(850)).coarse,'review-limits');
    const words=textDiff('先别发 Git -0.05 --mode safe','先发 JIT 0.5 --mode fast');
    check(words.before.includes('<del>safe</del>')&&words.after.includes('<ins>fast</ins>')&&words.before.includes('<del>-0.05</del>'),'review-token');
    let reviewed=null;
    reviewDialog('核对模拟文字','',sideA,sideB,details,'采用',v=>{reviewed=v;});
    const submitReview=dom.dialog.querySelector('[data-action=accept]');
    const reviewBoxes=$$('#textReview [data-review]');
    check(submitReview.disabled&&reviewBoxes.length===2,'review-empty');
    reviewBoxes[1].click();check(submitReview.disabled&&!reviewed,'review-partial');
    reviewBoxes[0].click();check(!submitReview.disabled,'review-both');
    reviewBoxes[0].click();check(submitReview.disabled,'review-again');
    reviewBoxes[0].click();await actions.accept(submitReview);
    check(reviewed?.join(',')==='quantity,negative'&&!dom.dialog.open,'review-finished');
    const fieldData={title:'<button>test</button>',choices:[{label:'<img src="x">'},{label:'B'},{label:'C'}],min:1,max:2,multi:true};
    box.innerHTML=questionField(fieldData,1);
    const marks=box.querySelectorAll('button'),fieldGroup=box.querySelector('fieldset');
    check(!box.querySelector('img')&&marks.length===3&&marks[0].textContent.includes('<img')&&!box.querySelector('[aria-pressed=true]'),'form-labels');
    check(toggleChoice(marks[0],fieldGroup)&&toggleChoice(marks[1],fieldGroup)&&!toggleChoice(marks[2],fieldGroup),'form-limit');
    check(toggleChoice(marks[1],fieldGroup)&&toggleChoice(marks[2],fieldGroup),'form-clear');
    fieldGroup.dataset.many='false';
    check(toggleChoice(marks[1],fieldGroup)&&box.querySelectorAll('[aria-pressed=true]').length===1,'form-single');
    const viewOwner={id:'fake-task',revision:1,provider:'opencode',reference:'ses_1'};
    const viewNode=document.createElement('div');
    Object.assign(viewNode.dataset,{owner:viewOwner.id,reference:viewOwner.reference,revision:'1',config:String(state.revision)});
    check(matchesQuestions(viewNode,{items:[viewOwner]})&&!matchesQuestions(viewNode,{items:[]})&&
        !matchesQuestions(viewNode,{items:[{...viewOwner,revision:2}]})&&!matchesQuestions(viewNode,{items:[{...viewOwner,id:'other'}]}),'form-identity');
    box.innerHTML=modelSwitchControls(modelTask,'');
    check(box.querySelector('select')?.value===''&&box.querySelectorAll('option').length===2&&!box.querySelector('[value="m0"]'),'model-explicit');
    check(!modelSwitchControls({...modelTask,pending:{}},'').includes('nextModel')&&!modelSwitchControls({...modelTask,state:'approval'},'').includes('nextModel'),'model-hold');
    modelTask.catalog.until=performance.now()+50;
    check(!modelSwitchControls(modelTask,'').includes('nextModel'),'model-expiry');
    state.preferences.boundary=boundary;
    modelHostDialog();
    check(!!$('#ocOrigin')&&!$('#ocOrigin').value,'no-default-port');dismiss();
    serviceDialog(service.id,true);
    $('#svcResult').value='/data/0/output';
    $('#svcSample').value=JSON.stringify({data:[{output:'<b>only text</b>'}]});
    await actions.serviceSample();
    check(!$('#parsedSample b')&&$('#parsedSample').textContent==='<b>only text</b>','sample');
    await denied('service_sample',{service,sample:'{}'});
    await denied('service_probe',{service:service.id,confirmed:true,revision:state.revision});
    dismiss();tab='general';
    check((await api('shortcut_state')).value==='off','idle-hotkey');
    const priorShortcut=shortcut;
    shortcut='uncertain';
    const blockedShortcut=keySettings();
    shortcut=priorShortcut;
    check(blockedShortcut.includes('未确认释放')&&!blockedShortcut.includes('<button'),'shortcut-stop-unknown');
    await denied('shortcut_save',{value:'M',confirmed:true});
    await denied('practice_start',{confirmed:true});
    await denied('practice_report',{run:3,epoch:'other',revision:state.revision});
    const contextRequest=(node,button=2,position={})=>{
        const e=new MouseEvent('contextmenu',{bubbles:true,cancelable:true,button,...position});
        node.dispatchEvent(e);
        return e.defaultPrevented;
    };
    practice();
    const simulated=checkRun;
    const practicePane=$('#practice');
    const dispatchKey=(type,key,code,options={})=>{
        const e=new KeyboardEvent(type,{key,code,bubbles:true,cancelable:true,...options});
        practicePane.dispatchEvent(e);
        return e.defaultPrevented;
    };
    check(contextRequest(practicePane)&&contextRequest(dom.dialog,0)&&
        contextRequest($('#practiceAction'))&&!simulated.window.menu&&!simulated.hid,'practice-context-only');
    const nativeMenu=new MouseEvent('contextmenu',{bubbles:true,cancelable:false});
    practicePane.dispatchEvent(nativeMenu);
    check(!nativeMenu.defaultPrevented&&$('#practiceHint').textContent.includes('菜单请求')&&
        !$('#practiceHint').textContent.includes('已拦下')&&!simulated.window.menu,'practice-explain-request');
    check(dispatchKey('keydown','F10','F10',{shiftKey:true})&&contextRequest(practicePane,0),
        'practice-block-menu-shortcut');
    dispatchKey('keyup','F10','F10',{shiftKey:true});
    check(!simulated.window.menu&&!simulated.hid,'practice-no-fabricated-menu');
    for(const [key,code] of [['ContextMenu','ContextMenu'],['ContextMenu',''],
        ['ContextMenu','Unidentified'],['Unidentified','ContextMenu']]){
        const pairs=simulated.window.menu?.pairs??0;
        check(dispatchKey('keydown',key,code)&&contextRequest(practicePane,0)&&
            dispatchKey('keyup',key,code),'practice-menu-handled');
        check(simulated.window.menu?.pairs===pairs+1&&!simulated.window.menu.held&&
            !simulated.hid&&dom.dialog.open&&checkRun===simulated,'practice-menu-once');
    }
    const menuRows=JSON.stringify(simulated.window);
    for(const [key,code] of [['ContextMenu','KeyX'],['ContextMenu','ArrowUp'],
        ['Enter','ContextMenu'],['ArrowDown','ContextMenu'],['ContextMenu','Enter']]){
        check(dispatchKey('keydown',key,code)&&dispatchKey('keyup',key,code)&&
            JSON.stringify(simulated.window)===menuRows&&!simulated.hid&&dom.dialog.open&&
            checkRun===simulated,'practice-menu-conflicting-code');
    }
    const incomplete=simulated.window.menu;
    dispatchKey('keydown','ContextMenu','ContextMenu');
    dispatchKey('keyup','Enter','ContextMenu');
    check(!incomplete.held&&incomplete.pairs===4&&incomplete.press===5&&
        $('#keyCounts').textContent.includes('缺松开'),'practice-conflict-release');
    dispatchKey('keydown','ContextMenu','ContextMenu');
    dispatchKey('keyup','ContextMenu','ContextMenu');
    check(!incomplete.held&&incomplete.pairs===5&&incomplete.press===6&&
        !incomplete.repeats&&!simulated.window.ok,'practice-fresh-after-conflict');
    const sampleDeviceBefore=device;
    device={...device,matched:true,read:true};refreshPractice();
    check($('#keyOverview').textContent.includes('只读核对遥控器')&&
        $('#keyOverview').textContent.includes('停止并查看'),'practice-start-advice');
    device={...device,matched:true,read:false};
    refreshPractice();
    check($('#practiceAccess').hidden===(state.platform!=='macos'),'practice-read-scope');
    check(state.version!=='0.0.0'||$('#practiceAccess .running-build')?.textContent.includes(running),'running-build-practice');
    device=sampleDeviceBefore;
    // A pending start keeps the preceding display. Input begun in that
    // interval stays outside the new observation until released.
    const stroke=(key,down,repeat=false)=>observePractice(new KeyboardEvent(down?'keydown':'keyup',{key,code:key,cancelable:true,repeat}),down);
    stroke('ArrowUp',true);stroke('ArrowUp',false);
    const display=()=>$('#practiceFace .chosen')?.dataset.key;
    check(!$('#practiceFace button')&&!$('#practiceFace [data-action]')&&$$('#practiceFace .keycap').length===13&&
        $('#practiceFace').hasAttribute('inert'),'practice-passive-face');
    check(display()==='up'&&practiceDisplay(simulated).count===1&&
        $('#practiceSource').textContent.includes('窗口'),'practice-window-highlight');
    checkPracticeDisplay(check);
    const interrupted=practiceDisplay({hid:{active:false,reviewable:false,rows:[]},last:'left',window:{}});
    check(interrupted.interrupted&&!interrupted.key&&!interrupted.held&&interrupted.count===null,'practice-interrupted');
    const gapLabel=$('#practiceGap');
    check(gapLabel.hidden&&!gapLabel.textContent,'practice-window-no-interval');
    const previousId=simulated.id;
    simulated.waiting={kind:'start',run:++checkSerial,generation:inventoryVersion};
    stroke('ArrowRight',true);stroke('ArrowRight',false);stroke('ArrowDown',true);
    dispatchKey('keydown','ContextMenu','ContextMenu');
    check(simulated.ignore.has('menu'),'practice-ignore-start-menu');
    dispatchKey('keyup','Enter','ContextMenu');
    check(!simulated.ignore.has('menu')&&simulated.ignore.has('down'),'practice-ignore-conflict-release');
    check(simulated.id===previousId&&simulated.window.up.pairs===1&&!simulated.window.right,'practice-await-keeps-input');
    $('#modalError').textContent='previous error';
    const sampleWindow={press:0,pairs:0,held:false,repeats:0,orphan:0};
    windowPractice(sampleWindow,true,true);windowPractice(sampleWindow,false,false);
    check(!sampleWindow.pairs&&sampleWindow.orphan===1&&sampleWindow.repeats===1,'window-repeat');
    const deviceEvent={type:'practice',run:simulated.waiting.run,epoch:'test-no-io',sequence:4,active:true,key:'right',rows:[
        {key:'right',press:1,pairs:0,held:true,orphan:0,repeats:1,hold:0}],
        summary:{pressed:1,paired:0,positions:0,missingDown:0,missingUp:1,repeats:1,long:0}};
    practiceEvent({...deviceEvent,run:previousId});
    check(simulated.window.up.pairs===1&&!!simulated.waiting,'practice-reject-old-run');
    practiceEvent(deviceEvent);
    practiceEvent({...deviceEvent,sequence:0});
    stroke('ArrowDown',true,true);stroke('ArrowDown',false);
    check(!simulated.window.up&&!simulated.window.down&&!$('#modalError').textContent&&simulated.hid===deviceEvent,'practice-no-crossing');
    stroke('ArrowDown',true);stroke('ArrowDown',false);
    check(simulated.window.down.pairs===1&&!simulated.window.down.orphan,'practice-next-press');
    check(display()==='right'&&practiceDisplay(simulated).count===0&&!!$('#practiceFace .pressed')&&
        $('#practiceSource').textContent.includes('遥控器'),'practice-ignore-keyboard');
    check(!simulated.waiting&&$('#keyOverview').textContent.includes('等待松开'),'practice-live');
    check(!simulated.window.menu&&contextRequest(practicePane)&&simulated.hid===deviceEvent&&
        display()==='right'&&!simulated.window.menu,'practice-menu-hid-unchanged');
    const rightReleased={...deviceEvent.rows[0],held:false,pairs:1,duration:570,hold:1};
    const gapReading={...deviceEvent,sequence:14,key:'ok',gap:{key:'ok',ms:235,limit:235},
        rows:[rightReleased,{key:'ok',press:2,pairs:2,held:false,orphan:0,repeats:0,hold:0,duration:52}],
        summary:{pressed:3,paired:3,positions:2,missingDown:0,missingUp:0,repeats:1,long:1}};
    practiceEvent(gapReading);
    const same=gapLabel.textContent;
    check(!gapLabel.hidden&&same.includes('235 毫秒')&&same.includes('未超过'),'practice-gap-inclusive');
    stroke('Enter',true);stroke('Enter',false);stroke('Enter',true);stroke('Enter',false);
    check(same===gapLabel.textContent&&display()==='ok','practice-window-cannot-change-gap');
    for(const gap of [null,{key:'ok',ms:60000,limit:250},{key:'ok',ms:-1,limit:250},{key:'ok',ms:125,limit:501},
        {key:'ok',ms:1.2,limit:250},{key:'up',ms:125,limit:250}]){
        check(!shortPressGap({...simulated,hid:{...gapReading,gap}},'ok'),'practice-invalid-interval');
    }
    const gapTest=extra=>shortPressGap({...simulated,hid:{...gapReading,...extra}},'ok');
    check(!gapTest({uncertain:true})&&!gapTest({active:false,reviewable:false})&&
        gapTest({gap:{key:'ok',ms:0,limit:235}}).includes('时间戳相同')&&
        gapTest({gap:{key:'ok',ms:236,limit:235}}).includes('，超过'),'practice-gap-bounds');
    const voiceTiming={...gapReading,key:'voice',gap:{key:'voice',ms:200,limit:250},rows:[{...gapReading.rows[1],key:'voice'}]};
    check(!shortPressGap({...simulated,hid:voiceTiming},'voice'),'practice-voice-outside-gap');
    const repeatedKey={...deviceEvent,sequence:16,rows:[{...rightReleased,held:true,press:2},gapReading.rows[1]],
        summary:{...gapReading.summary,pressed:4,missingUp:1}};
    practiceEvent(repeatedKey);
    practiceEvent(gapReading);
    check(gapLabel.hidden&&!gapLabel.textContent&&!$('#deviceHint').textContent.includes('570'),'practice-new-edge-retires-interval');
    stroke('ArrowLeft',true);
    simulated.waiting={kind:'stop',since:performance.now()};
    stroke('ArrowLeft',false);
    check(!simulated.window.left.held&&!simulated.window.left.pairs&&!simulated.ignore?.has('left'),'practice-stop-held-release');
    stroke('ArrowRight',true);stroke('ArrowRight',false);
    check(!simulated.window.right,'practice-no-window-after-stop');
    const terminal={...repeatedKey,sequence:17,active:false,reviewable:true,rows:repeatedKey.rows.map(r=>({...r,held:false}))};
    practiceEvent(terminal);
    practiceEvent(deviceEvent);
    practiceEvent({...gapReading,sequence:20});
    practiceEvent({...terminal,run:simulated.id+1});
    check(!simulated.waiting&&simulated.hid===terminal&&$('#keyOverview').textContent.includes('缺松开')&&
        !$('#practiceReport').hidden,'practice-monotonic');
    checkMeasuredPositions(check,simulated);
    check(gapLabel.hidden&&display()==='right'&&!$('#practiceFace .pressed')&&$('#practiceSource').textContent.includes('已停止'),'practice-stopped-highlight');
    if(state.platform==='macos'){
        const old=device;
        device={...device,matched:true,read:false};refreshPractice();
        check($('#practiceAccessTitle').textContent.includes('上一轮')&&$('#practiceReport').hidden,'practice-previous-permission');
        device=old;refreshPractice();
    }
    stroke('ArrowUp',true);
    check(simulated.navigation?.has('up')&&!simulated.window.up,'practice-post-stop-held');
    stroke('ArrowUp',false);
    check(!simulated.navigation?.size&&!simulated.window.up,'practice-post-stop-release');
    const beforeMenu=JSON.stringify(simulated.window),lastHint=$('#practiceHint').textContent;
    const noMenuClick=button=>{
        let clicks=0;
        const reject=e=>{e.stopImmediatePropagation();e.preventDefault();clicks++;};
        button.addEventListener('click',reject,true);
        button.focus();
        for(const type of ['keydown','keyup']){
            const e=new KeyboardEvent(type,{key:'Enter',code:'ContextMenu',bubbles:true,cancelable:true});
            button.dispatchEvent(e);
            check(e.defaultPrevented&&!pressed,'practice-refuse-menu-enter');
        }
        button.removeEventListener('click',reject,true);
        check(!clicks&&dom.dialog.open,'practice-no-menu-click');
    };
    noMenuClick($('#practiceAction'));
    check(dispatchKey('keydown','ContextMenu','ContextMenu')&&contextRequest($('#practiceAction'))&&
        simulated.hid===terminal,'practice-stopped-menu');
    dispatchKey('keyup','ContextMenu','ContextMenu');
    dispatchKey('keydown','ContextMenu','ContextMenu');
    check(simulated.navigation.has('menu'),'practice-closed-held-menu');
    dispatchKey('keyup','Enter','ContextMenu');
    check(JSON.stringify(simulated.window)===beforeMenu&&$('#practiceHint').textContent===lastHint&&
        !simulated.navigation.size,'practice-stopped-unchanged');
    simulated.hid=null;closePractice();dismiss();
    await checkPracticeRecovery(check);
    confirmDialog('核对验键摘要','<section id="keyReportPreview"><pre>test</pre></section>',null,null);
    check(contextRequest($('#keyReportPreview pre'))&&dom.dialog.open&&!checkRun,'practice-summary-menu');
    noMenuClick(dom.dialog.querySelector('[data-action=dismiss]'));
    dismiss();
    const editable=document.createElement('textarea');
    document.body.append(editable);
    check(!contextRequest(editable),'editor-regular-context-menu');
    const menuText=document.createElement('span');
    menuText.textContent='示例';menuText.tabIndex=0;
    dom.page.prepend(menuText);
    check(contextRequest(menuText,0)&&contextRequest(menuText)&&contextRequest(dom.page),'workspace-no-default-menu');
    menuText.focus({preventScroll:true});
    const selectText=document.createRange(),selection=window.getSelection();
    selectText.selectNodeContents(menuText.firstChild);
    selection.removeAllRanges();selection.addRange(selectText);
    const textRect=selectText.getBoundingClientRect();
    const inside={clientX:textRect.left+textRect.width/2,clientY:textRect.top+textRect.height/2};
    const emptyArea={...inside,clientX:textRect.right+12};
    check(textRect.width>1&&textRect.height>1&&!contextRequest(menuText,2,inside)&&
        contextRequest(dom.page,2,emptyArea)&&contextRequest(menuText,2,emptyArea)&&
        contextRequest(dom.page,0)&&!contextRequest(menuText,0),'workspace-text-selection-only');
    const oldPrivacy=state.private;
    state.private=true;
    check(contextRequest(menuText,2,inside)&&contextRequest(editable),'workspace-private-menu');
    state.private=oldPrivacy;
    selection.removeAllRanges();
    menuText.remove();editable.remove();
    const noClientReport=await api('practice_summary',{run:3,epoch:'synthetic'});
    check(noClientReport==null,'window-cannot-export');
    for(const type of ['inventory_follow','inventory_refresh'])await denied(type,{confirmed:true,revision:state.revision});
    check(deviceKind({changed:true,matched:true,count:1})==='changed'&&numberStamp('x')==null,'device-stale');
    check(!acceptInventory({turn:'0',generation:'0',matched:true,count:1})&&!device.matched,'device-old-response');
    for(const type of ['battery_prepare','battery_read'])await denied(type,{revision:state.revision,confirmed:true,token:'test'});
    check(batteryLabel({value:0,age:0,low:true}).value===0,'battery-zero');
    check(batteryLabel({value:100,age:119999}).value===100,'battery-full');
    for(const meter of [{},{value:255,age:0},{value:-1,age:0},{value:0.5,age:0},{value:20,age:-1},{value:80,age:120000}]){
        check(batteryLabel(meter).value==null,'battery-invalid');
    }
    checkDirectionDefaults(check);
    const bindings=state.preferences.bindings;
    bindings['global:left:tap']='home';
    bindings[targetOS()+':left:tap']='practice';
    check(binding('left','tap')==='practice','platform-binding');
    keySource={id:'synthetic',name:'sample'};
    bindings['app-synthetic:left:tap']='windows';
    check(binding('left','tap')==='windows','source-binding');
    layer='voice';
    check(binding('left','tap')==='voice','layer-binding');
    bindings['layer-voice:left:tap']='off';
    check(binding('left','tap')==='off','explicit-off');
    bindings['global:menu:hold']='lock';
    bindings[presetKey('layer-voice')]='editor';
    check(binding('menu','hold')==='baseLayer','template-keeps-layer-exit');
    leaveLayer();
    const activeScope='app-synthetic';
    bindings[activeScope+':left:tap']='off';
    const draftPlan=previewPlan(activeScope,'editor');
    check(!bindings[presetKey(activeScope)]&&draftPlan.rows.some(r=>r.k==='left'&&r.g==='tap'&&r.keep&&r.after==='off'),'template-preserves-off');
    state.preferences.bindings=draftPlan.next;
    check(binding('left','tap')==='off'&&binding('right','hold')==='routines','template-overlay');
    delete state.preferences.bindings[activeScope+':left:tap'];
    check(binding('left','tap')==='voice','template-inherit');
    state.preferences.bindings=previewPlan(activeScope,'none').next;
    check(binding('left','tap')==='practice','template-removal');
    beginPress('left');
    applySource({name:'sample',id:'other',activation:'new'});
    check(!pressed&&!pendingTap&&binding('left','tap')==='practice','template-new-source');
    for(const [id,items] of Object.entries(presets)){
        check(Object.hasOwn(presetTitles,id)&&Object.keys(items).every(position=>!['power','voice','volumeUp','volumeDown'].includes(position.split(':')[0]))&&
            Object.values(items).every(action=>Object.hasOwn(scenes,action)),'template-actions');
    }
    check(presetHint('Code.exe')==='editor'&&presetHint('Made Up')===undefined,'template-hint');
    keySource=null;state.preferences.bindings={};
    page='remote';render();
    await checkPendingKeyChanges(check);
    const mark=state.revision,beforePrefs=JSON.stringify(state.preferences),beforeLayer=layer;
    rehearse();check(trialValid()&&$$('#layoutTrial [data-action=trialKey]').length===13,'rehearsal-open');
    checkHandset(check,dom.dialog,'trialKey');
    check(contextRequest($('#trialPosition'))&&contextRequest(dom.dialog,0)&&trialValid(),'rehearsal-context-only');
    for(const kind of Object.keys(layers))for(const key of trialPositions){
        trialPick(c=>{c.key=key;c.layer=kind;});
        check($('#trialPosition').textContent===positionNames[key]&&$$('#trialEffects strong').length===3,'rehearsal-position');
        if(key==='power')check($$('#trialEffects strong').every(s=>s.textContent==='系统保留'),'power-reserved');
    }
    check(!checkRun&&state.revision===mark&&JSON.stringify(state.preferences)===beforePrefs&&layer===beforeLayer&&page==='remote','rehearsal-isolated');
    dismiss();
    // Saving one section must not erase edits in the other. Use a
    // synthetic late acknowledgement without any real device command.
    const rememberPrefs=state.preferences;
    chosen='ok';render();
    $('#bind-tap').value='lock';$('#hold').value='713';$('#double').value='321';
    rehearse();
    check(rehearsal.draft&&$('#trialEffects').textContent.includes('713')&&$('#trialEffects').textContent.includes('锁定轻遥'),'trial-form');
    trialPick(c=>{c.draft=false;});
    check(!$('#trialEffects').textContent.includes('锁定轻遥'),'trial-saved');
    dismiss();
    document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',code:'Escape',repeat:true,bubbles:true,cancelable:true}));
    check(page==='remote'&&$('#hold').value==='713'&&$('#bind-tap').value==='lock','trial-repeated-escape');
    for(const part of ['timing','binding']){
        const pending=editedKey();
        await saveKeyPart(part,async()=>{
            rehearse();check(!rehearsal&&!dom.dialog.open,'no-stale-rehearsal');
            await Promise.resolve();
            state.revision=mark+1;
            state.preferences={...rememberPrefs,...(part==='binding'?{bindings:pending}:{hold_ms:713,double_ms:321})};
            render();return true;
        });
        check($('#bind-tap').value==='lock'&&$('#hold').value==='713'&&$('#double').value==='321','separate-key-saves');
        state.revision=mark;state.preferences=rememberPrefs;render();
        $('#bind-tap').value='lock';$('#hold').value='713';$('#double').value='321';
    }
    rehearse();state.revision=mark+1;render();
    check(!rehearsal&&!dom.dialog.open,'trial-revision-change');
    state.revision=mark;
    const holdPlan=pressPlan('ok',{'global:ok:tap':'lock','global:ok:double':'agents','global:ok:hold':'off'},'base');
    check(classifyRelease(holdPlan,499,false,500)==='wait'&&classifyRelease(holdPlan,499,true,500)==='double'&&
        classifyRelease(holdPlan,500,true,500)==='hold'&&trialEffect(holdPlan,'hold',500,250).name==='不分配','press-threshold');
    const fallback=pressPlan('left',{'global:left:tap':'practice'},'base');
    check(trialEffect(fallback,'hold',500,250).name==='练习按键'&&trialEffect(fallback,'double',500,250).name==='分别按轻按处理','rehearsal-fallback');
    page='voice';render();
    const before=state.edit;
    await checkClearBridge(check,denied);
    await api('draft',{text:'打开设置',edit:state.edit,before:state.draft});
    state=await api('snapshot');go('voice');
    check(page==='voice'&&$('#editor').value==='打开设置','manual');
    page='home';render();
    rememberedRange={start:2,end:4,edit:state.edit};
    check(draftRange({draft:'打开设置',restoredSelection:rememberedRange,edit:state.edit})&&
        !draftRange({draft:'打开',restoredSelection:rememberedRange,edit:state.edit}),'draft-selection-bounds');
    page='voice';render();
    check(editorSpan().selected&&editorSpan().text==='设置','delayed-selected-result');
    state.restoredSelection=rememberedRange;
    $('#editor').setSelectionRange(1,1);rememberRange();page='home';render();page='voice';render();
    check($('#editor').selectionStart===1&&$('#editor').selectionEnd===1&&!editorSpan().selected,'transfer-clear-selection');
    $('#editor').setSelectionRange(0,0);rememberRange();selectionHint();
    const savedStatus=voiceStatus;
    check((await api('voice_state')).capacity?.remaining===16,'segment-capacity');
    for(const type of ['segments_review','segments_apply'])await denied(type,{token:'never',confirmed:true});
    const syntheticRows=Array.from({length:16},(_,i)=>({job:'example-'+i,order:i+1,attempt:1,kind:'asr',
        service:'示例',text:'段落 '+(i+1),adopted:i%2===0}));
    voiceStatus={phase:'idle',rows:syntheticRows,destination:{tag:'1'},capacity:{active:0,concurrency:4,limit:16,remaining:0}};
    const segmentFrame=document.createElement('div');
    segmentFrame.innerHTML=mediaRows()+mediaButtons();
    check(segmentFrame.querySelectorAll('#usedTakes article').length===8&&!segmentFrame.querySelector('#usedTakes').open&&
        segmentFrame.querySelectorAll('[data-action=adopt]').length===8&&segmentFrame.querySelector('[data-action=record]')?.disabled&&
        segmentFrame.querySelector('[data-action=cleanSegments]')?.textContent.includes('8'),'segment-mixed-full');
    const version=segmentList();
    syntheticRows[3].attempt=2;
    check(!sameSegments(version,segmentList())&&sameSegments(version,version),'segment-list-changed');
    voiceStatus.phase='capturing';const captureEnabled=state.capture;state.capture=true;
    segmentFrame.innerHTML=mediaButtons();
    check(segmentFrame.querySelector('[data-action=cancelAudio]:enabled'),'segment-full-can-stop');
    state.capture=captureEnabled;
    voiceStatus={phase:'idle',rows:[{job:'line',order:1,text:'\n先留空行\r\n再核对'}]};
    editTake({dataset:{key:'line'}});
    check($('#takeBody').value==='\n先留空行\n再核对','review-keeps-initial-blank');
    await actions.accept(dom.dialog.querySelector('[data-action=accept]'));
    check(voiceStatus.rows[0].text==='\n先留空行\r\n再核对','unchanged-raw-line-breaks');
    voiceStatus=savedStatus;
    await denied('draft',{text:'stale',edit:before,before:''});
    let imeClicks=0;
    confirmDialog('测试组字键','<p>本机模拟</p>','测试确认',()=>imeClicks++);
    const acceptIme=dom.dialog.querySelector('[data-action=accept]');
    acceptIme.focus();
    const edgeIme=(type,code,composing)=>acceptIme.dispatchEvent(new KeyboardEvent(type,{key:'Enter',code:'Enter',keyCode:code,isComposing:composing,cancelable:true,bubbles:true}));
    check(!edgeIme('keydown',229,true),'ignore-composition');
    edgeIme('keyup',13,false);
    edgeIme('keydown',13,false);
    check(!edgeIme('keyup',229,true),'ignore-composition-end');
    await Promise.resolve();
    check(imeClicks===0&&!pressed,'no-ime-click');
    dismiss();
    const fakeSteps=voiceStatus;
    const latest=lastVoiceObservation;
    liveOwner={token:'t',job:'abc',valid:()=>true,last:0,until:performance.now()+500};
    const sampleStream=()=>({phase:'listening',job:'abc',live:{job:'abc',owner:'t',service:'<b>sample</b>',preview:'<button>test</button>'},rows:[{job:'abc',capturing:true,realtime:true}]});
    voiceEvent(sampleStream());
    check($('#liveText')?.textContent==='<button>test</button>'&&!$('#liveExcerpt button')&&$('#segments').hidden&&$('#editor').value==='打开设置','stream-preview');
    const edgeVoice=(type,repeat=false)=>dom.page.dispatchEvent(new KeyboardEvent(type,{code:'F5',key:'F5',repeat,cancelable:true,bubbles:true}));
    check(!edgeVoice('keydown')&&!edgeVoice('keydown',true)&&!pressed,'stream-voice-key');
    concealLive();voiceEvent(sampleStream());
    check(!$('#liveText')&&!voiceStatus.live?.preview,'stream-stale');
    voiceEvent({phase:'idle',observation:String(latest+2n),label:'newest'});
    voiceEvent({phase:'idle',observation:String(latest+1n),label:'earlier'});
    check(voiceStatus.label==='newest','voice-order');
    voiceStatus=fakeSteps;lastVoiceObservation=latest;
    check(!edgeVoice('keyup')&&!voiceHeld&&!pendingTap,'voice-release');
    const pendingCount=calls.size;
    const fillQueue=Array.from({length:32},(_,i)=>-i-1);
    for(const id of fillQueue)calls.set(id,{});
    try{
        const a=native('voice_unlist',{list:'synthetic'}),b=native('voice_unlist',{list:'synthetic'});
        check(a===b,'voice-cancel-dedup');await a;
        for(const cmd of ['voice_offer_drop','hotwords_drop','restore_drop','switch_drop','history_drop','prompt_drop']){
            const release=native(cmd,{token:'synthetic'});
            check(release===native(cmd,{token:'synthetic'}),'voice-offer-dedup');
            await release;
        }
        const drop=native('live_drop',{token:'test'});
        check(drop===native('live_drop',{token:'test'}),'live-cancel-dedup');await drop;
    }finally{for(const id of fillQueue)calls.delete(id);}
    check(calls.size===pendingCount,'voice-cancel-retired');
    check(micCaption('armed').includes('开始')&&micCaption('live').includes('完成'),'computer-steps');
    for(const op of ['inputs','voice_begin','voice_finish','hotwords_preview','voice_offer','voice_start','voice_retake','voice_retry','voice_handoff']){
        await denied(op,{revision:state.revision,confirmed:true,job:'never'});
    }
    const sampleRoute=(await api('voice_state')).destination;
    const bindingInput={edit:state.edit,revision:state.revision,destination:sampleRoute.tag};
    await denied('ime_begin',bindingInput);
    const begun=await api('ime_begin',{...bindingInput,confirmed:true});
    const localReview={...bindingInput,token:begun.token,text:'保持原文 🌲',finished:true};
    const frozen=await api('ime_review',localReview);
    check(frozen.append===localReview.text&&(await api('snapshot')).draft==='打开设置','ime-before');
    const applyInput={...localReview,key:frozen.key,confirmed:true};
    const adopted=await api('ime_adopt',applyInput);
    check(adopted.draft==='打开设置\n保持原文 🌲'&&adopted.undo,'ime-once');
    await denied('ime_adopt',applyInput);
    const restore=draftEnvelope({edit:adopted.edit,before:adopted.draft});
    state=await api('undo_draft',restore);render();
    const query=draftQuery('undo_draft',restore);
    check(matchingReceipt(query,state),'undo-receipt');
    await denied('undo_draft',restore);
    const verified=await api('draft_check',query);
    check(matchingReceipt(query,verified)&&verified.draft===state.draft&&!verified.undo,'undo-read-only');
    check(!(await api('draft_check',{...query,operation:'voice_adopt'})).draftReceipt,'undo-different-kind');
    await denied('draft_check',{...query,editorView:'0'});
    check(state.draft==='打开设置','ime-restored');
    const editorProof='MS1-12345-'+'a'.repeat(32)+'-'+'b'.repeat(32);
    check(validCode(editorProof)&&!validCode(editorProof.replace('12345','123'))&&!validCode('ws://example.invalid'),'editor-code');
    const intro=editorSpan(),expected={token:'test',span:intro,body:intro.text,remaining:60000,location:{name:'<img>.txt',line:1,column:2,version:3}};
    const offer={token:expected.token,span:intro};
    check(matchEditor(offer,expected)&&!matchEditor(offer,{...expected,body:'extra'+intro.text})&&!matchEditor(offer,{...expected,token:'previous'}),'editor-target');
    check(!editorInfo(expected.location).includes('<img>'),'editor-label');
    for(const type of ['editor_begin','editor_connect','editor_send']){
        await denied(type,{span:intro,confirmed:true,code:'invalid',token:'synthetic'});
    }
    const cmd=await api('command_preview',{span:editorSpan()});
    check(cmd.page==='settings'&&page==='voice','preview');
    for(const type of ['task_command_list','task_command_probe','task_command_review']){
        await denied(type,{owner:'synthetic',span:editorSpan()});
    }
    const choice={owner:'test-only',stage:'choose',until:performance.now()+10000,view:activeView,ctx:contextVersion,span:editorSpan()};
    const sampleChoice={id:'a',provider:'codex',instance:'local',revision:1,state:'running',title:'同名任务',project:'项目',reference:'11111111-1111-4111-8111-111111111111'};
    commandPanel=choice;
    chooseCommandTask(choice,[sampleChoice,{...sampleChoice,id:'b',reference:'22222222-2222-4222-8222-222222222222'}]);
    const fieldCommand=$('#commandChoice'),reviewButton=dom.dialog.querySelector('[data-action=accept]');
    check(!fieldCommand.value&&reviewButton.disabled,'command-default-empty');
    fieldCommand.value='b';fieldCommand.dispatchEvent(new Event('change'));
    check(choice.task.id==='b'&&!reviewButton.disabled&&$('#commandTarget').textContent.includes('22222222-'),'command-by-reference');
    dismiss();check(!commandPanel,'command-cleanup');
    const load=Array.from({length:32},(_,i)=>-i-1);
    for(const key of load)calls.set(key,{});
    try{
        const waiting=trackDelivery(choice);
        const pending=stopAgentWork();
        check(!commandDelivery&&waiting.owner==='test-only','command-drop-with-full-queue');
        await pending;
    }finally{for(const key of load)calls.delete(key);}
    const group=await api('voice_group',{enabled:true,confirmed:true});
    check(!!group.group,'open-group');
    check(!(await api('voice_group',{enabled:false})).group,'close-group');
    const saved=await api('routine_save',{confirmed:true,title:'example',steps:[{kind:'notice',value:'hello'},{kind:'wait',value:200}]});
    check(saved.items.length===1,'routine-save');
    const ref={id:saved.items[0].id,revision:saved.items[0].revision};
    await denied('routine_preview',{...ref,dry:false});
    const dry=await api('routine_preview',{...ref,dry:true});
    await api('routine_stop');
    await denied('routine_start',{token:dry.token,dry:true,confirmed:true});
    await api('routine_remove',{...ref,confirmed:true});
    const item={provider:'claude',reference:'synthetic-id',state:'question',title:'<b>sample</b>',project:'demo',instance:'local'};
    const list=await api('task_add',{task:item});
    check(list.items.length===1&&!list.queue,'bind');
    const stubQueue={...list.items[0],provider:'codex',instance:'local',scope:'abcdef123456'};
    const stubOffer={target:stubQueue,directory:'/synthetic/Work Tree',scope:stubQueue.scope,body:'<button>示例正文</button>'};
    check(validQueueTarget(stubOffer,stubQueue)&&!validQueueTarget({...stubOffer,directory:null},stubQueue)&&
        !validQueueTarget({...stubOffer,scope:'abcdef123457'},stubQueue),'queue-scope');
    confirmDialog('模拟核对',queueReview(stubOffer,'草稿全文'),'测试',()=>{});
    bindQueueReview();
    const sendQueue=dom.dialog.querySelector('[data-action=accept]');
    check(sendQueue.disabled&&!$('#queueVerified').checked&&!$('.queue-body button')&&$('.queue-path').textContent===stubOffer.directory,'queue-preview');
    $('#queueVerified').click();
    check(!sendQueue.disabled&&queueApproval(stubOffer).directory===stubOffer.directory,'queue-checked');
    dismiss();
    board=list;page='agents';render();
    check(!$('.task-list b b')&&$('.task-list b')?.textContent===item.title,'escape');
    testTaskBoard(check,list);
    testLinkedTasks(check,list);
    testPermissionCounts(check,list);
    // The board DOM checks are complete. Don't leave a synthetic assistant
    // page receiving focus events while unrelated IPC checks are in flight.
    // All of the direct task requests below still go through the host.
    page='home';render();
    const key=taskKey(list.items[0]);
    const sampleDsh={id:'a',provider:'dsh',dsh:{until:performance.now()+3000,info:{updated:null}}};
    check(dshLine(sampleDsh).includes('运行状态未知')&&dshLine(sampleDsh,true).includes('更新时间 未知'),'dsh-saved');
    sampleDsh.dsh.until=0;check(!dshLine(sampleDsh),'dsh-expired');
    check(!validateDshPreview({cwd:'path'})&&!dshReview({cwd:'<img src=x>'}).includes('<img'),'dsh-path');
    const sampleClaude={id:'one',provider:'claude',claude:{info:{host:'interactive',state:'approval'},until:performance.now()+5000}};
    check(claudeLine(sampleClaude).includes('等待权限决定')&&!claudeLine({...sampleClaude,provider:'codex'}),'claude-label');
    sampleClaude.claude.until=0;check(!claudeLine(sampleClaude),'claude-expiry');
    check(!claudeWarning({claudeProgram:'<img src=x>'}).includes('<img'),'claude-text-only');
    await denied('task_probe',{...key,confirmed:true});
    for(const type of ['task_window_begin','task_window_list','task_window_review','task_window_focus'])await denied(type,{...key,config:state.revision,confirmed:true});
    check(!taskChoice({kind:'terminal',app:'X',title:'<img src=x>'}).includes('<img'),'window-title-text-only');
    let acceptedTwice=0;
    confirmDialog('本机测试','测试','确认',async()=>{acceptedTwice++;});
    const once=dom.dialog.querySelector('[data-action="accept"]');
    once.click();once.click();
    await new Promise(resolve=>setTimeout(resolve,20));
    check(acceptedTwice===1&&!dom.dialog.open,'dialog-only-once');
    const beforeBlur=seq;
    window.dispatchEvent(new Event('blur'));
    check(page==='home'&&seq===beforeBlur,'retired-board-on-blur');
    for(const keyName of ['task_view_forms','task_answer','task_approve'])await denied(keyName,{...key,identity:'old',confirmed:true});
    await denied('task_interrupt',{...key,confirmed:true,token:'old'});
    for(const action of ['status','probe','queue','check','turn','forms','permissions','claude_status','dsh_list'])await denied('task_prepare',{...key,action});
    const seen={provider:'codex',runtime:{info:{state:'both'},until:performance.now()+1000}};
    check(runtimeText(seen).includes('答复和审批'),'runtime-summary');
    seen.runtime.until=0;
    check(runtimeText(seen)==='','runtime-expired');
    const watch={...key,reference:item.reference,provider:item.provider,config:state.revision};
    await denied('task_watch_start',watch);
    const guide=await api('task_watch_help',watch);
    check(guide.args.join(' ')==='--status-hook claude','guide');
    await denied('task_watch_start',{...watch,confirmed:true});
    const attempt={...watch,token:(await api('task_watch_help',watch)).token,confirmed:true};
    const watching=await api('task_watch_start',attempt);
    check(watching.items[0].watching&&!watching.items[0].hint.kind&&!watching.queue,'watch');
    check((await api('task_hints')).length===1,'hints');
    check(hintText({watching:true,hint:{kind:'permission',age:90,remaining:300}}).includes('过期'),'expired');
    check((await api('task_watch_end')).items[0].state==='question','status-only');
    check((await api('task_hints')).length===0,'stop-hints');
    await denied('task_watch_start',attempt);
    await denied('cable_network',{confirmed:true,sending:true,revision:state.revision});
    await denied('cable_list',{confirmed:true,revision:state.revision});
    await denied('cable_link',{confirmed:true,revision:state.revision,token:'invalid'});
    await checkNetworkSound(check);
    await denied('pointer_list',{confirmed:true});
    await denied('player_command',{action:'list',confirmed:true});
    await denied('peer_windows',{confirmed:true,revision:state.revision});
    await denied('peer_focus',{confirmed:true,revision:state.revision});
    check(validPageReply({direction:'previous',remaining:1000},50),'fresh-page');
    for(const result of [null,{}, {direction:'up',remaining:900},{direction:'next',remaining:1251},
        {direction:'next',remaining:50},{direction:'previous',remaining:'900'}]){
        check(!validPageReply(result,50),'ambiguous-page');
    }
    const pageGrant={selected:{text:true,pages:true},control:'round',other:{print:'tag'},textOnly:false};
    check(pageAllowed(pageGrant,'round')&&!pageAllowed(pageGrant,'old')&&!pageAllowed({...pageGrant,sending:true},'round'),'one-direction');
    check(!pageControls({...pageGrant,textOnly:true})&&!pageControls({...pageGrant,textOnly:undefined})&&pageControls(pageGrant).includes('sendPage'),'peer-text-only');
    await denied('peer_page',{direction:'next',control:'round',revision:state.revision,confirmed:true});
    await denied('peer_prepare',{revision:state.revision});
    await denied('peer_pair',{confirmed:true,mode:'join',revision:state.revision});
    await denied('peer_offer',{confirmed:true,revision:state.revision});
    await denied('peer_collect',{confirmed:true,revision:state.revision});
    {
        const saved={page,peers,cards,boundary:state.preferences.boundary,view:activeView,pending:peerStartPending,away:peerAway,read:lastPeerRead};
        try{
            page='peer';cards=['10.1.2.3','10.1.2.6'];peers={checked:true};state.preferences.boundary='lan';
            peerAway=false;lastPeerRead=0n;
            render();
            check($('#pairSetup')&&['peerWait','peerJoin','peerInvite'].every(k=>$('#pairSetup [data-action="'+k+'"]')&&
                typeof actions[k]==='function'),'pair-options');
            $('#peerAlias').value='本机';$('#peerAddress').value='10.1.2.4';
            check($('#peerLocal').value===''&&!pairingFields('pair','join')&&!routes().local,'pair-no-implicit-network');
            $('#peerLocal').value=cards[0];
            const localEntry=$('#peerLocal').selectedOptions[0];
            localEntry.textContent=cards[1];
            check(!pairingFields('pair','join')&&!routes().local,'pair-disguised-network');
            localEntry.textContent=cards[0];
            const join=pairingFields('pair','join'),wait=pairingFields('pair','wait');
            check(join.local===cards[0]&&join.name==='本机'&&join.mode==='join'&&!Object.hasOwn(join,'discover')&&
                wait.mode==='wait'&&wait.remote===join.remote&&!pairingFields('invite'),'pair-explicit-role');
            $('#peerAddress').value='10.1.2.5';
            check(!sameOpening(wait,pairingFields('pair','wait')),'pair-address-changed');
            $('#pairSetup details').open=true;
            check(pairingFields('invite').discover===false&&!Object.hasOwn(pairingFields('invite'),'remote'),'open-separate');
            $('#discovery').checked=true;$('#peerLocal').value=cards[1];
            peerState({type:'peer',checked:true,interfaces:[...cards],observation:'1'});
            check($('#peerLocal').value===cards[1]&&$('#peerAddress').value==='10.1.2.5'&&$('#peerAlias').value==='本机'&&
                !$('#discovery').checked&&!$('#pairSetup details').open,'pair-refresh-local-fields');
            activeView++;render();
            check($('#peerAddress').value===''&&$('#peerLocal').value==='','pair-refresh-other-view');
            $('#peerLocal').value=cards[1];$('#peerAddress').value=join.remote;
            const both=cards;
            cards=[cards[0]];render();
            check(!routes().local&&!routes().remote,'pair-replaced-interface');
            activeView++;render();
            check(routes().local===cards[0],'pair-only-interface');
            cards=both;
            peers={checked:true,offering:true,pairMode:'wait',local:join.local,remote:join.remote,mine:{name:'同名',print:'A'.repeat(64)}};
            render();
            check(!$('#peerAddress')&&!$('[data-action="peerExchange"]')&&!pairingFields('exchange'),'pair-wait-no-second-request');
            peers={...peers,candidate:true,other:{name:'同名',print:'B'.repeat(64)}};
            render();
            check(!pairingFields('trust'),'pair-no-agreement');
            $('#printsAgree').checked=true;
            const proof=pairingFields('trust');
            check(proof.mine===peers.mine.print&&proof.fingerprint===peers.other.print,'pair-two-full-prints');
            for(const el of $$('#pairCards .fingerprint span:first-child')){
                const savedText=el.textContent;
                el.textContent='0000';check(!pairingFields('trust'),'pair-changed-print');el.textContent=savedText;
            }
            const attempts=[];
            let rejectStart;
            const delayed=startPeerAction('pair','already-active',activeView,kind=>{
                attempts.push(kind);return new Promise((_,bad)=>{rejectStart=bad;});
            });
            const update={...peers,pairStart:'already-active',type:'peer',observation:'2'};
            check(!acceptPairingEvent(update,false)&&peerStartPending==='already-active','pair-hidden-no-approval');
            check(acceptPairingEvent({...update,pairStart:'other'},true)&&peerStartPending==='already-active','pair-wrong-start');
            peerState(update);
            check(lastPeerRead===2n&&!!peerStartPending===document.hidden,'pair-real-visibility');
            check(acceptPairingEvent(update,true)&&!peerStartPending&&!!$('#pairCards'),'pair-host-event-before-ack');
            peerStartPending='first';
            rejectStart(Error('lost'));
            await delayed;
            check(attempts.join(',')==='pair'&&peerStartPending==='first','pair-old-error-after-new-attempt');
            check(!currentPeerStart('other',activeView),'pair-unrelated-approval');
            page='voice';
            check(!currentPeerStart('first',activeView),'pair-left-before-reply');
            page='peer';
            check(!currentPeerStart('first',activeView+1),'pair-other-view');
            peerStartPending=null;
            peers={checked:true,paired:true,recordForm:'f'.repeat(32),mine:peers.mine,other:peers.other,local:join.local,remote:join.remote};
            render();
            check($('#peerSetup [data-action="offerOne"]')&&$('#peerSetup [data-action="collectOne"]')&&
                sameOpening(pickupFields(),{...routes(),name:'同名',mine:peers.mine.print}),'pickup-distinct');
            $('#grantText').checked=true;
            $('#peerLocal').value=cards[1];$('#peerLocal').dispatchEvent(new Event('change',{bubbles:true}));
            check(!$('#grantText').checked&&pickupFields()?.local===cards[1],'pair-new-route-reset-text');
            $('#grantPages').checked=true;
            $('#peerAddress').value='10.1.2.5';$('#peerAddress').dispatchEvent(new Event('input',{bubbles:true}));
            check(!$('#grantPages').checked&&pickupFields()?.remote==='10.1.2.5','pair-new-route-reset-pages');
            $('#grantText').checked=true;
            cards=[cards[0]];render();
            check(!routes().local&&!routes().remote&&!$('#grantText').checked,'pair-no-old-peer-on-missing-interface');
            activeView++;cards=[both[1]];render();
            check(!routes().local&&!routes().remote,'pair-stale-adapter-on-reopen');
            cards=both;
            peers={...peers,pickup:'choose',textOnly:true,control:'local-only'};
            render();
            check(peerActive()&&maySend()&&outgoingTarget(peers).pickup===true&&!pickupFields()&&
                !pageAllowed(peers,'local-only')&&!$('#peerSetup')&&!$('[data-action="sendPage"]'),'pickup-draft-only');
            const awaiting={transfer:{turn:'8',phase:'waiting',here:true},pickup:'waiting',remaining:37};
            check(transferReads(awaiting).join(',')==='7000,38100'&&transferReads({...awaiting,remaining:0}).join(',')==='1100'&&
                !transferReads({transfer:{turn:'8',phase:'inbox'}}).length&&
                transferReads({...awaiting,pickup:null}).join(',')==='7000'&&sentSummary(awaiting).includes('上次核对时'),'pickup-bounded-readback');
            watchTransfer(awaiting);
            const frozenPoll=transferPoll;
            watchTransfer({...awaiting,remaining:45});
            check(transferPoll===frozenPoll&&frozenPoll.timers.length===2,'pickup-readback-fixed');
            watchTransfer({transfer:{turn:'8',phase:'unknown'}});
            check(!transferPoll,'pickup-reads-ended');
            for(const step of ['opening','waiting','delivering','collecting','receiving']){
                peers={...peers,pickup:step};
                render();
                check(!maySend()&&!pickupFields()&&dom.page.textContent.includes(pickupLabels[step])&&
                    !$('[data-action="peerPreview"]')&&!$('[data-action="collectOne"]'),'one-draft-'+step);
            }
            peers={...peers,pickupStart:'c'.repeat(32),remaining:19};
            watchPickup(peers);render();
            const reading=pickupRead;
            check(reading&&$('#page [data-action=checkPickup]'),'pickup-can-read');
            watchPickup({...peers,remaining:2});
            check(pickupRead===reading,'pickup-original-timer');
            reading.unknown=true;render();
            check(dom.page.textContent.includes('收件结果未知'),'pickup-read-unknown');
            watchPickup({...peers,pickup:'inbox'});
            check(!pickupRead,'pickup-final-no-timer');
            peers={...peers,pickup:'inbox',control:'',receiving:{text:true,pages:false},incoming:{token:'d'.repeat(32),text:'合成 <button>'}};
            render();
            check($('#page [data-action="peerAdopt"]')&&$('#page [data-action="peerDiscard"]')&&
                !$('#page [data-action="collectOne"]')&&dom.page.textContent.includes('合成 <button>'),'pickup-review-only');
        }finally{
            page=saved.page;peers=saved.peers;cards=saved.cards;peerStartPending=saved.pending;peerAway=saved.away;
            activeView=saved.view;lastPeerRead=saved.read;state.preferences.boundary=saved.boundary;render();
        }
    }
    await checkPickupFlow(check);
    checkReviewScrolling(check);
    await denied('peer_preview',{review:true,revision:state.revision});
    await denied('peer_confirm',{confirmed:true,token:'never',revision:state.revision});
    await api('peer_decline',{token:'never'});
    {
        const span={selected:true,start:3,end:5,edit:state.edit,revision:state.revision};
        const args={control:'one',textOnly:true,target:{name:'合成',print:'demo'},editorView:state.editorView};
        const checkSendScope={args:{...args,span:{...span,text:'测试'}},previous:null};
        const proof={...args,span,bytes:6,previous:null};
        const offer={token:'a'.repeat(32),turn:'7',text:'测试',proof,remaining:3000};
        const reversed={...proof.target,pickup:true};
        const reversedOffer={...offer,proof:{...proof,target:reversed}};
        const reversedScope={...checkSendScope,args:{...checkSendScope.args,target:reversed}};
        check(!sendDecision(checkSendScope,reversedOffer)&&!sendDecision(reversedScope,offer)&&
            sendDecision(reversedScope,reversedOffer),'pickup-distinct-preview');
        check(sendDecision(checkSendScope,offer)&&!sendDecision(checkSendScope,{...offer,proof:{...proof,bytes:7}})&&
            !sendDecision(checkSendScope,{...offer,proof:{...proof,span:{...span,selected:false}}}),'transfer-proof');
        check(sentSummary({transfer:{phase:'waiting',turn:'7',here:true}}).includes('checkSend')&&
            sentSummary({transfer:{phase:'unknown',turn:'7',here:false}}).includes('可能不同'),'transfer-missing');
    }
    for(const type of ['peer_stop_letter','peer_letter_review','peer_discard','peer_adopt']){
        await denied(type,{...draftEnvelope({}),token:'f'.repeat(32),approval:'e'.repeat(32),take:true,expected:'synthetic'});
    }
    const letterSample={key:{token:'a'.repeat(32),expected:'空白 <button>',source:{name:'合成',print:'x',local:'a',remote:'b'}}};
    const currentMail={receiving:{text:true},other:{name:'合成',print:'x'},local:'a',remote:'b',incoming:{token:'a'.repeat(32),text:'空白 <button>'}};
    check(letterMatches(letterSample,currentMail)&&!letterMatches(letterSample,{...currentMail,other:{name:'合成',print:'y'}}),'letter-scope');
    check(!incomingCard(currentMail.incoming).includes('空白 <button>'),'letter-escape');
    for(const what of ['begin','preview','start','propose','mark','local']){
        await denied('peer_roster_'+what,{id:'fixture',confirmed:true,revision:state.revision});
    }
    await denied('inputs');
    await denied('destination_list',{confirmed:true,revision:state.revision});
    await denied('destination_return',{confirmed:true,revision:state.revision});
    await denied('standby_open',{seconds:900,confirmed:true,revision:state.revision});
    await denied('desktop_quit',{confirmed:true,revision:state.revision});
    await denied('compact_open',{confirmed:true,revision:state.revision});
    await api('task_remove',key);
    const diag=await api('diagnostic_preview');
    check(!diag.preview.includes('打开设置')&&reportContent(diag.preview).includes('完整导出内容'),'report');
    await denied('diagnostics',{export:true});
    await api('diagnostic_drop',{token:diag.token});
    await denied('diagnostic_export',{...diag,confirmed:true});
    const locked=await api('lock');
    check(locked.locked&&!locked.draft&&locked.revision===0&&locked.edit==='0','lock');
    for(const type of ['destination_cancel','voice_state','key_profile','task_list','task_hints','task_watch_help','history','peer_state','device','future_action']){
        await denied(type,{token:'wrong'});
    }
    await denied('copy',{text:'blocked'});
    for(const edge of ['up','left','finish'])await api('unlock_step',{edge});
    check((await api('snapshot')).locked,'short-unlock');
    const restored=await api('unlock');
    check(restored.draft==='打开设置'&&restored.revision>0&&restored.asrStatus==='configured','unlocked');
    await denied('save',{revision:locked.revision,preferences:locked.preferences});
    const masked=await api('private',{enabled:true});
    await denied('ime_begin',{...bindingInput,edit:masked.edit,confirmed:true});
    check(masked.private&&!masked.draft,'private');
    check((await api('destination_cancel',{token:'wrong'}))===null,'private-cancel');
    await denied('diagnostic_preview');
    await denied('history');
    await denied('resident_save',{confirmed:true,revision:masked.revision,editorView:masked.editorView,before:false,enabled:true});
    await denied('resident_status',{revision:masked.revision,editorView:masked.editorView});
    await denied('task_list');
    state=await api('private',{enabled:false});
    clearTasks();page='home';render();
    return !!$('#rail nav')&&!!$('h1')&&!state.draft;
}

function testTaskBoard(check,list){
    const base=list.items[0],before=seq;
    const tasks=Array.from({length:200},(_,i)=>({...base,id:'slot-'+i,revision:i+2,reference:'s'+i+'-same-end',
        provider:i%2?'opencode':'claude',project:'P'+Math.floor(i/2),state:i%2?'approval':'question',since:20+i}));
    for(let n=0;n<100;n++){
        const view=taskSubset(tasks,{...noTaskFilter(),project:'#P'+n,provider:'opencode'});
        check(view.results.length===1&&view.first?.index===2*n+1&&view.first.task===tasks[2*n+1],'task-same-title');
    }
    const sample=tasks.slice(0,6);
    sample[0].pending={id:'63',queued:false};
    sample[1].project='__proto__';sample[1].title='<img>\u202Etitle';
    sample[2].state='running';sample[2].project='';
    sample[3].state='offline';sample[3].project='<img>';
    sample[4].state='unknown';sample[4].pending={id:'65',queued:true};
    sample[5].watching=true;sample[5].hint={age:0,kind:'working',remaining:40};
    board={items:sample,queue:false,sending:false};
    paintTasks(true);
    const first=()=>$('#taskArea [data-action=taskFirst]');
    const rowCount=()=>$$('#taskArea [data-action=taskShow]').length;
    check($('[data-action=taskShow][data-index="1"]').textContent.includes(sample[1].reference),'task-suffix');
    check(!$('#taskArea img')&&$('.task-list .invisible-char')?.textContent==='U+202E'&&first().dataset.id===sample[1].id,'task-pending-precedence');
    check(rowCount()===5&&$('[data-action=taskFold]').getAttribute('aria-expanded')==='false','task-folded');
    actions.taskFold($('[data-action=taskFold]'));check(rowCount()===6,'task-expanded');
    const old=first();
    $('#taskProvider').value='opencode';$('#taskSearch').value='S5-';filterTasks();
    actions.taskFirst(old);
    check(!dom.dialog.open&&first().dataset.index==='5'&&rowCount()===1&&$('#taskCount').textContent.includes('2 项待核对'),'task-search');
    actions.taskFirst(first());
    check(dom.dialog.open&&$('#dialog .inset [dir=ltr]').textContent===sample[5].reference,'task-first-reference');
    dismiss();
    actions.taskGroup($('[data-group=review]'));
    check(!first()&&rowCount()===0,'task-empty');
    actions.taskReset($('[data-action=taskReset]'));
    actions.taskGroup($('[data-group=review]'));
    check(!first()&&rowCount()===2&&$('.task-list').textContent.includes('回执未知')&&$('.task-list').textContent.includes('已入队'),'task-unknown-unsettled');
    actions.taskShow($('[data-action=taskShow][data-index="0"]'));
    const mark=$('#markState');
    check(taskSnapshot(mark,board)===sample[0]&&dom.dialog.open,'task-receipt');
    sample[0].pending.queued=true;
    check(!taskSnapshot(mark,board),'task-queue-update');
    sample[0].pending={id:'64',queued:false};
    invalidateTaskDetail(board);
    check(!dom.dialog.open&&!taskSnapshot(mark,board),'task-new-operation');
    actions.taskReset($('[data-action=taskReset]'));
    const picker=$('#taskProjectFilter');
    editSelector(picker);picker.value='#__proto__';paintTasks(true);
    check(picker.value==='#__proto__'&&taskFilter.project==='','task-picker-refresh');
    endPicker(true);
    check(taskFilter.project==='#__proto__','task-picker-commit');
    check(first().dataset.index==='1'&&rowCount()===1,'task-project');
    sample.splice(1,1);paintTasks(true);
    check(!first()&&rowCount()===0&&$('#taskProjectFilter').value==='#__proto__','task-vanished');
    check(waitTime(150,120)==='标记时间待核对'&&waitTime(0,100)==='标记时间待核对'&&
        waitTime(60,120)==='已标记 1 分钟'&&waitTime(1,93601)==='已标记 1 天 2 小时','task-clock');
    coverTaskView();
    check(!$('#taskSearch')&&!$('.task-list')&&!taskFilter.project&&!taskFilter.search&&seq===before,'task-filter-local');
    resetTaskView();board=list;render();
}

function testLinkedTasks(check,list){
    const c={id:'remote',route:{name:'This Mac'}},t={...list.items[0],since:100};
    const remote=remoteRows(c,{rows:[
        {label:'<button>X</button>',provider:t.provider,project:t.project,state:'review',minutes:null},
        {label:t.title,provider:t.provider,project:t.project,state:'approval',minutes:10},
        {label:t.title,provider:t.provider,project:'',state:'question',minutes:20}
    ]});
    const count=seq;
    check(orderedTasks([t],remote,700).map(e=>e.task).every((r,i)=>r===[remote[2],t,remote[1],remote[0]][i]),'roster-order');
    const subset=taskSubset([t],{...noTaskFilter(),machine:'peer',project:'#'+t.project},remote);
    check(subset.first.task===remote[1]&&subset.first.task.slot===1&&subset.counts.review===1&&subset.results.length===2,'roster-slot');
    check(taskSubset([t],{...noTaskFilter(),machine:'local'},remote).first.task===t,'roster-local');
    const html=remoteTaskRow(remote[0]);
    check(html.includes('rosterTask')&&!html.includes('taskShow')&&!html.includes('<button>X')&&!html.includes(t.reference),'roster-alias');
    confirmDialog('核对','<div id="rosterSheet">'+rosterDescription(remote[2].row)+peerGrant('rosterChecked','我已核对')+'</div>',null,null);
    const frozen=rosterPresentation();
    $('#rosterChecked').setAttribute('style','');
    check(rosterPresentation()===frozen,'roster-empty-style');
    $('#rosterSheet strong').textContent='another';
    check(rosterPresentation()!==frozen&&seq===count,'roster-altered');
    dismiss();
}

function testPermissionCounts(check,list){
    const prior=state.preferences.services;
    const url='http://127.0.0.1:4096';
    state.preferences.services=[...prior,{url,kind:'agent',model:'opencode-v2',boundary:'local',id:'onlyCount'}];
    const t={...list.items[0],provider:'opencode',canReadPermissions:true,reference:'ses_demo',
        permissions:{service:'onlyCount',remaining:35000,url,info:{count:0,fingerprint:'ab125600-590b1f0f'}}};
    const listView={items:[t]};
    observePermissionCounts(listView,performance.now());
    check(permissionCount(t).includes('0 项待审批')&&!permissionCount(t).includes(t.reference),'permission-empty');
    for(const count of [-1,65,'0',0.5]){
        t.permissions.info.count=count;
        check(!permissionCount(t),'permission-rejected');
    }
    t.permissions.info.count=2;
    check(permissionCount(t,true).includes(url)&&!permissionCount({...t,forms:{}})&&!permissionCount({...t,catalog:{}}),'permission-one-source');
    check(!permissionCount({...t,opencodePrivate:true})&&!permissionCount({...t,provider:'claude'}),'permission-private');
    const hidden={...t,opencodePrivate:true};
    check(!questionSection(hidden,'')&&!modelSection(hidden,'')&&!permissionSection(hidden,'').includes('<button'),'permission-other-views');
    check(!permissionCount({...t,permissions:{...t.permissions,service:'wrong'}}),'permission-profile');
    t.permissions.info.fingerprint='<button>text</button>';
    check(!permissionCount(t),'permission-no-markup');
    t.permissions.info.fingerprint='ab125600-590b1f0f';t.permissions.remaining=40001;
    observePermissionCounts(listView,performance.now());
    check(!t.permissions,'permission-lifetime');
    state.preferences.services=prior;
}

function testRecognizerPoint(check){
    const saved=state;
    const p=state.preferences;
    const item={...p.services.find(v=>v.id===p.selected.asr),id:'tested',name:'<img src=x>'};
    const point={id:item.id,allowed:true,stamp:'0000000000000001'};
    state={...state,monitored:true,recognizerPoint:point,preferences:{...p,services:[...p.services,item]}};
    check(!servicePoint().includes('<img')&&servicePoint().includes('restoreAsr'),'recognizer-choice');
    check(checklist(state,{}).some(x=>x.button==='查看记录'),'recognizer-guide');
    const previous={revision:state.revision,previous:null,service:item};
    const result={recognizerPoint:point,revision:state.revision,pointReceipt:{...point,revision:state.revision}};
    check(matchesReceipt(result,'remember',previous)&&!matchesReceipt({...result,pointReceipt:{...result.pointReceipt,stamp:'0000000000000002'}},'remember',previous),'recognizer-receipt');
    state.recognizerPoint={...point,allowed:false};
    check(!servicePoint().includes('restoreAsr')&&servicePoint().includes('forgetAsr'),'recognizer-policy');
    state.recognizerPoint={id:null,stamp:point.stamp,allowed:false};
    check(!servicePoint().includes('restoreAsr')&&!servicePoint().includes('forgetAsr'),'recognizer-forgotten');
    const row={adopted:true,kind:'asr',serviceId:item.id,job:'example',attempt:1,rememberable:true};
    check(savePointButton(row).includes('rememberAsr')&&!savePointButton({...row,adopted:false})&&!savePointButton({...row,rememberable:false}),'recognizer-adopted');
    state.private=true;
    check(!savePointButton(row)&&!servicePoint(),'recognizer-private');
    state=saved;
}

// Simulate only the foreground boundary and IPC replies. Exercise the
// production picker, confirmation, readback and cancellation handlers.
async function checkNetworkSound(check){
    const old={state,page,patch,api,cableFront,cableAction,cableUncertain,cableStopping,lastCableRead,linkConfirmation,patchConfirmation};
    const alias='同名',token='a'.repeat(16),grant='b'.repeat(16),fingerprint='7C'.repeat(32);
    const local='10.1.2.3',remote='10.1.2.4',output='合成虚拟设备',id='c'.repeat(16);
    let seen=0;
    const status=props=>({type:'cable',observation:String(++seen),active:false,items:[],...props});
    const show=(sending,initiator)=>{
        cableEvent(status({token,items:sending?[]:[{id,name:output}],network:{name:alias,localName:alias,
            interfaces:[local],sending,stamp:fingerprint}}));
        $('#remoteAudioNet').value=remote;
        $('#audioInitiator').value=initiator;
        $('#audioInitiator').dispatchEvent(new Event('change',{bubbles:true}));
        return soundProof();
    };
    try{
        page='cable';cableAction=null;cableUncertain=false;cableFront=()=>true;lastCableRead=0n;
        state={...old.state,preferences:{...old.state.preferences,boundary:'lan'}};
        const other='d'.repeat(16),longName=output+' <测试> '+('12345678'.repeat(8));
        cableEvent(status({token,items:[{id,name:output},{id:other,name:longName}],network:{name:alias,localName:alias,
            interfaces:[local,'10.1.2.5'],sending:false,stamp:fingerprint}}));
        $('#remoteAudioNet').value=remote;
        check($('#localAudioNet').value===''&&!soundProof(),'sound-no-implicit-network');
        $('#localAudioNet').value=local;
        check(!$('#remoteAudioOutput').value&&!soundProof(),'sound-no-implicit-output');
        $('#remoteAudioOutput').value=other;
        check(!soundProof(),'sound-not-yet-displayed');
        $('#remoteAudioOutput').dispatchEvent(new Event('change',{bubbles:true}));
        check(soundProof()?.output===longName&&$('#audioOutputName')?.textContent===longName,'sound-full-output');
        $('#audioOutputName').textContent=output;
        check(!soundProof(),'sound-wrong-output');
        for(const sending of [true,false])for(const initiator of ['sender','receiver']){
            const proof=show(sending,initiator),events=[];
            check($('#audioNext')?.textContent.includes(soundRole(proof)),'sound-connection-guidance');
            check(proof?.sending===sending&&proof.initiator===initiator&&proof.remote===remote&&
                proof.output===(sending?null:output)&&proof.id===(sending?null:id)&&
                proof.source===(sending?inventoryVersion.toString():null),'sound-path-proof');
            const turn=lastCableRead;
            api=async(kind,data)=>{
                events.push(kind);
                if(kind==='cable_plan'){
                    check(sameOpening(data.proof,proof)&&data.token===token,'sound-freeze-route');
                    return {grant,proof,remaining:32000};
                }
                if(kind==='cable_link'){
                    check(sameOpening(data.proof,proof)&&data.token===token&&data.grant===grant&&data.confirmed,'sound-confirm-exact');
                    throw new BridgeFailure('timeout',1,'synthetic');
                }
                if(kind==='cable_state')return status({active:true,role:soundRole(proof),status:'已就绪',target:alias,job:'active'});
                throw new CheckFailure('sound-lost-no-effects');
            };
            await actions.planVoiceLink();
            check(dom.dialog.open&&$('#voiceLinkReview')?.textContent.includes(soundRole(proof))&&
                $('#voiceLinkReview').textContent.includes(sending?'准备遥控器':output),'sound-visible-path');
            const submit=dialogCommit;
            const refused=async()=>{
                let failed=false;
                try{await submit();}catch{failed=true;}
                check(failed&&events.length===1,'sound-review-rejected');
            };
            await refused();$('#cableConsent').checked=true;
            const hint=$('#audioNext'),shown=hint.textContent;
            hint.textContent='其他方式';await refused();hint.textContent=shown;
            $('#audioInitiator').value=initiator==='sender'?'receiver':'sender';
            await refused();$('#audioInitiator').value=initiator;
            $('#remoteAudioNet').value='10.1.2.6';
            await refused();$('#remoteAudioNet').value=remote;
            if(!sending){
                const selected=$('#remoteAudioOutput').selectedOptions[0];
                selected.textContent='改名';
                await refused();selected.textContent=output;
            }
            const label=$('#voiceLinkReview .tip'),before=label.textContent;
            label.textContent='换方向';await refused();label.textContent=before;
            await submit();
            check(patch.active&&events.join(',')==='cable_plan,cable_link,cable_state'&&$('#cableStatus')&&
                !cableEvent({type:'cable',observation:String(turn),active:false})&&patch.active,'sound-read-after-lost');
        }
        const start=show(false,'receiver'),pending=[];
        let fail;
        api=async(kind)=>{
            pending.push(kind);
            if(kind==='cable_plan')return {grant,proof:start,remaining:32000};
            if(kind==='cable_link')return new Promise((_,reject)=>{fail=reject;});
            if(kind==='cable_stop')return status({status:'已停止'});
            throw new CheckFailure('sound-stale-request');
        };
        await actions.planVoiceLink();
        $('#cableConsent').checked=true;
        const launched=dialogCommit();
        check(!!$('#page [data-action="stopCable"]'),'sound-stop-before-reply');
        await actions.stopCable();
        const next=status({active:true,target:'新目标',role:'本机主动接收',status:'新任务',job:'other'});
        cableEvent(next);
        fail(new BridgeFailure('timeout',2,'old'));await launched;
        check(patch.job==='other'&&pending.join(',')==='cable_plan,cable_link,cable_stop','sound-old-catch-keeps-next');
        let stops=0,reads=0;
        api=async kind=>{
            if(kind==='cable_stop'){stops++;throw new BridgeFailure('timeout',3,'lost stop');}
            if(kind==='cable_state'){reads++;return status({active:true,job:'other',status:'不要采纳'});}
            throw new CheckFailure('sound-unexpected-stop-retry');
        };
        await actions.stopCable();
        check(cableUncertain&&stops===1&&reads===1&&$('#page [data-action="checkCable"]')&&
            !$('#cableStatus'),'sound-stop-still-active');
        cableEvent(status({active:true,job:'other',status:'迟到'}));
        check(!$('#cableStatus')&&cableUncertain,'sound-old-status-stays-uncertain');
        api=async kind=>{check(kind==='cable_state','sound-only-status');return status({status:'已停止'});};
        await actions.checkCable();
        check(!patch.active&&!cableUncertain&&cableStopping===null,'sound-stop-now-known');
        cableEvent(status({active:true,job:'finished',target:alias}));
        const oldUpdate=status({active:true,job:'finished',target:alias});
        api=async kind=>{check(kind==='cable_stop','sound-leave-stop');return status({status:'已停止'});};
        await leaveCable();
        check(!cableEvent(oldUpdate)&&!patch.active&&!cableUncertain,'sound-no-resurrection-after-leave');
        show(false,'receiver');
        const waiting={...patch,grant};
        const actionsSeen=[];
        api=async(kind,data)=>{
            actionsSeen.push(kind);
            if(kind==='cable_plan')throw new BridgeFailure('timeout',4,'lost');
            if(kind==='cable_state')return {...waiting,observation:String(++seen)};
            if(kind==='cable_dismiss'&&data.grant===grant)throw new BridgeFailure('timeout',5,'lost');
            throw new CheckFailure('sound-plan-no-restart');
        };
        await actions.planVoiceLink().catch(()=>{});
        check(!!$('#page [data-action="dismissCablePlan"]')&&!dom.dialog.open,'sound-close-invisible-grant');
        await actions.dismissCablePlan().catch(()=>{});
        check(!!$('#page [data-action="dismissCablePlan"]')&&actionsSeen.join(',')===
            'cable_plan,cable_state,cable_dismiss,cable_state','sound-dismiss-missing-reply');
        cableEvent(status({token:null,items:[{id,name:output}],status:'本机通道未开启'}));
        check(!$('#page [data-action="chooseCable"]')&&$('#page [data-action="scanCable"]'),'sound-fresh-local-list-needed');
    }finally{
        linkConfirmation=null;patchConfirmation=false;dismiss();
        ({state,page,patch,api,cableFront,cableAction,cableUncertain,cableStopping,lastCableRead,linkConfirmation,patchConfirmation}=old);
        render();
    }
}

async function checkRadioGuide(check){
    const saved={state,device,page,api,soundForeground,dropSound};
    const token='meter-'+'a'.repeat(32);
    const single={count:1,matched:true,radioAccess:'undecided',bluetooth:false};
    const sent=[],dropped=[];
    try{
        page='home';state={...state,monitored:true,platform:'macos',private:false,locked:false,
            preferences:{...state.preferences,microphone:'remote'}};
        device=single;
        const tasks=(data,d)=>checklist(data,d).map(item=>item.action);
        const pending=tasks(state,device);
        check(pending.includes('requestRadio')&&!pending.includes('bluetooth')&&!pending.includes('soundCheck'),
            'radio-request-or-sound');
        for(const [view,record] of [[{platform:'windows'},single],[{monitored:false},single],[{private:true},single],
            [{}, {...single,count:2}],[{},{...single,changed:true}],[{},{...single,radioAccess:'denied'}],
            [{},{...single,bluetooth:true,radioAccess:'allowed'}]]){
            check(!tasks({...state,...view},record).includes('requestRadio'),'radio-request-scope');
        }
        showGuide();
        const link=$('#guide [data-key=requestRadio]');
        check(validRadioGuide(link),'radio-original-button');
        link.dataset.key='soundCheck';
        check(!validRadioGuide(link),'radio-changed-action');link.dataset.key='requestRadio';
        device={...single,bluetooth:true,radioAccess:'allowed'};
        check(!validRadioGuide(link),'radio-changed-status');
        device=single;dismiss();
        soundForeground=()=>true;
        dropSound=(c,id=c.token)=>{if(id)dropped.push(id);};
        let permission=true;
        api=async method=>{
            sent.push(method);
            if(method!=='soundcheck_prepare')throw new CheckFailure('radio-guide-started-test');
            return {type:'soundcheck',phase:'preview',sequence:0,token,permission};
        };
        await offerSound('permission');
        check(soundPanel?.permission&&$('[data-action="accept"]')?.textContent==='申请蓝牙权限'&&
            !$('#soundLevel')&&!soundPanel.confirmed&&$('#dialogTitle').textContent==='申请蓝牙访问'&&
            soundTimeoutText(soundPanel).includes('未收音'),'radio-preview-only');
        dismiss();
        permission=false;
        await offerSound('permission');
        check(soundPanel?.closed&&!$('[data-action="accept"]')&&!$('#soundLevel')&&!soundPanel.confirmed&&
            dropped.length===2&&dropped.every(t=>t===token)&&sent.join(',')==='soundcheck_prepare,soundcheck_prepare',
            'radio-no-upgrade-to-capture');
        check(!soundTimeoutText(soundPanel).includes('试音')&&
            $('#soundStopStatus').textContent.includes('未收音')&&!$('#soundStopStatus').textContent.includes('松开'),
            'radio-no-trial-advice');
    }finally{
        closeSound();dismiss();({state,device,page,api,soundForeground,dropSound}=saved);render();
    }
}

function checkPairingHelp(check){
    const saved={state,device,page,api,inventoryTurn},calls=[];
    try{
        api=async method=>{calls.push(method);};
        page='home';device={matched:false,count:0};
        for(const platform of ['macos','windows']){
            state={...saved.state,platform,locked:false,private:false};
            render();
            const open=$('#page [data-action="pairingHelp"]');
            check(open&&$('#page [data-key="pairing"]')&&!dom.dialog.open,'pair-how-to-open');
            pairingHelp(open);
            const guide=$('#pairingHelp');
            check(guide&&dom.dialog.open&&guide.querySelector('.handset[inert][aria-hidden="true"]')&&
                guide.querySelectorAll('.keycap').length===13&&!guide.querySelector('.handset button')&&
                guide.querySelectorAll('[data-key=home],[data-key=menu]').length===2&&
                guide.querySelector('[data-action=help][data-key=pairing]')&&
                !dom.dialog.querySelector('[data-action=accept]'),'pair-how-to-passive');
            check(guide.textContent.includes('房子')&&guide.textContent.includes('三横线')&&
                guide.textContent.includes('忽略此设备')===(platform==='macos')&&
                guide.textContent.includes('添加设备')===(platform==='windows'),'pair-how-to-platform');
            dismiss();
            render();pairingHelp(open);
            check(!dom.dialog.open,'pair-how-to-stale');
        }
        state={...saved.state,platform:'macos',locked:false,private:false};
        device={matched:false,count:2};render();
        pairingHelp($('#page [data-action=pairingHelp]'));
        check($('#pairingHelp')?.textContent.includes('多只')&&!$('#pairingHelp .handset')&&
            !$('#pairingHelp')?.textContent.includes('忽略此设备'),'pair-how-to-ambiguous');
        dismiss();
        device={matched:true,count:1};render();
        check(!$('#page [data-action=pairingHelp]')&&$('#page [data-action=practice]'),'pair-how-to-already-present');
        device={matched:false,count:0};page='remote';render();
        check($('#inventoryPanel [data-action=pairingHelp]'),'pair-how-to-remote');
        for(const update of [{matched:true,count:1},{matched:false,count:2},{matched:false,inventory_complete:false},null]){
            device={matched:false,count:0};render();
            pairingHelp($('#inventoryPanel [data-action=pairingHelp]'));
            check(dom.dialog.open&&$('#pairingHelp'),'pair-how-to-open-remote');
            const next={generation:String(inventoryVersion),turn:String(inventoryTurn+1n)};
            acceptInventory({...next,matched:false,count:0});
            check(dom.dialog.open&&$('#pairingHelp'),'pair-how-to-unchanged');
            if(update)acceptInventory({...next,turn:String(inventoryTurn+1n),...update});
            else acceptInventory({});
            check(!dom.dialog.open,'pair-how-to-close-same-generation');
        }
        device={matched:false,count:0};state.private=true;render();
        check(!$('#page [data-action=pairingHelp]')&&!calls.length,'pair-how-to-no-command');
    }finally{
        dismiss();({state,device,page,api,inventoryTurn}=saved);render();
    }
}

function checkReviewScrolling(check){
    const pad=fromPad;
    let confirmed=0;
    const arrow=(key,repeat=false)=>{
        const event=new KeyboardEvent('keydown',{key,code:key,bubbles:true,cancelable:true,repeat});
        document.activeElement.dispatchEvent(event);
        check(event.defaultPrevented,'review-local-key');
    };
    try{
        // Fixed-height content makes both scroll regions overflow, regardless
        // of the workstation size. Synthetic keys never leave this WebView.
        const long=sharedWindowDetails([{label:'示例',id:'w'}],{w:('W'.repeat(20)+' ').repeat(12).trim()});
        const review='<div id="peerWindowReview">'+('<p>核对内容</p>'.repeat(150))+long+'</div>';
        confirmDialog('核对设备',review,'确认',()=>{confirmed++;});
        const body=dom.dialog.querySelector('.dialog-body>.stack'),close=dom.dialog.querySelector('[data-action="dismiss"]');
        const nested=body.querySelector('.limit');
        body.style.maxHeight='200px';body.style.overflowY='auto';
        nested.style.maxHeight='65px';
        const original=$('#peerWindowReview').innerHTML;
        close.focus();arrow('ArrowDown');
        check(document.activeElement===body&&body.scrollTop===0,'review-start-at-top');
        arrow('ArrowDown');
        const advanced=body.scrollTop;
        check(advanced>0&&advanced<=body.clientHeight&&document.activeElement===body,'review-next-portion');
        arrow('ArrowDown',true);
        check(body.scrollTop===advanced,'review-no-autorepeat');
        arrow('ArrowUp');
        check(body.scrollTop===0,'review-previous-portion');
        arrow('Enter');
        document.activeElement.dispatchEvent(new KeyboardEvent('keyup',{key:'Enter',code:'Enter',bubbles:true,cancelable:true}));
        check(!pressed&&!confirmed&&dom.dialog.open&&document.activeElement===body,'review-enter-inert');
        body.scrollTop=body.scrollHeight;arrow('ArrowDown');
        check(document.activeElement===nested,'review-next-field');
        arrow('ArrowDown');
        check(nested.scrollTop>0&&document.activeElement===nested,'review-nested-content');
        arrow('ArrowRight');
        check(document.activeElement?.dataset.action==='dismiss'&&document.activeElement!==close&&
            $('#peerWindowReview').innerHTML===original&&!confirmed,'review-skip-to-cancel');
    }finally{cancelGestures();fromPad=pad;dismiss();}
}

// Run the real review, submit and readback handlers. No IPC, addresses or
// draft contents leave this isolated view. Only visibility and replies are fake.
async function checkPickupFlow(check){
    const saved={state,page,peers,cards,api,peerForeground,peerAway,lastPeerRead,rememberedRange,badSelection,peerStartPending,retiredRecord};
    const mark='a'.repeat(32),stamp='b'.repeat(32),control='c'.repeat(32);
    const local='10.1.2.3',remote='10.1.2.4',word='同词';
    const base={type:'peer',local,remote,mine:{name:'同名',print:'A'.repeat(64)},other:{name:'同名',print:'B'.repeat(64)},
        checked:true,paired:true,reviewing:false,previewing:false,sending:false,offering:false,
        connectionStart:null,incoming:null,receiving:null,selected:null,pickup:null,roster:null};
    let signal=0;
    const snapshot=data=>({...base,...data,observation:String(++signal)});
    const begin=()=>{
        resetTransferCheck();clearPickupRead();page='peer';peerAway=false;peerStartPending=null;
        state={...saved.state,draft:'同词🌱同词',preferences:{...saved.state.preferences,boundary:'lan'}};
        peers=snapshot({});cards=[local];lastPeerRead=0n;badSelection=null;
        rememberedRange={edit:state.edit,start:4,end:6};render();
    };
    const confirm=async()=>{
        check(dom.dialog.open&&typeof dialogCommit==='function','pickup-displayed-confirmation');
        await dialogCommit();
    };
    try{
        peerForeground=()=>true;
        begin();
        // The host pushes the final state before returning a slightly older
        // response to save. The consumed grant must not leave a live button.
        const first=snapshot({paired:false,offering:true,candidate:true}),savedPair=snapshot({});
        const last=snapshot({status:'已保存配对'});
        peers=first;render();
        let release;
        const save=startPeerAction('trust',mark,activeView,()=>new Promise(ok=>{release=ok;}));
        peerState(last);
        check(peerActive()&&!$('#page header [data-action="peerStop"]'),'pair-guard-without-live-button');
        release(savedPair);await save;
        check(lastPeerRead===BigInt(last.observation)&&!peerActive()&&!$('#page header [data-action="peerStop"]')&&
            $('#peerSetup')&&peers.status==='已保存配对','pair-saved-not-connected');
        // No destructive shortcut before a successful read of a specific
        // record. A different observation with the same labels cannot remove it.
        begin();
        const deletion=[];
        peers=snapshot({checked:false,paired:false,mine:null,other:null});render();
        check(!$('[data-action="peerForget"]'),'pair-no-blind-removal');
        for(const damaged of [false,true]){
            const record=damaged?{checked:false,paired:false,mine:null,other:null}:{};
            const id=damaged?control:stamp;
            peers=snapshot({...record,recordId:id,pairUnconfirmed:false});render();
            check($('#page [data-action="peerForget"]'),'pair-record-action');
            api=async(kind,data)=>{
                deletion.push(kind);
                if(kind==='peer_review'){
                    check(data.action==='peer_forget'&&data.params.record.id===id,'pair-record-proof');
                    return {grant:mark};
                }
                if(kind==='peer_forget'&&data.grant===mark)return snapshot({paired:false,mine:null,other:null});
                throw new CheckFailure('pair-record-no-other-writes');
            };
            await actions.peerForget($('#page [data-action="peerForget"]'));
            const sheet=$('#peerWindowReview');
            check(sheet&&sheet.querySelectorAll('.fingerprint').length===(damaged?0:2)&&
                sheet.textContent.includes(damaged?'无法辨认':'同名'),'pair-removal-preview');
            const approve=dialogCommit;
            const observed=peers;
            peers={...observed,recordId:mark};
            check(await approve().then(()=>false,()=>true),'pair-removal-different-id');
            peers=observed;
            if(!damaged){
                const shown=sheet.querySelector('.fingerprint span');
                const saved=shown.textContent;shown.textContent='0000';
                check(await approve().then(()=>false,()=>true),'pair-removal-details-changed');
                shown.textContent=saved;
            }
            await confirm();
            check(!peers.paired&&!$('#page [data-action="peerForget"]'),'pair-one-removal');
        }
        check(deletion.join(',')==='peer_review,peer_forget,peer_review,peer_forget','pair-removal-counts');
        begin();
        {
            const seen=[];
            const entry=snapshot({recordId:mark,pairUnconfirmed:false,status:'已恢复配对，接收权限仍然关闭'});
            peers=entry;state.preferences.boundary='local';render();
            api=async(kind,data)=>{
                seen.push(kind);
                if(kind==='peer_review')return {grant:control};
                if(kind==='peer_forget'||kind==='peer_state')throw new BridgeFailure('timeout',11,'synthetic');
                if(kind==='peer_record'&&data.confirmed)return snapshot({checked:true,paired:false,interfaces:[],mine:null,other:null});
                throw new CheckFailure('pair-no-unplanned-operation');
            };
            await actions.peerForget($('#page [data-action="peerForget"]'));
            await confirm().catch(()=>{});
            check(!$('#page [data-action="peerForget"]')&&$('#page [data-action="peerRecord"]')&&
                !reviewedPair(entry)&&dom.page.textContent.includes('移除结果未确认')&&
                !/已配对|已恢复配对|同名/.test(dom.page.textContent),'pair-lost-removal-read-only');
            await actions.peerRecord();
            check(!peers.paired&&!cards.length&&state.preferences.boundary==='local'&&
                seen.join(',')==='peer_review,peer_forget,peer_state,peer_record','pair-local-inspection-only');
            state.preferences.boundary='lan';render();
            check(!dom.page.textContent.includes('没有找到可用'),'pair-no-false-network-scan');
            retiredRecord=null;
        }
        begin();
        {
            const refreshed=[],initial=snapshot({recordId:mark,recordForm:mark,pairUnconfirmed:false});
            peers=initial;render();
            api=async kind=>{
                refreshed.push(kind);
                if(refreshed.length<=2)throw new BridgeFailure('timeout',12,'synthetic');
                return snapshot({recordId:refreshed.length===3?control:stamp,
                    recordForm:refreshed.length===5?control:mark,pairUnconfirmed:false,interfaces:[local]});
            };
            await actions.peerPrepare();
            check(!$('#page [data-action="peerForget"]')&&!$('#peerSetup')&&
                !dom.page.textContent.includes('已配对')&&$('#page [data-action="peerRecord"]'),'pair-refresh-unknown');
            await actions.peerRecord();
            check($('#page [data-action="peerForget"]')?.dataset.record===control&&
                !$('#peerSetup')&&!cards.length,'pair-recovered-local-only');
            await actions.peerPrepare();
            $('#peerAddress').value='10.1.2.7';$('#grantText').checked=true;
            peerState(snapshot({recordId:stamp,recordForm:mark,pairUnconfirmed:false,interfaces:[local]}));
            check($('#grantText').checked&&$('#peerAddress').value==='10.1.2.7','pair-refresh-same-content');
            api=async kind=>{
                refreshed.push(kind);
                return snapshot({recordId:control,recordForm:control,other:{...base.other,name:'另一个短名'},local:null,remote:null,
                    pairUnconfirmed:false,interfaces:[local]});
            };
            await actions.peerPrepare();
            check(!$('#grantText').checked&&!$('#peerAddress').value&&refreshed.join(',')===
                'peer_prepare,peer_state,peer_record,peer_prepare,peer_prepare','pair-refresh-replaced-content');
        }
        for(const result of ['matched','wrong','unknown','failed-read']){
            begin();
            peers=snapshot({paired:false,offering:true,candidate:true});render();
            const attempted=[];
            let error=false;
            await startPeerAction('trust',mark,activeView,async kind=>{
                attempted.push(kind);
                if(kind==='trust'||result==='failed-read')throw new BridgeFailure('timeout',1,'synthetic');
                if(kind!=='state')throw new CheckFailure('pair-lost-write-once');
                if(result==='unknown')return snapshot({pairUnconfirmed:true,checked:false,paired:false});
                if(result==='wrong')return snapshot({other:{name:'同名',print:'C'.repeat(64)}});
                return snapshot({pairUnconfirmed:false});
            }).catch(()=>{error=true;});
            check(attempted.join(',')==='trust,state'&&error===(result!=='matched')&&!peerStartPending&&
                (error||!peerSession()&&dom.notice.textContent.includes('这组配对')),'pair-lost-ack-'+result);
        }
        for(const receive of [true,false]){
            begin();
            const opened=[],method=receive?'peer_receive':'peer_select';
            $('#grantText').checked=true;
            api=async(kind,data)=>{
                opened.push(kind);
                if(kind==='peer_review'){
                    check(data.action===method&&data.params.local===local&&data.params.remote===remote&&
                        (receive?data.params.text&&!data.params.pages:data.params.textOnly),'pair-reviewed-purpose');
                    return {grant:mark};
                }
                if(kind===method&&data.grant===mark&&data.confirmed){
                    const permission={text:true,pages:false};
                    return snapshot(receive?{connectionStart:mark,receiving:permission}:{connectionStart:mark,selected:permission,control,textOnly:true});
                }
                throw new CheckFailure('pair-unexpected-action');
            };
            await (receive?actions.peerReceive():actions.peerTextOnly());
            const submit=dialogCommit;
            const refused=async()=>{
                let denied=false;
                try{await submit();}catch{denied=true;}
                check(denied&&opened.length===1&&dom.dialog.open,'pair-changed-before-confirm');
            };
            $('#peerAddress').value='10.1.2.8';await refused();$('#peerAddress').value=remote;
            $('#peerLocal').value='';await refused();$('#peerLocal').value=local;
            if(receive){
                $('#grantPages').checked=true;await refused();$('#grantPages').checked=false;
            }
            const stamp=$('#peerWindowReview .fingerprint span'),before=stamp.textContent;
            stamp.textContent='0000';await refused();stamp.textContent=before;
            await confirm();
            check(opened.join(',')==='peer_review,'+method&&peerSession()&&$('#page header [data-action="peerStop"]')&&
                !$('#grantText')&&!$('#page [data-action="sendPage"]'),'pair-original-purpose-only');
        }
        begin();
        const windowsSeen=[];
        api=async kind=>{
            windowsSeen.push(kind);
            if(kind==='peer_review')return {grant:mark};
            if(kind==='peer_receive')return snapshot({connectionStart:mark,receiving:{text:false,pages:false},sharing:[{label:'示例'}]});
            throw new CheckFailure('pair-windows-extra');
        };
        await peerApproval('receive',{...routes(),list:stamp,windows:[{id:mark,label:'示例'}]},'切一次窗口','<p>示例</p>','确认');
        const review=$('#peerWindowReview')?.textContent;
        check(review?.includes(local)&&review.includes(remote)&&review.includes(base.other.print),'pair-windows-show-route');
        $('#peerAddress').value='10.1.2.5';
        const denied=await confirm().then(()=>false,()=>true);
        check(denied&&windowsSeen.length===1&&dom.dialog.open,'pair-windows-route-changed');
        $('#peerAddress').value=remote;
        await confirm();
        check(windowsSeen.join(',')==='peer_review,peer_receive'&&peers.sharing?.length===1,'pair-windows-route-confirmed');
        // The listener can report a new arrival before the activation reply.
        // The setup form is then gone. Never stop or clear that valid inbox.
        for(const order of ['before','after','stopped','lost']){
            begin();
            const sent=[],receiving={text:true,pages:true},grantInfo={receiving,connectionStart:mark};
            $('#grantText').checked=true;$('#grantPages').checked=true;
            api=async(kind,data)=>{
                sent.push(kind);
                if(kind==='peer_review')return {grant:mark};
                if(kind==='peer_receive'&&data.grant===mark){
                    const reply=snapshot(grantInfo);
                    if(order==='before'||order==='lost'){
                        peerState(snapshot({...grantInfo,incoming:{token:stamp,text:word}}));
                        check(!$('#peerPermissions')?.textContent.includes('允许轻遥页面切换'),'pair-awaiting-pages');
                    }
                    if(order==='lost')throw new BridgeFailure('timeout',1,'synthetic');
                    if(order==='stopped')peerState(snapshot({}));
                    return reply;
                }
                if(kind==='peer_state'&&order==='lost')return snapshot({...grantInfo,incoming:{token:stamp,text:word}});
                throw new CheckFailure('pair-stop-new-reception');
            };
            await actions.peerReceive();
            if(order==='lost'){
                await confirm().catch(()=>{});
                check(sent.join(',')==='peer_review,peer_receive,peer_state'&&peers.incoming?.token===stamp&&
                    !pageReception&&$('#peerPermissions')?.textContent.includes('翻页未确认'),'pair-read-inbox-no-pages');
                continue;
            }
            await confirm();
            if(order==='after')peerState(snapshot({...grantInfo,incoming:{token:stamp,text:word}}));
            check(sent.join(',')==='peer_review,peer_receive'&&
                (order==='stopped'?!peerActive()&&!pageReception:pageReception&&peers.incoming?.token===stamp&&
                    !!$('#page header [data-action="peerStop"]')),'pair-pages-start-'+order);
            if(order!=='stopped'){
                check($('#peerPermissions')?.textContent.includes('允许轻遥页面切换'),'pair-pages-confirmed');
                peerState(snapshot({...grantInfo,other:{name:'同名',print:'C'.repeat(64)}}));
                peerState(snapshot(grantInfo));
                check(!pageReception,'pair-no-page-revival');
            }
            revokePageReception();
        }
        {
            const request={action:'receive',id:mark,mine:base.mine.print,params:{local,remote,fingerprint:base.other.print,
                windows:[{label:'选定目标'}]}};
            const current=snapshot({connectionStart:mark,receiving:{text:false,pages:false},sharing:[{label:'选定目标'}]});
            check(connectionMatches(request,current)&&
                [{connectionStart:stamp},{local:remote},{remote:local},{mine:{print:base.other.print}},
                 {other:{print:base.mine.print}},{sharing:[{label:'另一窗口'}]},{sharing:[]},
                 {receiving:{text:true,pages:false}},{receiving:{text:false,pages:true}}]
                .every(change=>!connectionMatches(request,{...current,...change})),'connection-window-route-identity');
        }
        for(const selecting of [false,true]){
            begin();
            const calls=[],method=selecting?'peer_select':'peer_receive';
            const open=selecting?actions.peerTextOnly:actions.peerReceive;
            const choices=selecting?{selected:{text:true,pages:false},control,textOnly:true}:{receiving:{text:true,pages:false}};
            const live=()=>snapshot({connectionStart:mark,...choices});
            let read=0;
            api=async kind=>{
                calls.push(kind);
                if(kind==='peer_review')return {grant:mark};
                if(kind===method||kind==='peer_state'&&++read===1)throw new BridgeFailure('timeout',1,'synthetic');
                if(kind==='peer_state'&&read===2)return {...live(),connectionStart:stamp};
                if(kind==='peer_state'&&read===3)return snapshot({connectionStart:undefined});
                if(kind==='peer_state'&&read===4)return live();
                throw new CheckFailure('connection-start-extra');
            };
            $('#grantText').checked=true;
            await open();await confirm().catch(()=>{});
            check($('#connectionPending')&&$('#page [data-action="peerStop"]')&&!$('#peerSetup')&&
                !peerSession()&&peerActive()&&calls.join(',')==='peer_review,'+method+',peer_state','connection-no-second-start');
            await actions.checkConnection();
            check(!peerSession()&&$('#connectionPending')&&calls.length===4,'connection-invalid-read');
            await actions.checkConnection();
            check(!peerSession()&&$('#connectionPending')&&calls.length===5,'connection-incomplete-idle');
            await actions.checkConnection();
            check(peerSession()&&!$('#connectionPending')&&calls.join(',')==='peer_review,'+method+',peer_state,peer_state,peer_state,peer_state',
                'connection-read-resumes');
        }
        for(const incoming of [false,true]){
            begin();
            const steps=[],perms={text:incoming,pages:true};
            api=async kind=>{
                steps.push(kind);
                if(kind==='peer_review')return {grant:mark};
                if(kind==='peer_receive')throw new BridgeFailure('timeout',1,'synthetic');
                if(kind==='peer_state')return snapshot({connectionStart:mark,receiving:perms,
                    incoming:incoming?{token:stamp,text:word}:null});
                throw new CheckFailure('no-pages-after-read');
            };
            $('#grantText').checked=incoming;$('#grantPages').checked=true;
            await actions.peerReceive();await confirm();
            check(!pageReception&&peers.receiving?.pages&&dom.notice.textContent.includes('来稿')===incoming&&
                steps.join(',')==='peer_review,peer_receive,peer_state','connection-no-phantom-mail');
        }
        for(const loseStop of [false,true]){
            begin();
            let resolveLaunch;
            const calls=[],started=snapshot({connectionStart:mark,receiving:{text:true,pages:true}});
            let read=0;
            api=async kind=>{
                calls.push(kind);
                if(kind==='peer_review')return {grant:mark};
                if(kind==='peer_receive')return new Promise(ok=>{resolveLaunch=ok;});
                if(kind==='peer_stop'&&!loseStop)return snapshot({});
                if(kind==='peer_stop'||kind==='peer_state'&&++read===1)throw new BridgeFailure('timeout',2,'synthetic');
                if(kind==='peer_state')return snapshot({});
                throw new CheckFailure('connection-unexpected-retry');
            };
            $('#grantText').checked=true;$('#grantPages').checked=true;
            await actions.peerReceive();const waiting=confirm();
            check($('#connectionPending')&&$('#page [data-action="peerStop"]')&&!$('#peerSetup'),'connection-stoppable');
            await actions.peerStop();
            if(loseStop){
                peerState(started);
                check($('#connectionPending')&&!pageReception&&!peers.receiving,'connection-stop-uncertain');
                await actions.checkConnection();
            }
            check(!$('#connectionPending')&&!!$('#peerSetup')&&!peerActive(),'connection-stop-acknowledged');
            const successor=snapshot({connectionStart:stamp,receiving:{text:true,pages:false}});
            peerState(successor);
            resolveLaunch(started);await waiting;
            check(peers===successor&&!pageReception&&calls.join(',')==='peer_review,peer_receive,peer_stop'+
                (loseStop?',peer_state,peer_state':''),'connection-late-success-does-not-stop-next');
        }
        begin();
        {
            const calls=[];
            let finish,reads=0;
            api=async kind=>{
                calls.push(kind);
                if(kind==='peer_review')return {grant:mark};
                if(kind==='peer_select')return new Promise(ok=>{finish=ok;});
                if(kind==='peer_stop'||kind==='peer_state'&&++reads<=2)throw new BridgeFailure('timeout',3,'synthetic');
                if(kind==='peer_state'&&reads===3)return snapshot({connectionStart:mark,selected:{text:true,pages:false},textOnly:true});
                if(kind==='peer_state')return snapshot({});
                throw new CheckFailure('connection-local-only-extra');
            };
            await actions.peerTextOnly();const opening=confirm();
            await actions.peerStop();
            state.preferences.boundary='local';render();
            await actions.checkConnection();
            check(reads===2&&$('#connectionPending [data-action="checkConnection"]'),'connection-local-after-missing');
            await actions.checkConnection();
            check(reads===3&&$('#connectionPending')&&!peers.selected,'connection-local-reject-active');
            await actions.checkConnection();
            check(reads===4&&!peerActive()&&!$('#connectionPending')&&$('#page [data-action="allowLan"]'),
                'connection-local-read-only');
            finish(snapshot({connectionStart:mark,selected:{text:true,pages:false},textOnly:true}));await opening;
            check(!peerActive()&&!peers.selected&&calls.join(',')==='peer_review,peer_select,peer_stop,peer_state,peer_state,peer_state,peer_state',
                'connection-local-no-restore');
        }
        for(const phase of ['inbox','unknown']){
            begin();
            const sent=[];
            const waiting={pickup:'waiting',remaining:34,textOnly:true,sending:true,
                transfer:{phase:'waiting',turn:'1',here:true},pickupStart:mark};
            let reads=0;
            api=async(kind,data)=>{
                sent.push(kind);
                if(kind==='peer_review'){
                    check(data.action==='peer_offer'&&data.params.remote===remote&&data.params.fingerprint===base.other.print,'pickup-offer-address');
                    return {grant:mark};
                }
                if(kind==='peer_offer'&&data.grant===mark)return snapshot({pickup:'choose',pickupStart:mark,control,textOnly:true});
                if(kind==='peer_preview'){
                    const {text,...span}=data.span;
                    check(data.target.pickup&&text===word&&span.selected&&span.start===4&&span.end===6,'pickup-exact-selection');
                    return {token:stamp,turn:'1',text,remaining:35000,
                        proof:{target:data.target,control,textOnly:true,editorView:data.editorView,span,bytes:6,previous:null}};
                }
                if(kind==='peer_confirm'){
                    check(data.confirmed&&data.token===stamp&&data.reviewed===word&&data.proof.target.pickup,'pickup-handoff');
                    return snapshot(waiting);
                }
                if(kind==='peer_state')return snapshot(++reads===1?waiting:{transfer:{turn:'1',phase,here:false}});
                throw new CheckFailure('pickup-unexpected-request');
            };
            await actions.offerOne();
            await confirm();
            const send=$('#page [data-action="peerPreview"][data-origin="range"]');
            check(send&&!send.disabled,'pickup-offer-button');
            await actions.peerPreview(send);
            await confirm();
            check(peers.pickup==='waiting','pickup-await-receipt');
            await checkSend();await checkSend();
            check(peers.transfer?.phase===phase&&!checkingSend&&!transferPoll&&
                sent.join(',')==='peer_review,peer_offer,peer_preview,peer_confirm,peer_state,peer_state','pickup-only-reads-after-write');
        }
        begin();
        const calls=[];
        api=async(kind,data)=>{
            calls.push(kind);
            if(kind==='peer_review'&&data.action==='peer_collect')return {grant:mark};
            if(kind==='peer_collect'&&data.grant===mark)throw new BridgeFailure('timeout',23,'lost');
            if(kind==='peer_state'){
                const event={pickupStart:mark,remaining:12,receiving:{text:true,pages:false}};
                if(calls.length===3)return snapshot({...event,pickup:'collecting'});
                return snapshot({...event,pickup:'inbox',incoming:{token:stamp,text:word}});
            }
            throw new CheckFailure('pickup-collect-no-retry');
        };
        await actions.collectOne();
        await confirm();
        check(peers.pickup==='collecting'&&!!$('#page [data-action="checkPickup"]'),'pickup-after-start-lost');
        await actions.checkPickup();
        check(peers.pickup==='inbox'&&peers.incoming.text===word&&state.draft==='同词🌱同词'&&
            calls.join(',')==='peer_review,peer_collect,peer_state,peer_state','pickup-read-without-apply');
    }finally{
        resetTransferCheck();clearPickupRead();dismiss();peerReview='';
        ({state,page,peers,cards,api,peerForeground,peerAway,lastPeerRead,rememberedRange,badSelection,peerStartPending,retiredRecord}=saved);
        render();
    }
}

async function checkFlows(check,denied){
    const prior=page,rev=state.revision,edit=state.edit;
    const defaults=state.preferences.workflow;
    let count=0;
    for(const workflow of Object.keys(workflowOptions)){
        const sample=await api('workflow_preview',{revision:rev,workflow});
        check(sample.id===workflow&&flowDetails(sample).includes('内置例句'),'workflow-preview');
        if(sample.kind==='model')check(!sample.result,'model-no-fabricated-output');
        if(workflow==='W05')check(sample.result.includes('src/rust/main.rs')&&sample.result.includes('在 Rust 里'),'workflow-terms');
        count++;
    }
    check(count===12&&state.preferences.workflow===defaults,'workflow-twelve');
    for(const request of [{workflow:'W88',revision:rev},{workflow:'W03',revision:rev+1}])await denied('workflow_preview',request);
    await denied('workflow_default',{previous:defaults,workflow:'W03',revision:rev,confirmed:true});
    page='voice';render();
    const input=$('#editor');
    pageFlow={view:activeView,id:'W08',rev};
    paintWorkflow();
    check(activeFlow()==='W08'&&$('#flowAction').dataset.action==='rewrite'&&$('#editor')===input,'flow-temporary');
    leaveFlowPage();
    check(activeFlow()===defaults&&$('#editor')===input&&state.edit===edit&&state.revision===rev,'flow-exit');
    page=prior;render();
}

async function checkDictionaryBridge(check,denied){
    const before=state.preferences,prior=page;
    const special='__proto__',entries=[{source:'x=>y',replacement:' x => y '},{source:'<b>例</b>',replacement:''}];
    const dictionaries={...before.dictionaries,[special]:entries,constructor:[{source:'另一个',replacement:'other'}]};
    state=await api('save',{revision:state.revision,preferences:{...before,dictionaries,dictionary:special}});
    check(Object.hasOwn(state.preferences.dictionaries,special)&&state.preferences.dictionaries[special][0].source==='x=>y','dictionary-json' );
    const review=await api('dictionary_sample',{revision:state.revision,project:special,sample:'x=>y'});
    check(review.text===' x => y '&&review.project===special,'dictionary-literal');
    const snapshot=await api('snapshot');
    check(Object.hasOwn(snapshot.preferences.dictionaries,special)&&snapshot.preferences.dictionaries.constructor[0].replacement==='other','dictionary-special-roundtrip');
    page='settings';tab='terms';render();
    check($('#dictionary').value===special&&!$('.word-pair b')&&$$('#wordRows .word-item').length===2,'dictionary-untrusted-text');
    $('#wordFilter').value='例';wordFilter($('#wordFilter'));
    check($('#wordRows [data-kind=update]').dataset.word==='1','dictionary-index');
    const previous=state.revision;
    paintWords('constructor');
    check($('#dictionary').value==='constructor'&&state.preferences.dictionary===special&&state.revision===previous,'dictionary-browse');
    await denied('dictionary_sample',{revision:previous-1,project:special,sample:'x=>y'});
    await denied('dictionary_review',{revision:previous,project:special,edit:{kind:'delete'}});
    await denied('dictionary_save',{revision:previous,token:'fake',confirmed:true});
    state=await api('save',{revision:state.revision,preferences:before});
    wordBrowser=null;page=prior;tab='general';render();
}

// Only synthetic messages cross these stubs. No hardware, endpoint, raw
// transcript, reference phrase or result is needed outside this hidden view.
async function checkReadingTrial(check){
    const saved={api,state,device,page,voiceStatus,voicePlanForeground,lastVoiceObservation,pageFlow,readingTrial,cleanupRead};
    const svc={...state.preferences.services.find(s=>s.kind==='asr'),id:'local-test',boundary:'local',
        kind:'asr',name:'本机示例',url:'http://127.0.0.1:18080/v1/audio/transcriptions'};
    const input={type:'voice_start',destination:'19',service:svc.id,revision:state.revision};
    const receipt={job:'sample-job',attempt:1,token:'a'.repeat(32)};
    const row={job:receipt.job,from:'19',order:1,service:svc.name,serviceId:svc.id,kind:'asr',attempt:1,
        adopted:false,moved:false,retaking:false,group:null,realtime:false,readingSource:false,capturing:true};
    let turn=0;
    const snapshot=data=>({type:'voice',observation:String(++turn),destination:{tag:'19'},rows:[],phase:'idle',...data});
    const complete=(i,extra={})=>snapshot({rows:[{...row,readingSource:true,capturing:false,text:examplesToRead[i],...extra}]});
    const sent=[];
    try{
        page='voice';pageFlow=null;voicePlanForeground=()=>true;
        device={matched:true,count:1,bluetooth:true};
        state={...state,private:false,locked:false,monitored:true,capture:true,draft:'原有草稿',
            preferences:{...state.preferences,workflow:'W01',microphone:'remote',selected:{asr:svc.id},
                services:[svc],dictionary:'本机',dictionaries:{'本机':[{source:'不附带'}]}}};
        lastVoiceObservation=0n;voiceStatus=snapshot({});
        render();
        check(examplesToRead.length===20&&new Set(examplesToRead).size===20,'reading-samples');
        for(const reference of examplesToRead){
            const result=readingCompare(reference,' '+reference+'。');
            const head=readingCompare(reference,reference.slice(1)),tail=readingCompare(reference,reference.slice(0,-1));
            const middle=readingCompare(reference,reference.slice(0,2)+'不'+reference.slice(2));
            check(result.whole&&result.first&&result.last&&!head.whole&&!head.first&&head.last&&
                !tail.whole&&tail.first&&!tail.last&&middle.first&&middle.last&&!middle.whole,'reading-edges');
        }
        const first=examplesToRead[0];
        check(!readingCompare(first,'，。')&&!readingCompare(first,'\u200b'+first).first&&
            !readingCompare(first,first+'0').last,'reading-meaningful-marks');
        for(const change of [{kind:'stream'},{url:'https://example.invalid/'},{url:'http://127.0.0.1.example.invalid'},
            {boundary:'lan'},{boundary:'cloud'},{url:'invalid'},{id:'other'}])
            check(!canCompareReading('voice_start',{...svc,...change}),'reading-no-other-route');
        check(!canCompareReading('voice_retry',svc)&&!canCompareReading('voice_retake',svc),'reading-original-only');
        for(const addr of ['[::1]','127.0.0.2','127.255.0.9'])
            check(canCompareReading('voice_start',{...svc,url:'http://'+addr+':18080/v1/asr'}),'reading-loopback');
        for(const url of ['http://127.0.0.1:0','http://127.0.0.1/a?b','http://127.0.0.2.e.invalid','http://[::]'])
            check(!canCompareReading('voice_start',{...svc,url}),'reading-reject-other-address');
        for(const change of [{group:'batch'},{destination:{tag:'19',bound:{}}},{destination:{tag:'19',picker:true}}]){
            voiceStatus=snapshot(change);check(!canCompareReading('voice_start',svc),'reading-no-assignment');
        }
        voiceStatus=snapshot({});
        const invoke=async withSample=>{
            let hand;
            api=async(kind,data)=>{
                sent.push(kind);
                check(!JSON.stringify(data).includes('sample0')&&!examplesToRead.some(v=>JSON.stringify(data).includes(v)),
                    'reading-no-reference-on-bridge');
                if(kind==='voice_offer'){
                    check(matchesTake(data.take,input)&&data.wordToken===null,'reading-original-offer');
                    return {token:receipt.token,take:data.take,wordToken:null,remaining:11000};
                }
                if(kind==='voice_start'){
                    check(data.terms===false&&data.confirmed===true&&data.service===svc.id&&!data.wordReview,
                        'reading-no-terms');
                    return snapshot({job:row.job,phase:'connecting',rows:[row],handoff:receipt});
                }
                if(kind==='voice_handoff')return new Promise(ok=>{hand=ok;});
                throw new CheckFailure('reading-unexpected-action');
            };
            await actions.record();
            const select=$('#readingChoice'),submit=dialogCommit;
            check(select?.value===''&&$('#readingNote').hidden,'reading-optional-by-default');
            if(withSample){
                select.value='sample0';select.dispatchEvent(new Event('change',{bubbles:true}));
                const label=$('#readingPhrase');
                check(label.textContent===first&&!$('#readingNote').hidden,'reading-matches-choice');
                label.textContent='换了样句';
                check(await submit().then(()=>false,()=>true)&&!sent.length,'reading-label-mismatch');
                label.textContent=first;
                $('#sendTerms').checked=true;
                check(await submit().then(()=>false,()=>true)&&!sent.length,'reading-terms-forbidden');
                $('#sendTerms').checked=false;
            }
            await submit();
            check(typeof hand==='function'&&!dom.dialog.open&&$('#readingCheck').hidden===!withSample,'reading-start-accepted');
            voiceEvent(complete(0));
            check(!$('#readingCheck .reading-scores'),'reading-no-early-score');
            hand(null);await Promise.resolve();await Promise.resolve();
        };
        await invoke(true);
        check($$('#readingCheck .same').length===3&&state.draft==='原有草稿'&&
            sent.join(',')==='voice_offer,voice_start,voice_handoff','reading-original-result');
        const firstTrial=readingTrial;
        const arrivals={packets:3,held_us:100000,first_us:0,last_us:179999,max_gap_us:90000};
        const time={audio:45,first:350,pressFrame:124,arrivals};
        const showTimes=(value,extra={})=>{
            voiceEvent(complete(0,{time:value,...extra}));
            return $('#segments .packet-times')?.textContent||'';
        };
        const received=showTimes(time);
        check(received.includes('0.0 毫秒')&&received.includes('松键通知后 79.999 毫秒')&&
            received.includes('90.0 毫秒')&&received.includes('3 包')&&
            $('#segments .time-info summary').textContent.includes('首包等待 0.0 毫秒')&&
            $('#segments .time-info').textContent.includes('124 毫秒')&&
            $('#readingCheck .reading-scores'),'reading-separate-arrival-clocks');
        const panel=$('#segments .time-info');
        panel.open=true;
        check(panel.clientWidth>0&&panel.scrollWidth<=panel.clientWidth+1&&
            panel.querySelectorAll('.packet-times dt').length===6,'reading-timing-layout');
        const single={packets:1,held_us:300000,first_us:145000,last_us:145000,max_gap_us:null};
        const one=showTimes({audio:15,arrivals:single});
        check(one.includes('仅一包')&&one.includes('松键通知前 155.0 毫秒'),'reading-single-packet');
        const full={packets:4333,held_us:64999999,first_us:0,last_us:64999999,max_gap_us:15005};
        check(showTimes({audio:64995,arrivals:full}).includes('4333 包'),'reading-long-take');
        for(const change of [{packets:4},{first_us:-1},{last_us:180000},{max_gap_us:89999},
            {held_us:65000000},{max_gap_us:null},{max_gap_us:'90000'},{unexpected:'hidden'}]){
            check(!showTimes({...time,arrivals:{...arrivals,...change}})&&$('#readingCheck .reading-scores'),
                'reading-invalid-time-keeps-result');
        }
        for(const stale of [{readingSource:false},{attempt:2},{capturing:true},{error:'失败'},{moved:true},
            {adopted:true},{retaking:true},{realtime:true},{group:'batch'},{text:''}]){
            check(!showTimes(time,stale),'reading-no-stale-timing');
        }
        check(!showTimes({audio:45,pressFrame:124})&&$('#segments .time-info').textContent.includes('124 毫秒'),
            'reading-old-receipt-has-no-packet-clock');
        readingTrial=firstTrial;voiceEvent(complete(0));
        pageFlow={view:activeView,rev:state.revision,id:'W02'};paintWorkflow();
        pageFlow=null;paintWorkflow();
        check(!readingTrial&&$('#readingCheck').hidden,'reading-no-workflow-return');
        // A delayed failure from a prior trial cannot clear the new one.
        readingTrial={...firstTrial,accepted:false};const nextTrial=readingTrial;
        finishReading(firstTrial,false);
        check(readingTrial===nextTrial&&!nextTrial.accepted,'reading-old-handoff');
        finishReading(nextTrial,false);finishReading(nextTrial,true);
        check(!readingTrial&&$('#readingCheck').hidden,'reading-failed-handoff');
        readingTrial=firstTrial;
        updateDeviceSnapshot({matched:false,count:2});
        check(!readingTrial&&$('#readingCheck').hidden,'reading-device-change');
        device={matched:true,count:1,bluetooth:true};
        for(const changed of [{job:'later'},{attempt:2},{readingSource:false},{capturing:true},
            {from:'20'},{error:'失败'},{adopted:true},{serviceId:'other'},{moved:true},{retaking:true},{realtime:true}]){
            readingTrial=firstTrial;voiceEvent(complete(0,changed));
            check(!$('#readingCheck .reading-scores'),'reading-reject-changed-result');
        }
        readingTrial=firstTrial;voiceEvent(complete(0,{text:'<b> '+first.slice(2)}));
        check($$('#readingCheck .different').length===2&&!$('#readingCheck').textContent.includes('<b>'),
            'reading-never-embeds-recognizer-text');
        const before=state.preferences.microphone;
        state.preferences.microphone='computer';paintReading();
        check(!readingTrial&&$('#readingCheck').hidden,'reading-no-computer-mic');
        state.preferences.microphone=before;
        readingTrial=firstTrial;voiceEvent(complete(0));voiceEvent(snapshot({}));
        check(!readingTrial&&$('#readingCheck').hidden,'reading-removed');
        clearReading();voiceEvent(complete(0));
        check($('#readingCheck').hidden,'reading-no-return-after-dismiss');
        sent.length=0;
        await invoke(false);
        check(!readingTrial&&$('#readingCheck').hidden&&sent.join(',')==='voice_offer,voice_start,voice_handoff',
            'reading-normal-path');
        // A completed result can arrive after the user presses Cancel.
        // Preserve that row under the original policy but never score it.
        for(const input of ['cancel','discard']){
            const capture=input==='cancel';
            voiceEvent(snapshot({job:capture?row.job:null,phase:capture?'ready':'idle',rows:[{...row,capturing:capture}]}));
            readingTrial=firstTrial;paintReading();
            let resolve;
            api=async kind=>{
                check(kind===(capture?'voice_cancel':'voice_discard'),'reading-only-cancel');
                return new Promise(ok=>{resolve=ok;});
            };
            const stopped=capture?actions.cancelAudio():actions.discardAudio($('#segments [data-action="discardAudio"]'));
            check(!readingTrial&&$('#readingCheck').hidden&&typeof resolve==='function','reading-stop-now');
            voiceEvent(complete(0));resolve(complete(0));await stopped;
            check(!readingTrial&&$('#readingCheck').hidden&&voiceStatus.rows[0].text===first,'reading-no-late-score');
        }
        // Exercise the whole lost-ack handler with a later launch pending.
        let staleFailure,round=0;
        const dropped=[],observed=[];
        api=async(kind,data)=>{
            const current='sample-'+round,start={...receipt,job:current,token:String(round).repeat(32)};
            if(kind==='voice_offer')return {token:start.token,take:data.take,wordToken:null,remaining:11000};
            if(kind==='voice_start')return snapshot({job:current,phase:'ready',rows:[{...row,job:current}],handoff:start});
            if(kind==='voice_handoff')return round===1?new Promise((_,bad)=>{staleFailure=bad;}):null;
            if(kind==='voice_offer_drop'){dropped.push(data.token);throw new BridgeFailure('timeout',7,'old');}
            if(kind==='voice_state'){observed.push(kind);return complete(0,{job:current});}
            throw new CheckFailure('reading-no-other-commands');
        };
        for(round=1;round<=2;round++){
            await actions.record();
            const choice=$('#readingChoice');
            choice.value='sample0';showReadingChoice(choice);
            await dialogCommit();await Promise.resolve();voiceEvent(complete(0,{job:'sample-'+round}));
        }
        round=2;
        check(readingTrial?.accepted&&$$('#readingCheck .same').length===3,'reading-second-ready');
        const prior=dom.notice.textContent;
        staleFailure(new BridgeFailure('timeout',6,'old'));
        for(let i=0;i<7;i++)await Promise.resolve();
        check(dropped.join(',')==='1'.repeat(32)&&observed.length===1&&readingTrial?.job==='sample-2'&&
            $$('#readingCheck .same').length===3&&dom.notice.textContent===prior,'reading-no-wrong-handoff-warning');
    }finally{
        clearReading();dismiss();clearWordConsent();
        ({api,state,device,page,voiceStatus,voicePlanForeground,lastVoiceObservation,pageFlow,readingTrial,cleanupRead}=saved);
        render();
    }
}

function checkVoiceOffers(check){
    const service={id:'asr',name:'example',mapping:{hints:'prompt'}};
    const take={type:'voice_start',service:'asr',tap:true,list:'a',input:'one',inputName:'Desk',revision:3,destination:'1'};
    const c={picks:new Set([3,0]),words:['轻遥','逗,号','保留','A'],project:'project',service};
    const token='e'.repeat(32);
    const proof={token,review:{take,project:'project',indices:[0,3],words:['轻遥','A'],bytes:8,field:'prompt',service}};
    check(matchesHints(c,proof,take)&&!matchesHints(c,proof,{...take,list:'b'})&&
        !matchesHints(c,{...proof,review:{...proof.review,words:['A','轻遥']}},take),'exact-voice-terms');
    for(const word of [' comma','trailing ','line\nbreak','a,b','\u2067','\u200b','\u00ad','\u202d','\u0000']){
        check(!eligibleWord(word),'word-eligibility');
    }
    check(!chosenWords({...c,picks:new Set([1])}).valid&&!chosenWords({...c,picks:new Set()}).valid,'empty-terms-denied');
    const event={job:'one',handoff:{token,job:'one',attempt:1},destination:{tag:'1'},
        computer:{job:'one',name:'Desk',step:'armed'},rows:[{job:'one',attempt:1,serviceId:'asr'}]};
    check(voiceReceipt(take,token,event)&&!voiceReceipt(take,'other',event)&&
        !voiceReceipt({...take,inputName:'other'},token,event),'voice-ack-key');
    check(liveVoiceReceipt(take,event.handoff,{...event,observation:'88'})&&
        !liveVoiceReceipt(take,event.handoff,{...event,job:'other'}),'voice-newest-state');
    const retry={type:'voice_retry',service:'asr',attempt:1,job:'one',destination:'1'};
    check(!voiceReceipt(retry,token,event)&&voiceReceipt(retry,token,{...event,job:null,computer:null,
        rows:[{job:'one',attempt:2,serviceId:'asr'}],handoff:{token,job:'one',attempt:2}}),'voice-retry-attempt');
}

async function checkRestoreBridge(check,denied){
    const before=state.preferences,rev=state.revision;
    for(const cmd of ['backup','rollback','import_preview','import_apply','backup_export','restore_choose']){
        await denied(cmd,{revision:rev,choose:true,confirmed:true});
    }
    await denied('restore_preview',{revision:rev,source:'file',selection:'not-a-choice'});
    const snapshot=()=>api('restore_preview',{revision:state.revision,source:'previous'});
    const select=v=>api('restore_review',{...restoreBase(v),groups:['dictionary']});
    const apply=(v,proof)=>api('restore_apply',{...restoreBase(v),proof,confirmed:true});
    const dropped=await snapshot();
    check(validRestoreSummary(dropped.summary)&&dropped.summary.groups.length===1&&dropped.summary.groups[0].id==='dictionary','backup-scope');
    const detail=await api('restore_page',{...restoreBase(dropped),group:'dictionary',page:0});
    check(detail.token===dropped.token&&detail.data.rows.some(v=>v.key==='__proto__')&&
        !detail.data.rows.map(restoreDiff).join('').includes('<b>例</b>'),'backup-detail-escaped');
    await denied('restore_page',{...restoreBase(dropped),group:'services',page:0});
    await denied('restore_review',{...restoreBase(dropped),groups:['workflow']});
    const first=await select(dropped);
    await api('restore_drop',{token:dropped.token});
    await denied('restore_apply',{...restoreBase(dropped),proof:first,confirmed:true});
    const v=await snapshot(),proof=await select(v);
    state=await apply(v,proof);
    check(state.revision===rev+1&&state.preferences.dictionary==='__proto__'&&Object.hasOwn(state.preferences.dictionaries,'__proto__'),'backup-apply-once');
    await denied('restore_apply',{...restoreBase(v),proof,confirmed:true});
    const undo=await snapshot();
    state=await apply(undo,await select(undo));
    check(state.revision===rev+2&&JSON.stringify(state.preferences)===JSON.stringify(before),'backup-undo');
    render();
}

function checkSwitchChoices(check){
    const w=(n,title)=>({id:n.toString(16).padStart(32,'0'),title,app:'Example',hidden:false,exact:true,minimized:false});
    const items=[w(1,'Café'),w(2,'Cafe\u0301'),w(3,'TEST'),w(4,'ＴＥＳＴ'),w(5,'Work')];
    const source={items,token:'a'.repeat(32),mayInterrupt:false,duplicates:0};
    const list=parseWindows(source);
    check(list.duplicates===4&&list.rows.length===1&&list.rows[0]===items[4],'switch-duplicates');
    for(const invalid of [[items[4],items[4]],[w(6,'')],[{...w(7,'title'),exact:false}],[{...w(8,'ok'),hidden:0}]]){
        let rejected=false;try{parseWindows({...source,items:invalid});}catch{rejected=true;}
        check(rejected,'switch-invalid-row');
    }
    check(distinctWindows(items).length===1,'pointer-same-title');
    const mixed=[w(6,'Café'),w(7,'Café'),w(8,'Cafe\u0301'),w(9,'另外一份')];
    const joined=[{...w(10,'B · C'),app:'A'},{...w(11,'C'),app:'A · B'}];
    check(distinctWindows(mixed).length===1&&distinctWindows(mixed)[0]===mixed[3]&&!distinctWindows(joined).length,'mixed-return-title');
    check(shareLabel('Ａ（1）',60)===shareLabel('a(1)',60)&&!shareLabel('\u3164',60)&&
        !shareLabel('汉'.repeat(21),60)&&shareLabel('汉'.repeat(21),72),'window-alias');
    for(const mark of ['\u{1d173}','\u{1bca0}','\u0600','\u00ad']){
        check(!distinctWindows([w(1,'Plan'),w(2,'P'+mark+'lan'),w(3,'X'+mark)]).length,'switch-ignorable');
    }
    const slot=document.createElement('div');
    slot.hidden=true;document.body.append(slot);
    try{
        for(const attr of ['id','pos','index','key']){
            const rows=[w(1,'甲'),w(2,'乙')],byIndex=attr==='pos'||attr==='index';
            const buttons=rows.map((t,i)=>{
                const b=document.createElement('button');b.dataset[attr]=byIndex?i:t.id;b.textContent=t.title;slot.append(b);return b;
            });
            bindWindowRows(buttons,rows,attr,byIndex);
            const [a,b]=buttons;
            check(shownWindow(a,rows)===rows[0]&&shownWindow(b,rows)===rows[1],'window-bind');
            a.dataset[attr]=b.dataset[attr];check(!shownWindow(a,rows),'window-retarget');
            b.textContent='甲';check(!shownWindow(b,rows),'window-relabel');
            b.textContent='乙';rows[1].title='新乙';check(!shownWindow(b,rows),'window-change');
        }
        slot.innerHTML=select('testOption',{one:'甲',two:'乙'},'one');
        const field=slot.querySelector('select'),labels={one:'甲',two:'乙'};
        check(matchesWindowOption(field,labels),'window-option');
        field.selectedOptions[0].label='乙';check(!matchesWindowOption(field,labels),'window-option-caption');
        slot.innerHTML=[0,1].map(i=>'<div class="roster-option"><label><input type="checkbox" data-share-row="'+i+'"><span>'+i+'</span></label>'+
            '<div class="cols"><input id="rosterLabel'+i+'" value="X"><input id="rosterProject'+i+'"></div></div>').join('');
        const tasks=[{key:'a'},{key:'b'}],read=rosterInputs(slot,tasks);
        const change=slot.querySelector('[data-share-row]');
        change.checked=true;check(read()[0].key==='a','offer-original-row');
        change.dataset.shareRow='1';
        let denied=false;try{read();}catch{denied=true;}
        check(denied,'offer-retarget');
    }finally{slot.remove();}
    check(windowCaption({...items[4],minimized:true}).includes('最小化'),'switch-minimized');
}

async function checkHistoryBridge(check,denied){
    const start=state.preferences,prior=page;
    const base=()=>({revision:state.revision,edit:state.edit});
    await denied('history_open',base());
    for(const type of ['history','restore_history','clear_history','remember'])await denied(type,{...base(),id:1});
    state=await api('save',{revision:state.revision,preferences:{...start,history_minutes:5}});
    const chosen='选区 🪶 <i>例</i>';
    const input='前 '+chosen+' 后';
    await api('draft',{...base(),before:state.draft,text:input});
    state=await api('snapshot');page='voice';render();
    $('#editor').setSelectionRange(2,2+chosen.length);
    const span=editorSpan();
    const save=await api('history_save_review',{...base(),span});
    check(historyCheck({span,token:save.token},'save',save.proof)&&save.proof.data.text===chosen,'history-reviewed-selection');
    const accept=review=>({...base(),confirmed:true,proof:review.proof,token:review.token});
    const request=accept(save);
    check((await api('history_apply',request)).operation==='save','history-saved');
    await denied('history_apply',request);
    let menu=await api('history_open',base());
    const from=menu=>({...base(),token:menu.token});
    check(historyListValid(menu.list,'',0)&&menu.list.total===1,'history-bounded');
    const button=menu.list.items[0];
    const item=await api('history_detail',{...from(menu),id:button.id});
    const record=item.record;
    check(historyRecordMatches(button,record)&&record.text===chosen&&!historyRecord(record).includes('<i>例</i>'),'history-body');
    const focus={...from(menu),id:button.id,record};
    const proof=await api('history_review',{...focus,operation:'copy'});
    await denied('history_apply',accept(proof));
    menu=await api('history_open',base());
    const id=menu.list.items[0].id;
    const selected=(await api('history_detail',{...from(menu),id})).record;
    const reviewed=await api('history_review',{...from(menu),operation:'append',id,record:selected});
    const append=accept(reviewed);
    const changed=await api('history_apply',append);
    check(changed.draft===input+'\n'+chosen&&changed.undo,'history-append');
    await denied('history_apply',append);
    state=await api('undo_draft',draftEnvelope({edit:changed.edit,before:changed.draft}));
    check(state.draft===input,'history-undo');
    const fresh=await api('history_open',base());
    const erase=await api('history_review',{...from(fresh),operation:'clear',count:1});
    check((await api('history_apply',accept(erase))).operation==='clear','history-clear');
    const empty=await api('history_open',base());
    check(empty.list.total===0,'history-confirmed-empty');
    await api('history_drop',{token:empty.token});
    await api('draft',{...base(),before:state.draft,text:''});
    state=await api('save',{revision:state.revision,preferences:start});
    page=prior;rememberedRange=null;badSelection=null;render();
}

async function checkPromptBridge(check,denied){
    const old=page;page='voice';render();
    const base=()=>({revision:state.revision,edit:state.edit});
    const before=state.preferences,original=before.prompts.length;
    const item={name:'验证 <b>标题</b>',text:'请检查 {{selection}} / {{project}}'};
    const change={kind:'create',item};
    const save=async change=>{
        const p=await api('prompt_preview',{...base(),kind:'library',change});
        const request={...base(),confirmed:true,review:p.review,token:p.token};
        const after=await api('prompt_save',request);
        check(matchesLibraryResult(state.preferences,after.preferences,change)&&after.promptReceipt===p.token,'template-store');
        await denied('prompt_save',request);
        return after;
    };
    await denied('expand',{index:0,variables:{}});
    await denied('save',{revision:state.revision,preferences:{...before,prompts:[]}});
    const sample=await api('prompt_sample',{...base(),source:item.text});
    check(templateExample(sample,item.text).includes('示例项目'),'template-sample');
    check(!templateLabel(item,0).includes('<b>标题</b>')&&!templateFields('{{unknown}}'),'template-escape');
    const many='{{text}}'.repeat(1024);
    const compact=await api('prompt_sample',{...base(),source:many});
    check(compact.short&&templateExample(compact,many).includes('简短'),'template-dense');
    state=await save(change);
    const input='👋 编译 编译';
    await api('draft',{...base(),before:state.draft,text:input});
    state=await api('snapshot');render();
    const editor=$('#editor');editor.setSelectionRange(6,8);
    const span=editorSpan();
    const vars={project:{from:'manual',value:'{{text}}'},selection:{from:'selection',value:span.text}};
    const args={...base(),kind:'draft',index:original,original:item,variables:vars,mode:'replace',span};
    const preview=await api('prompt_preview',args);
    check(checkDraftProof({index:original,item,fields:templateFields(item.text)},args,preview.review),'template-source');
    editor.setSelectionRange(3,5);
    await denied('prompt_apply',{...base(),review:preview.review,token:preview.token,confirmed:true,span:editorSpan()});
    editor.setSelectionRange(6,8);
    const second=await api('prompt_preview',args);
    const req={...base(),review:second.review,token:second.token,confirmed:true,span};
    const result=await api('prompt_apply',req);
    check(matchesPromptDraft(input,args,second,result)&&result.text==='👋 编译 请检查 编译 / {{text}}','template-replacement');
    await denied('prompt_apply',req);
    state=await api('undo_draft',draftEnvelope({edit:result.edit,before:result.text}));
    check(state.draft===input&&state.restoredSelection.start===6,'template-replacement-undo');
    state=await save({kind:'remove',index:original,original:item});
    await api('draft',{...base(),before:input,text:''});
    state=await api('snapshot');
    check(objectSame(state.preferences,before)&&!state.draft,'template-reset');
    page=old;rememberedRange=null;badSelection=null;render();
}

// Synthetic workspace. Exercise the native startup marker and deliberately
// release earlier settings replies after the renderer has moved on.
async function checkPreferenceReplies(check,denied){
    const old=state,read={revision:state.revision,editorView:state.editorView};
    const toLight={...read,before:false,enabled:true,confirmed:true};
    for(const [light,single,label,detail] of [
        [false,false,'普通常驻','3 秒'],[true,false,'轻量常驻','立即释放'],
        [false,true,'单进程运行','完全退出后']
    ]){
        state={...old,single,light,nextLight:light};
        const displayed=residentSetting();
        check(displayed.includes(label)&&displayed.includes(detail)&&
            (single||displayed.includes('草稿')),'resident-description');
    }
    state=old;
    for(const change of [{confirmed:false},{editorView:'0'},{revision:read.revision+1},{before:true},{enabled:false}]){
        await denied('resident_save',{...toLight,...change});
    }
    const reply=await api('resident_save',toLight);
    check(reply.nextLight===true&&Object.keys(reply).sort().join(',')==='editorView,nextLight,revision','next-resident');
    await denied('resident_save',toLight);
    await denied('resident_status',{...read,editorView:'0'});
    const observed=await api('resident_status',read);
    check(observed.nextLight&&Object.keys(observed).length===3,'read-resident');
    const back=await api('resident_save',{...toLight,before:true,enabled:false});
    check(!back.nextLight&&!(await api('resident_status',read)).nextLight,'restore-resident');
    page='settings';tab='general';render();
    const c=prefStamp(),theme=$('#theme'),mic=$('#mic');
    theme.value='dark';mic.value='computer';
    check(residenceReceipt(c,reply),'resident-current');
    showResidence(c,true);
    check(theme===$('#theme')&&mic===$('#mic')&&theme.value==='dark'&&mic.value==='computer'&&
        $('[data-action=residence]').textContent.includes('普通模式'),'resident-keep-form');
    showResidence(c,false);
    const next={...old,draft:'较早的内容',revision:c.revision+1};
    for(const change of [{private:true},{locked:true},{editorView:'0'},{revision:next.revision},{enforced:true}]){
        state={...old,...change,draft:''};
        check(!residenceReceipt(c,reply)&&!applyPreferenceReceipt(c,next,false,old.preferences)&&!state.draft,'settings-stale');
    }
    state={...old,draft:'稍后的输入',edit:String(BigInt(c.edit)+1n),undo:true};
    check(applyPreferenceReceipt(c,next,false,old.preferences)&&state.draft==='稍后的输入'&&state.undo&&state.edit!==c.edit,'settings-new-edit');
    state=old;
    const fields=settingsEdits(state.preferences);
    render();restoreSettingsEdits(fields);
    check($('#theme').value==='dark'&&$('#mic').value==='computer','settings-general-form');
    tab='service';render();
    $('#customPrompt').value='尚未保存的提示';
    const writing=settingsEdits(state.preferences);
    render();restoreSettingsEdits(writing);
    check($('#customPrompt').value==='尚未保存的提示','settings-service-form');
    state={...old,private:true};
    render();restoreSettingsEdits(writing);
    check($('#customPrompt')?.value!=='尚未保存的提示','settings-protected-form');
    state=old;render();
    await checkSaveReconciliation(check);
}

// Exercise the page's real save/receipt logic. Mock only transport and
// deliberate focus/response races. No additional write reaches the host.
async function checkSaveReconciliation(check){
    const saved={state,page,tab,activeView,contextVersion,api,native,seq,chosen,keyScope,lastBindings,bindingContext};
    const original=state.preferences,theme=original.theme==='dark'?'light':'dark';
    const desired={...original,theme};
    const makeReply=preferences=>({...saved.state,undo:false,revision:saved.state.revision+1,preferences});
    const stream={id:'s',kind:'stream'},a={id:'a',kind:'llm'},b={id:'b',kind:'asr'};
    const special={services:[stream,a,b],dictionaries:{['__proto__']:[{source:'x',replacement:'y'}],constructor:[]}};
    const ordered={dictionaries:{constructor:[],['__proto__']:[{replacement:'y',source:'x'}]},services:[a,b,stream]};
    check(matchesPreferences(special,ordered)&&!matchesPreferences(special,{...ordered,services:[b,a,stream]})&&
        !matchesPreferences(special,{...ordered,dictionaries:{constructor:[]}})&&
        !matchesPreferences(special,{...ordered,extra:false})&&!matchesPreferences(desired,{...desired,scale:String(desired.scale)})&&
        !matchesPreferences(desired,{...desired,private_apps:['changed']}),'settings-wire-comparison');
    const begin=()=>{
        state={...saved.state,draft:'稍后输入',undo:true};
        page='settings';tab='general';render();
        $('#theme').value=theme;
    };
    try{
        for(const kind of ['mismatch','lost-other','lost-same','lost-undo','refused','discarded','direct']){
            begin();
            const sent={...desired};
            let writes=0,reads=0;
            const reply=makeReply({...desired});
            const wrong=makeReply({...desired,theme:original.theme});
            api=async(method,payload)=>{
                if(method==='voice_state')return null;
                check(method==='save'&&payload.preferences!==sent,'settings-one-submit');
                writes++;
                if(kind==='discarded'){state.revision++;return reply;}
                if(kind==='mismatch')return wrong;
                if(kind==='direct')return reply;
                sent.theme=original.theme;
                throw new BridgeFailure(kind==='refused'?'refused':'timeout',18,'synthetic');
            };
            native=async method=>{
                check(method==='snapshot','settings-read-only');
                reads++;
                return {data:['lost-other','mismatch'].includes(kind)?wrong:
                    kind==='lost-undo'?{...reply,undo:true}:reply};
            };
            const confirmed=await save(sent);
            const applies=['direct','lost-same','lost-undo'].includes(kind);
            check((confirmed===true)===(kind==='direct')&&writes===1&&
                reads===(['direct','discarded'].includes(kind)?0:1)&&!savingPrefs,'settings-ack-owner');
            check(state.draft==='稍后输入'&&state.undo===(!applies||kind==='lost-undo')&&
                state.preferences.theme===(applies?theme:original.theme),'settings-no-stale-apply');
        }
        for(const route of ['new-view','new-controls','edited-again','blur-after-confirm']){
            begin();
            const changed=String(original.scale===125?150:125);
            api=async method=>{
                if(method==='voice_state'){
                    if(route==='blur-after-confirm')contextVersion++;
                    return null;
                }
                check(method==='save','settings-only-save');
                if(route!=='edited-again'){
                    if(route==='new-view')activeView++;
                    tab='privacy';render();tab='general';render();
                }else $('#theme').value=original.theme;
                $('#scale').value=changed;
                return makeReply(desired);
            };
            await save(desired);
            check($('#theme').value===(route==='edited-again'?original.theme:theme)&&
                $('#scale').value===changed,'settings-preserve-only-new-edits');
        }
        begin();
        const stamp=prefStamp(),cleared=String(BigInt(stamp.edit)+2n);
        const rejected={...makeReply(original),edit:cleared,wipe:cleared,draft:''};
        check(!applyPreferenceReceipt(stamp,rejected,true,desired)&&state.draft==='稍后输入'&&state.undo,
            'settings-no-unrelated-wipe');
        page='remote';chosen='ok';keyScope='global';render();
        const marker=lastBindings={scope:'unrelated',revision:-1};
        const bindings={...state.preferences.bindings,'global:ok:tap':state.preferences.bindings['global:ok:tap']==='home'?'lock':'home'};
        bindingContext=()=>()=>true;
        api=async method=>{
            check(method==='save','settings-binding-submit');
            // An intervening refresh has already moved to the same revision.
            state.revision++;
            state.preferences={...original,bindings};
            return makeReply(state.preferences);
        };
        const previous=$('#hold');
        previous.value='753';
        await saveKeys('global',bindings);
        check(lastBindings===marker&&!savingKeyForm&&previous.isConnected&&!previous.disabled&&
            !savingPrefs&&seq===saved.seq,'settings-no-inferred-undo');
        // Leaving a protected application may keep the WebView alive.
        // Never copy transient fields from its old page into the normal one.
        state={...saved.state,private:true,enforced:true,draft:''};
        page='settings';tab='privacy';render();
        api=async(method,payload)=>{
            check(method==='save'&&payload.clear_session,'settings-protected-save');
            tab='service';render();
            $('#customPrompt').value='私密页临时输入';
            const wiped=String(BigInt(state.edit)+2n);
            return {...makeReply(desired),private:false,enforced:false,draft:'',edit:wiped,wipe:wiped};
        };
        await save(desired,true);
        check(!state.private&&!state.enforced&&!savingPrefs&&seq===saved.seq&&
            $('#customPrompt').value===desired.custom_prompt,'settings-no-private-field-transfer');
    }finally{
        api=saved.api;native=saved.native;bindingContext=saved.bindingContext;
        state=saved.state;page=saved.page;tab=saved.tab;activeView=saved.activeView;contextVersion=saved.contextVersion;
        chosen=saved.chosen;keyScope=saved.keyScope;lastBindings=saved.lastBindings;
        appearance();render();
    }
}

// Invalidating an identical edit and reading a result both use the real
// local host. No remote, service or clipboard participates in this check.
async function checkClearBridge(check,denied){
    const type=async text=>{
        await api('draft',{text,edit:state.edit,before:state.draft});
        state=await api('snapshot');
    };
    await type('旧稿 🪶');
    const stale=draftEnvelope({});
    await type('新内容');await type('旧稿 🪶');
    await denied('clear_draft',stale);
    const r=draftEnvelope({}),q=draftQuery('clear_draft',r);
    const result=await api('clear_draft',r);
    const t={query:q,...reviewedEdit('clear_draft',r)};
    // The host has already cleared the text. The view still has the
    // preceding snapshot until it has received or checked the result.
    reconciliation=t;
    check(!home().includes(state.draft)&&home().includes('清空结果待核对'),'clear-hidden-at-home');
    const mark=seq;
    let stopped=false;
    try{await prepareTask(null,'queue',{},{});}catch{stopped=true;}
    check(stopped&&seq===mark,'clear-does-not-open-agent-queue');
    reconciliation=null;
    check(reviewedResult(t,result)&&result.draft===''&&!result.undo,'clear-once');
    check(!reviewedResult(t,{...result,undo:true})&&!reviewedResult(t,{...result,draft:'另一份'}),'clear-proof-shape');
    await denied('clear_draft',r);
    const read=await api('draft_check',q);
    check(reviewedResult(t,read)&&read.edit===result.edit,'clear-query');
    check(!(await api('draft_check',{...q,operation:'voice_group_adopt'})).draftReceipt,'clear-wrong-operation');
    state=await api('snapshot');
    await denied('clear_draft',draftEnvelope({}));
    state=await api('private',{enabled:true});
    await type('本次临时文字');
    const p=prefStamp();
    const first=beginPrivateEdit(p.user,p.life,p.editorView);
    check(!prefDraftCurrent(p)&&!privateCheckNotice()&&!('draft' in first),'private-typing-blocks-clear');
    first.sending=false;
    check(privateCheckNotice()&&draftNotice().includes('重新核对'),'private-read-again');
    const later=beginPrivateEdit(p.user+1,p.life,p.editorView);
    check(privateDraftCheck===later&&privateDraftCheck!==first&&!privateCheckNotice(),'private-newer-input');
    privateDraftCheck=null;
    check(prefDraftCurrent(p),'private-current-after-input');
    const wipe={editorView:state.editorView,revision:state.revision,edit:state.edit,wipe:state.wipe,confirmed:true};
    await denied('private_erase',{...wipe,edit:'0'});
    const empty=await api('private_erase',wipe);
    check(empty.wipe===empty.edit&&empty.type==='draftWiped'&&!('draft' in empty),'clear-private-no-body');
    await denied('private_erase',wipe);
    state=await api('private',{enabled:false});
    check(!state.private&&!state.draft,'clear-private-reset');
    render();
}

function checkHandset(check,root,action){
    const pad=root.querySelector('.handset'),frame=pad.getBoundingClientRect();
    check(pad.querySelectorAll('button').length===13&&frame.width>0&&
        Math.abs(frame.height/frame.width-4.1)<.08,'handset-outline');
    // Approximate centres, read independently of the button layout. Test
    // screen positions separately from any HID or gesture observations.
    const keys={power:[.23,.06],voice:[.77,.06],up:[.50,.14],down:[.50,.27],left:[.23,.206],right:[.77,.206],
        ok:[.50,.206],back:[.28,.36],home:[.28,.45],menu:[.28,.55],volumeUp:[.72,.36],volumeDown:[.72,.45],tv:[.72,.55]};
    for(const [id,[x,y]] of Object.entries(keys)){
        const b=pad.querySelector('[data-key="'+id+'"]'),r=b.getBoundingClientRect();
        const dx=(r.left+r.width/2-frame.left)/frame.width-x,dy=(r.top+r.height/2-frame.top)/frame.height-y;
        check(Math.abs(dx)<.025&&Math.abs(dy)<.012&&Math.min(r.width,r.height)>=24&&
            b.dataset.action===action&&b.getAttribute('aria-label')===positionNames[id],'handset-key-'+id);
    }
    const centre=pad.querySelector('.ring [data-key=ok]');
    const rim=(pad.querySelector('.ring').getBoundingClientRect().width-centre.getBoundingClientRect().width)/2;
    check(rim>=(matchMedia('(any-pointer:coarse)').matches?24:20),'handset-ring-size');
    check(centre.textContent===''&&
        pad.querySelectorAll('.ring button').length===5&&pad.querySelectorAll('.rocker button').length===2&&
        !pad.querySelector('.signal')&&!pad.querySelector('img'),'handset-controls');
}

// Replay the real pending-start and discard UI without native input or
// quit IPC. Each scenario has an isolated view and a synthetic outcome.
async function checkPracticeRecovery(check){
    const saved=device,blocked=releaseBlocked;
    check(!blocked,'practice-boot-available');
    const start=()=>{
        device={...saved,matched:true,read:true};
        practice();
        const run=checkRun;
        run.window.up={press:1,pairs:1,held:false};
        const button=$('#practiceAction');
        button.focus();
        check(document.activeElement===button&&!button.hidden&&!button.disabled&&$('#practiceQuit').hidden,
            'practice-start-focus');
        run.waiting={kind:'start',run:++checkSerial,generation:inventoryVersion,since:performance.now()};
        refreshPractice();
        check(button.disabled&&document.activeElement===$('#practice'),'practice-busy-focus');
        return run;
    };
    const pending=start();
    const original=pending.waiting.run;
    let calls=0;
    await endFailedPractice(pending,pending.waiting,async(type,request)=>{
        calls++;
        check(type==='practice_stop'&&request.discard&&request.run===original,'practice-same-discard');
        return {uncertain:false};
    });
    check(calls===1&&!releaseBlocked&&!pending.waiting&&!pending.hid&&pending.window.up.pairs===1&&
        !$('#practiceAction').disabled&&$('#practiceQuit').hidden,'practice-clean-refusal');
    closePractice();dismiss();
    for(const [reply,why] of [[{uncertain:true},'系统未确认释放'],[{},'回执不完整'],[null,'超时']]){
        const run=start();
        let finish,expire,timeout;
        const stopping=endFailedPractice(run,run.waiting,()=>new Promise(resolve=>{finish=resolve;}),
            (callback,ms)=>{expire=callback;timeout=ms;});
        check(timeout===3500&&run.waiting.kind==='discard','practice-discard-wait');
        if(!reply)expire();
        finish(reply||{uncertain:false});
        await stopping;
        const exit=$('#practiceQuit');
        check(releaseBlocked&&run.hid.uncertain&&!run.hid.rows&&!run.waiting&&
            $('#practiceAction').hidden&&$('#practiceReport').hidden&&!exit.hidden&&!exit.disabled&&
            $('#keyOverview').textContent.includes(why)&&document.activeElement===$('#practice'),
            'practice-blocked-exit');
        for(const code of ['ArrowUp','Enter']){
            for(const name of ['keydown','keyup']){
                const e=new KeyboardEvent(name,{key:code,code,bubbles:true,cancelable:true});
                $('#practice').dispatchEvent(e);
                check(e.defaultPrevented&&!pressed&&document.activeElement===$('#practice'),'practice-blocked-pad');
            }
        }
        await actions.observeKeys();
        check(!run.waiting&&releaseBlocked,'practice-no-restart');
        actions.quitPractice(exit);
        check(!checkRun&&dom.dialog.open&&$('#dialogTitle').textContent==='退出轻遥'&&
            document.activeElement?.dataset.action==='dismiss'&&releaseBlocked,'practice-quit-confirm-only');
        dismiss();practice();
        const reopened=checkRun;
        const quit=$('#practiceQuit');
        quit.focus();
        check(releaseBlocked&&!reopened.hid&&document.activeElement===quit,'practice-block-survives-reopen');
        for(const down of [true,false]){
            const key=new KeyboardEvent(down?'keydown':'keyup',{key:'Enter',code:'Enter',cancelable:true});
            check(!observePractice(key,down)&&!key.defaultPrevented&&!reopened.window.ok,'practice-exit-by-tab');
        }
        check(!reopened.navigation.size,'practice-exit-release');
        closePractice();dismiss();releaseBlocked=blocked;
    }
    device=saved;
}
function checkSoundRecovery(check){
    const saved={device,page,fromPad,soundStopUnknown,locked:state.locked,private:state.private};
    page='remote';device={changed:true};
    check(hardwareBadge().includes('data-action="checkInventory"')&&hardwareBadge().includes('需要复查'),
        'meter-manual-recheck');
    const stop={phase:'stopped',stop:'retired'};
    for(const checkpoint of ['group','access','open','profile','channels','control','format','audio','wait','stream']){
        check(soundInterruption({...stop,checkpoint},'connecting').includes('中断时'),'meter-stage');
        check(soundInterruption({...stop,checkpoint,stop:'unknown'}).includes('急停')&&
            soundInterruption({...stop,checkpoint,stop:'requested'}).includes('收尾'),'meter-release-first');
    }
    const failures={formatWrite:'已发出',formatTimeout:'时限内',formatEarly:'太早',formatShort:'不完整',
        formatVersion:'协议版本',formatZero:'编码标记为 0',formatCodec:'声音编码',formatMode:'按住说话',formatSize:'包长度',
        formatConflict:'互相矛盾'};
    for(const [checkpoint,expected] of Object.entries(failures)){
        const input={...stop,checkpoint};
        const note=soundInterruption(input,'connecting');
        check(note.includes(expected)&&note.includes('本轮未进入就绪状态')&&
            !note.includes(checkpoint),'meter-format-detail');
        for(const phase of ['preview','ready','measuring']){
            check(soundInterruption(input,phase)===soundInterruption(stop,phase),'meter-no-late-format');
        }
        check(soundInterruption({...input,stop:'unknown'},'connecting').includes('急停')&&
            soundInterruption({...input,stop:'requested'},'connecting').includes('收尾')&&
            !soundInterruption({...input,phase:'complete'},'connecting').includes(expected),'meter-format-release-first');
    }
    for(const checkpoint of ['toString','<private>',{body:'private'},null]){
        check(soundInterruption({...stop,checkpoint},'connecting')===soundInterruption(stop,'connecting'),'meter-fixed-stage');
    }
    const before=seq,actualFront=soundForeground,actualDrop=dropSound;
    const version=inventoryVersion,monitored=state.monitored;
    // The invisible test cannot receive real focus. Simulate that boundary
    // and observe each cancellation instead of starting any native job.
    let front=true;
    const drops=[];
    soundForeground=()=>front;
    dropSound=(c,token=c.token)=>drops.push(token);
    state.monitored=true;
    const change=()=>inventoryChanged({generation:String(inventoryVersion+1n),watching:true});
    const edge=name=>{
        const e=new KeyboardEvent(name,{code:'F5',key:'F5',bubbles:true,cancelable:true});
        const panel=$('#soundPanel');
        panel.dispatchEvent(e);
        check(e.defaultPrevented&&document.activeElement===panel&&dom.dialog.open,'meter-f5-focus');
    };
    const reading={packets:2,samples:480,first_us:150000,last_us:165000,max_gap_us:15000,
        held_us:180000,peak:70,clipped:0,released:true};
    try{
        for(const masked of ['locked','private']){
            soundStopUnknown=false;
            state[masked]=true;render();
            window.moteReceive({type:'soundStopUnknown',job:'private-marker',reading:'private-marker'});
            check(!$('#soundStopWarning')&&soundWarningBanner()==='','meter-warning-masked');
            state[masked]=false;render();
            check($$('#soundStopWarning').length===1,'meter-warning-before-repeat');
            window.moteReceive({type:'soundStopUnknown'});
            check($$('#soundStopWarning').length===1&&$('#soundStopWarning').textContent.includes('退出轻遥')&&
                !$('#soundStopWarning').textContent.includes('private-marker')&&seq===before,'meter-warning-restored');
            state[masked]=true;render();
            check(!$('#soundStopWarning'),'meter-warning-cleared');
            state[masked]=false;
        }
        // Simulate an unmasked snapshot on the same WebView. This path
        // has no mount event, and no native IPC is posted by the fixture.
        soundStopUnknown=false;state.locked=true;render();
        const response={seq:-1,soundStopUnknown:true,data:{locked:false,private:false}};
        window.moteReceive(response);
        check(!soundStopUnknown&&!calls.has(-1),'meter-unregistered-snapshot');
        const resolved=[];
        calls.set(-1,{resolve:r=>resolved.push(r.data),timeout:undefined});
        try{window.moteReceive(response);}finally{calls.delete(-1);}
        check(!$('#soundStopWarning')&&resolved.length===1,'meter-reply-while-masked');
        state.locked=false;render();
        check($$('#soundStopWarning').length===1&&seq===before,'meter-warning-after-unlock');
        soundStopUnknown=false;render();
        window.moteReceive(response);
        check(!soundStopUnknown&&!$('#soundStopWarning'),'meter-consumed-snapshot');
        soundDialog('<p>正在核对收尾</p>');
        window.moteReceive({type:'soundStopUnknown'});
        dismiss();
        check(!dom.dialog.open&&$('#soundStopWarning')&&seq===before,'meter-warning-after-prepare');
        soundStopUnknown=false;
        // Exercise the actual dialog and permit checks using a synthetic
        // pre-press failure. The stale success cannot become a reading.
        const failed=soundPanel={turn:++soundSerial,ctx:contextVersion,page,view:activeView,editorView:state.editorView,
            revision:state.revision,generation:inventoryVersion,sequence:1,confirmed:true,closed:false,
            permission:false,token:'format-trial',phase:'connecting'};
        showSoundProgress(failed,'检查中');soundDeadline(failed,40000);
        const reply={type:'soundcheck',phase:'stopped',sequence:2,stop:'retired',permission:false,
            token:failed.token,checkpoint:'formatTimeout'};
        soundEvent({...reply,token:'previous'});
        check(!failed.closed&&$('#soundLevel'),'meter-format-other-trial');
        soundEvent(reply);
        soundEvent({...reply,sequence:3,phase:'complete',reading});
        check(failed.closed&&$('#soundPanel').textContent.includes('时限内没有等到格式回复')&&
            !$('#soundLevel')&&!$('#soundPanel .sound-numbers')&&!dom.dialog.querySelector('[data-action=accept]')&&
            drops.length===1&&seq===before,'meter-no-retry-after-format');
        dismiss();
        for(const [permission,remotePermission,confirmed,stop,expected] of [
            [true,true,true,'unknown','急停'],[true,true,true,'requested','仍在收尾'],
            [true,true,true,'retired','蓝牙授权'],[false,true,true,'retired','本轮信息未确认'],
            [false,false,false,'retired','本轮信息未确认']
        ]){
            const c=soundPanel={...failed,turn:++soundSerial,token:'format-'+soundSerial,
                permission,confirmed,sequence:1,phase:'connecting',closed:false};
            showSoundProgress(c,'核对中');soundDeadline(c,40000);
            soundEvent({...reply,token:c.token,permission:remotePermission,stop});
            check(c.closed&&$('#soundPanel').textContent.includes(expected)&&
                !$('#soundPanel').textContent.includes('格式回复')&&!$('#soundLevel')&&seq===before,
                'meter-no-cross-permission-detail');
            dismiss();
        }
        soundStopUnknown=false;
        for(const route of ['home','remote']){
            page=route;render();
            for(const phase of ['preview','connecting','ready','measuring','complete']){
                const token='meter-'+String(++soundSerial).padStart(32,'0');
                const c=soundPanel={turn:soundSerial,ctx:contextVersion,page,view:activeView,editorView:state.editorView,
                    revision:state.revision,generation:inventoryVersion,sequence:0,confirmed:false,closed:false,
                    permission:false,token};
                const emit=(phase,extra={})=>soundEvent({type:'soundcheck',token,sequence:c.sequence+1,
                    phase,permission:false,level:0,...extra});
                const initial=drops.length;
                if(phase==='ready'){
                    c.token=null;
                    soundDialog('<p>正在检查本机条件</p>');
                    edge('keydown');
                    check(c.earlyPress&&!c.confirmed,'meter-early-before-preview');
                    c.token=token;
                }
                showSoundPreview(c);soundDeadline(c,30000);
                check($('#soundPanel')===document.activeElement&&$('#soundPanel').textContent.includes('尚未收音')&&
                    dom.dialog.querySelector('[data-action=accept]').textContent==='准备试音','meter-inert-focus');
                if(phase!=='ready')edge('keydown');
                check(!$('#earlyVoice').hidden&&!c.confirmed,'meter-not-ready-hint');
                if(phase!=='ready')edge('keyup');
                if(phase!=='preview'){
                    c.confirmed=true;c.phase='connecting';
                    showSoundProgress(c,'核对中');emit('connecting');
                    check($('#soundLevel')&&$('#soundPanel')===document.activeElement,'meter-inert-connecting');
                    if(phase!=='ready')edge('keydown');
                    if(phase!=='connecting'){
                        emit('ready');
                        check($('#soundPhase').textContent.includes('先松开'),'meter-release-before-ready');
                    }
                    edge('keyup');
                    if(phase!=='connecting')check($('#soundPhase').textContent==='现在可以按住语音键','meter-now-ready');
                    if(phase==='measuring'||phase==='complete'){
                        emit('measuring',{level:55});
                        check($('#soundLevel').value===55,'meter-active');
                    }
                }
                if(phase==='complete'){
                    emit('complete',{reading});render();
                    check(c.closed&&$('#soundPanel .sound-numbers')&&!soundHere(c)&&
                        $$('#soundPanel .sound-numbers dd').length===8&&
                        $('#soundPanel').textContent.includes('松键通知前 15.0 毫秒')&&
                        $('#soundPanel').textContent.includes('最长收包间隔'),'meter-redraw-reading');
                    change();
                    check(!soundPanel&&!dom.dialog.open&&drops.length===initial,'meter-changed-reading-cleared');
                    continue;
                }
                change();
                const note=$('#soundPanel'),until=c.until;
                check(c.closed&&note&&note===document.activeElement&&note.textContent.includes('设备列表发生了变化')&&
                    !dom.dialog.querySelector('[data-action=accept]')&&!$('#soundLevel')&&!dialogCommit,'meter-change-stops');
                render();change();
                soundStopped(c,'stale');emit('ready');emit('complete',{reading});
                check(note===$('#soundPanel')&&c.until===until&&!soundHere(c)&&!note.textContent.includes('stale')&&
                    !$('#soundPanel .sound-numbers')&&drops.length===initial+1&&drops.at(-1)===token,'meter-no-late-resume');
                if(phase==='ready'){front=false;render();front=true;}
                else if(phase==='measuring'){state.private=true;render();state.private=false;}
                else dismiss();
                check(!soundPanel&&!dom.dialog.open&&seq===before&&drops.length===initial+1,'meter-no-implicit-action');
            }
        }
    }finally{
        if(soundPanel)closeSound();
        if(dom.dialog.open)dismiss();
        soundStopUnknown=saved.soundStopUnknown;state.locked=saved.locked;state.private=saved.private;
        state.monitored=monitored;soundForeground=actualFront;dropSound=actualDrop;
        device=saved.device;page=saved.page;fromPad=saved.fromPad;inventoryVersion=version;
        render();
    }
}
function checkPracticeDisplay(check){
    const five=['up','down','left','right','ok'];
    // Independent subsets in the two columns. Repeat counts, other positions
    // and presses without a release are not completed positions.
    const row=(key,i,bits)=>({key,pairs:bits&(1<<i)?3:0,repeats:4,press:7,held:true});
    for(let windowBits=0;windowBits<32;windowBits++){
        const entries=Object.fromEntries(five.map((k,i)=>[k,row(k,i,windowBits)]));
        const active={window:entries,last:'up'};
        const expected=bits=>five.filter((_,i)=>bits&(1<<i)).length;
        check(practiceDisplay(active).count===expected(windowBits),'practice-local-subset');
        for(let deviceBits=0;deviceBits<32;deviceBits++){
            const rows=five.map((k,i)=>row(k,i,deviceBits));
            rows.push({key:'menu',pairs:4});
            const pose=practiceDisplay({...active,hid:{rows,active:true}});
            check(pose.count===expected(deviceBits)&&pose.key==='up'&&pose.held,'practice-distinct-columns');
        }
    }
    check(!practiceDisplay({window:{},last:'power'}).key,'practice-power-never-observed');
    check(practiceDisplay({window:{},hid:{uncertain:true}}).count===null,'practice-not-confirmed');
}

function checkDirectionDefaults(check){
    for(const [code,key] of Object.entries(padDirections)){
        check(pageKey({key,code})===keyMap[key]&&pageKey({code,key:code.slice(-1)})==null,'direction-keypad');
        check(pageKey({code,key:key==='ArrowLeft'?'ArrowRight':'ArrowLeft'})==null,'direction-mismatch');
    }
    check(pageKey({key:'Enter',code:'NumpadEnter'})==='ok'&&
        pressCode({key:'Enter',code:'Enter'})!==pressCode({key:'Enter',code:'NumpadEnter'}),'direction-enter');
    const choices=[null,'off','voice'];
    const normal={left:'移到侧栏',right:'下一项',up:'上一项',down:'下一项'};
    for(const scope of ['global',targetOS()]){
        for(const key of Object.keys(normal)){
            for(const tap of choices)for(const hold of choices)for(const double of choices){
                const b={};
                for(const [g,v] of Object.entries({tap,hold,double}))if(v!==null)b[scope+':'+key+':'+g]=v;
                const plan=pressPlan(key,b,'base'),single=trialEffect(plan,'tap',500,250);
                const action=tap===null?normal[key]:scenes[tap];
                check(plan.factoryTap===(tap===null)&&single.name===action,'direction-tap-inheritance');
                check(classifyRelease(plan,42,false,500)===(double==='voice'?'wait':'tap'),'direction-release');
                check(trialEffect(plan,'hold',500,250).name===(hold===null?action:scenes[hold]),'direction-hold');
                if(double==='voice')check(trialEffect(plan,'double',500,250).name===scenes.voice,'direction-double');
            }
        }
    }
    const b={'global:left:tap':'agents',[targetOS()+':left:hold']:'voice'};
    check(!pressPlan('left',b,'base').factoryTap&&pressPlan('left',b,'base').intent.tap==='agents','direction-scope');
    check(!pressPlan('left',{},'voice').factoryTap,'direction-layer');
}

async function checkPendingKeyChanges(check){
    const original={scope:keyScope,chosen,source:keySource,layer,view:activeView,preferences:state.preferences,revision:state.revision};
    const selectValue=(id,value)=>{
        const input=$('#'+id);input.value=value;
        input.dispatchEvent(new Event(input.tagName==='SELECT'?'change':'input',{bubbles:true}));
    };
    const show=(scope,key)=>{keyScope=scope;chosen=key;render();};
    const allScopes=['global',targetOS(),'layer-voice','layer-browse','layer-agents'];
    const positions=trialPositions.filter(k=>k!=='power');
    const saved=JSON.stringify(state.preferences);
    try{
        check(!keyChanges.size,'key-changes-empty');
        for(const [i,scope] of allScopes.entries()){
            for(const [j,key] of positions.entries()){
                show(scope,key);
                const choice=['voice','off','agents'][(i+j)%3];
                selectValue('bind-hold',choice);
            }
        }
        check(keyChanges.size===60&&JSON.stringify(state.preferences)===saved,'key-changes-saved-unchanged');
        for(const [i,scope] of allScopes.entries()){
            for(const [j,key] of positions.entries()){
                show(scope,key);
                check($('#bind-hold').value===['voice','off','agents'][(i+j)%3],'key-changes-no-bleed');
            }
        }
        show('global','left');
        const pad=fromPad,focusBefore=lastFocus;
        focusMeasuredSetting();
        check(document.activeElement===$('#bind-tap')&&lastFocus===$('#bind-tap')&&fromPad&&
            $('#currentPosition').textContent===positionNames.left&&$('#bind-tap').getAttribute('aria-describedby')==='currentPosition',
            'measured-focus-editor');
        moveInPage('down');
        check(document.activeElement===$('#bind-double')&&keyChanges.size===60,'measured-next-field');
        fromPad=pad;lastFocus=focusBefore;
        const preview=trialSettings();
        check(preview.positions.length===12&&Object.keys(preview.pending.bindings).length===12&&
            Object.keys(preview.pending.bindings).every(k=>k.startsWith('global:')),'key-changes-rehearsal-scope');
        const single=editedKey();
        check(Object.keys(single).length===1&&Object.keys(single)[0]==='global:left:hold','key-changes-only-selected');
        selectValue('hold','0713');selectValue('double','');
        show(targetOS(),'right');
        check($('#hold').value==='713'&&$('#double').value==='','key-changes-duration-empty');
        let rejected=false;
        try{keyTimings();}catch{rejected=true;}
        check(rejected,'key-changes-invalid-duration');
        selectValue('double',String(state.preferences.double_ms));
        state.preferences={...state.preferences,hold_ms:713};render();
        check(!keyChanges.has(timingKey),'key-changes-timing-equivalence');
        state.preferences=original.preferences;
        show('global','left');
        const c=keyChanges.get(changeKey());
        state.preferences={...state.preferences,bindings:{'global:left:hold':'settings'}};
        state.revision+=1;render();
        check(keyConflict(c)&&$('#bind-hold').value===c.fields.hold.value,'key-changes-conflicting-version');
        state.preferences=original.preferences;state.revision=original.revision;
        keySource={id:'sample',name:'sample',activation:'one'};show('app-sample','right');selectValue('bind-tap','agents');
        keySource={...keySource,activation:'two'};render();
        check(!keyChanges.has('app-sample:right')&&keyChanges.has('global:right'),'key-changes-new-activation');
        show('global','left');
        await saveKeyPart('binding',async()=>{
            activeView++;render();
            check($('#bind-tap').disabled&&$('#keyScope').disabled&&$('#hold').disabled,'key-changes-rebuild-while-saving');
        });
        check(!$('#bind-tap').disabled&&!$('#keyScope').disabled&&!$('#hold').disabled,'key-changes-unfreeze-current');
        const copy=state;
        state={...copy,private:true};trimKeyChanges();state=copy;
        check(!keyChanges.size,'key-changes-private-drop');
    }finally{
        discardKeyEdits();
        keySource=original.source;layer=original.layer;activeView=original.view;
        state.preferences=original.preferences;state.revision=original.revision;
        show(original.scope,original.chosen);
    }
}

function checkMeasuredPositions(check,run){
    const before={page,device,hid:run.hid,origin:run.origin};
    check(intervalRemaining(70,59,69)&&intervalRemaining(90000,0,1)&&!intervalRemaining(70,70,1)&&
        !intervalRemaining(70,10,71)&&!intervalRemaining(70,160,160)&&!intervalRemaining(70,1,-1)&&
        !intervalRemaining(0,0,0)&&!intervalRemaining(90001,0,0)&&!intervalRemaining(undefined,0,0),'measured-position-expiry');
    const rows=keyOrder.map(key=>({key,press:1,pairs:1,repeats:0,orphan:0,hold:0,duration:45,held:false}));
    const sample={...run.hid,rows,summary:{pressed:12,paired:12,repeats:0,missingUp:0,missingDown:0,long:0,positions:12}};
    try{
        page='remote';device={...device,matched:true,read:true};
        run.hid=sample;run.origin={...before.origin,page};
        refreshPractice();
        const links=$$('#keyCounts .measured-key');
        check(links.length===12&&!$('#practiceFace button')&&!$('#keyCounts [data-position=power]'),'practice-position-links');
        for(const [i,b] of links.entries()){
            const ref=practiceLinks.get(b);
            check(ref.run===run&&ref.hid===sample&&ref.key===keyOrder[i]&&b.textContent===positionNames[ref.key]&&
                matchingObservation(ref.hid,JSON.parse(JSON.stringify(ref.hid)),ref.key),'practice-mapped-row');
        }
        const row=rows[0];
        for(const other of [{run:sample.run+1},{epoch:'older'},{sequence:0},{reviewable:false},{active:true},
            {rows:[row,row]},{rows:[{...row,held:true}]},{rows:[{...row,orphan:1}]},{rows:[{...row,press:2}]},
            {rows:[{...row,press:0,pairs:0}]},{rows:[{...row,pairs:2,press:2}]}]){
            check(!matchingObservation(sample,{...sample,...other},row.key),'practice-mismatch-no-jump');
        }
        for(const other of [{active:true},{uncertain:true},{reviewable:false}]){
            run.hid={...sample,...other};
            refreshPractice();check(!$('#keyCounts button'),'practice-inactive-positions');
        }
        run.hid=sample;
        run.origin={...run.origin,view:activeView+1};
        refreshPractice();check(!$('#keyCounts button'),'practice-different-view');
        run.origin={...before.origin,page};device={...device,matched:false};
        refreshPractice();check(!$('#keyCounts button'),'practice-no-recorded-device');
    }finally{
        page=before.page;device=before.device;run.hid=before.hid;run.origin=before.origin;
        refreshPractice();
    }
}

function checkHomeHints(check){
    const box=$('#homeKeyHelp'),caps=$$('#page .handset button');
    const original={chosen,keySource,layer,preferences:state.preferences,private:state.private};
    const spoken=b=>document.getElementById(b.getAttribute('aria-describedby'))?.textContent;
    try{
        for(const b of caps){
            b.dispatchEvent(new Event('focus'));
            const title=positionNames[b.dataset.key];
            check(box.querySelector('h3').textContent===title&&b.title.startsWith(title)&&
                spoken(b)===homeTapHint(b.dataset.key).spoken&&chosen===original.chosen,'home-hint-each-position');
        }
        const left=caps.find(b=>b.dataset.key==='left');
        left.dispatchEvent(new Event('focus'));
        const bindings={'global:left:tap':'agents','global:left:double':'windows'};
        state.preferences={...state.preferences,bindings,double_ms:240};
        refreshHomeHints();
        check(spoken(left).includes('助手')&&box.textContent.includes('240 毫秒'),'home-hint-time');
        keySource={id:'local',name:'example name',activation:'1'};
        bindings['app-local:left:tap']='practice';
        refreshHomeHints();
        check(spoken(left).includes('练习按键')&&spoken(left).includes('应用专属')&&!box.textContent.includes(keySource.name),
            'home-hint-app');
        layer='voice';refreshHomeHints();
        check(spoken(left).includes('语音草稿'),'home-hint-layer');
        state.private=true;refreshHomeHints();
        check(!box.textContent.includes('助手')&&spoken(left).includes('隐私模式'),'home-hint-private');
    }finally{
        chosen=original.chosen;keySource=original.keySource;layer=original.layer;
        state.preferences=original.preferences;state.private=original.private;
        refreshHomeHints(true);
    }
}

function checkAccessGuide(check){
    const initial=state,original=device;
    try{
        state={...initial,platform:'macos'};
        device={matched:true,count:1,read:false,eventAccess:'denied'};
        showGuide();
        const controls=$$('#guideInput button');
        check(controls.map(b=>b.dataset.key).join(',')==='show_app,read,windowPractice'&&
            controls.every(validGuideInput)&&$('#guideInput').innerText.includes('输入监控'),'guide-read-options');
        const [finder,settings,practiceButton]=controls;
        practiceButton.dataset.key='show_app';
        check(!validGuideInput(practiceButton),'guide-input-relabel');
        settings.textContent='其他入口';
        check(!validGuideInput(settings),'guide-input-renamed');
        device.read=true;
        check(!validGuideInput(finder),'guide-input-granted');
        showGuide();
        check(!$('#guideInput')&&!!$('#guide [data-key=practice]')&&!checkRun,'guide-granted-is-idle');
        device.read=false;
        showGuide();
        check(!validGuideInput(finder),'guide-input-detached');
        for(const next of [{count:0,matched:false},{matched:true,count:2},{matched:true,count:1,inventory_complete:false}]){
            device=next;showGuide();
            check(!$('#guideInput'),'guide-input-scope');
        }
        device={matched:true,count:1,read:false};
        state={...initial,platform:'windows'};
        showGuide();check(!$('#guideInput'),'guide-input-windows');
        state={...initial,platform:'macos',private:true};
        showGuide();check(!$('#guideInput')&&!$('#guide .running-build'),'guide-input-private');
    }finally{
        state=initial;device=original;
    }
}
