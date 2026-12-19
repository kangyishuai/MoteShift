// Loaded only by --self-test, in an isolated database and invisible WebView.
// Use the real IPC, DOM renderer and callback path with synthetic text.
async function checkLocalView(){
    const check=(ok,step)=>{if(!ok)throw Error(step);};
    async function denied(method,params={}){
        try{await api(method,params);}catch{return;}
        throw Error('unexpected-'+method);
    }
    check(!state.capture&&state.draft===''&&state.preferences.boundary==='local','initial');
    for(const key of Object.keys(pages)){
        page=key;render();
        check($('h1')?.textContent===pages[key],'render-'+key);
        check($$('button[data-action]').every(b=>typeof actions[b.dataset.action]==='function'),'button-'+key);
    }
    check(state.nextLight===false,'default-resident');
    await denied('resident_save',{revision:state.revision,enabled:true});
    check((await api('resident_save',{confirmed:true,revision:state.revision,enabled:true})).nextLight===true,'next-resident');
    check((await api('resident_save',{confirmed:true,revision:state.revision,enabled:false})).nextLight===false,'restore-resident');
    const service=state.preferences.services[0];
    page='settings';tab='service';render();
    check(!!$('#probeStatus'),'service-list');
    serviceDialog(service.id,true);
    $('#svcResult').value='/data/0/output';
    $('#svcSample').value=JSON.stringify({data:[{output:'<b>only text</b>'}]});
    await actions.serviceSample();
    check(!$('#parsedSample b')&&$('#parsedSample').textContent==='<b>only text</b>','sample');
    await denied('service_sample',{service,sample:'{}'});
    await denied('service_probe',{service:service.id,confirmed:true,revision:state.revision});
    dismiss();tab='general';
    check((await api('shortcut_state')).value==='off','idle-hotkey');
    await denied('shortcut_save',{value:'M',confirmed:true});
    await denied('practice_start',{confirmed:true});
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
    leaveLayer();keySource=null;state.preferences.bindings={};
    page='voice';render();
    const before=state.edit;
    await setDraft('打开设置',true);
    check(page==='voice'&&$('#editor').value==='打开设置','manual');
    await denied('draft',{text:'stale',edit:before,before:''});
    const cmd=await api('command_preview',{span:editorSpan()});
    check(cmd.page==='settings'&&page==='voice','preview');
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
    board=list;page='agents';render();
    check(!$('.task-list b b')&&$('.task-list b')?.textContent===item.title,'escape');
    const key=taskKey(list.items[0]);
    await denied('task_probe',{...key,confirmed:true});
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
    await denied('pointer_list',{confirmed:true});
    await denied('player_command',{action:'list',confirmed:true});
    await denied('peer_windows',{confirmed:true,revision:state.revision});
    await denied('peer_focus',{confirmed:true,revision:state.revision});
    await denied('peer_prepare',{revision:state.revision});
    await denied('inputs');
    await denied('destination_list',{confirmed:true,revision:state.revision});
    await denied('destination_return',{confirmed:true,revision:state.revision});
    await denied('standby_open',{seconds:900,confirmed:true,revision:state.revision});
    await denied('desktop_quit',{confirmed:true,revision:state.revision});
    await denied('compact_open',{confirmed:true,revision:state.revision});
    await api('task_remove',key);
    const locked=await api('lock');
    check(locked.locked&&!locked.draft,'lock');
    for(const type of ['destination_cancel','voice_state','key_profile','task_list','task_hints','task_watch_help','history','peer_state','device','future_action']){
        await denied(type,{token:'wrong'});
    }
    await denied('copy',{text:'blocked'});
    for(const edge of ['up','left','finish'])await api('unlock_step',{edge});
    check((await api('snapshot')).locked,'short-unlock');
    check((await api('unlock')).draft==='打开设置','unlocked');
    const masked=await api('private',{enabled:true});
    check(masked.private&&!masked.draft,'private');
    check((await api('destination_cancel',{token:'wrong'}))===null,'private-cancel');
    await denied('history');
    await denied('resident_save',{confirmed:true,revision:state.revision,enabled:true});
    await denied('task_list');
    state=await api('private',{enabled:false});
    clearTasks();page='home';render();
    return !!$('#rail nav')&&!!$('h1')&&!state.draft;
}
