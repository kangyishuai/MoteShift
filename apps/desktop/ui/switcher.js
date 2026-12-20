// An inventory belongs to one visible page. Raw native handles and
// executable paths stay on the host, including during manual refresh.
let windowMenu=null,windowSerial=0,windowLoading=false;
let windowNotice='读取本机窗口后选择。',windowMode='all';
const windowTypes={all:'全部',exact:'具体窗口',app:'仅应用'};
const windowMarks=/[\p{Default_Ignorable_Code_Point}\p{Cf}\p{Cc}\p{Zl}\p{Zp}\ufffd]/u;
function shareLabel(s,limit){
    if(typeof s!=='string'||!/^[\p{L}\p{N} _·（）()-]{1,24}$/u.test(s)||s.trim()!==s||s.includes('  ')||
        windowMarks.test(s)||new TextEncoder().encode(s).length>limit)return '';
    return windowLabel(s);
}
const windowToken=v=>typeof v==='string'&&/^[0-9a-f]{32}$/.test(v);
const windowLabel=s=>s.replace(/[\p{Default_Ignorable_Code_Point}\p{Cf}\p{Cc}\p{Zl}\p{Zp}\ufffd]/gu,'').normalize('NFKC').trim().replace(/\s+/gu,' ').toLowerCase();
// A button cannot be retargeted by changing its index, id or caption.
// Remember only the rows actually drawn, including the filtered order.
const shownWindows=new WeakMap();
function bindWindowRows(buttons,items,attr,byIndex=false){
    if(!items?.length||buttons.length!==items.length)return;
    buttons.forEach((b,i)=>{
        const item=items[i],key=String(byIndex?i:item.id);
        if(b.dataset[attr]!==key)return;
        shownWindows.set(b,{attr,key,action:b.dataset.action,item,data:JSON.stringify(item),body:b.innerHTML});
    });
}
function shownWindow(b,items){
    const saved=shownWindows.get(b);
    return saved&&b.isConnected&&saved.key===b.dataset[saved.attr]&&saved.action===b.dataset.action&&
        b.innerHTML===saved.body&&items?.includes(saved.item)&&saved.data===JSON.stringify(saved.item)?saved.item:null;
}
function matchesWindowOption(box,labels){
    const option=box?.selectedOptions[0];
    return !!option&&box.selectedOptions.length===1&&Object.hasOwn(labels,box.value)&&
        !option.hasAttribute('label')&&!option.hidden&&!option.disabled&&option.textContent===labels[box.value];
}
function windowHere(){
    return state&&page==='windows'&&!state.private&&!state.locked&&!locking&&document.hasFocus()&&!document.hidden;
}
function windowCurrent(c){
    return c&&c===windowMenu&&windowHere()&&c.view===activeView&&c.context===contextVersion&&
        c.revision===state.revision&&c.serial===windowSerial&&performance.now()<c.until;
}
function retireWindows(token){
    if(windowToken(token))api('switch_drop',{token}).catch(()=>{});
}
function dropWindowPrompt(){
    const c=windowMenu;
    if(!c?.review)return;
    c.review=null;
    if(c.submitted)endWindowList('已请求停止。请核对实际前台。');
}
function endWindowList(message='旧列表已清除。请重新读取本机窗口。',retire=true){
    windowSerial++;windowLoading=false;
    const c=windowMenu;
    windowMenu=null;windowMode='all';windowNotice=message;
    clearTimeout(c?.timer);
    if(retire)retireWindows(c?.token);
    if(c?.review&&dom.dialog.open&&$('#switchReview'))dismiss();
    if(page==='windows'&&$('#query')){
        $('#query').value='';renderWindows();
    }
}
function distinctWindows(items){
    const names=new Map(),keys=new Map();
    for(const item of items){
        const key=windowLabel(item.app)+' · '+windowLabel(item.title);
        keys.set(item,key);names.set(key,(names.get(key)||0)+1);
    }
    return items.filter(item=>names.get(keys.get(item))===1&&!windowMarks.test(item.app)&&!windowMarks.test(item.title));
}
function parseWindows(data){
    if(!windowToken(data?.token)||!Array.isArray(data.items)||data.items.length>=150||
        typeof data.mayInterrupt!=='boolean'||!Number.isSafeInteger(data.duplicates)||data.duplicates<0||
        data.duplicates+data.items.length>=150)throw Error('窗口清单不完整，请重新读取');
    const ids=new Set();
    for(const item of data.items){
        if(!windowToken(item?.id)||ids.has(item.id)||typeof item.title!=='string'||typeof item.app!=='string'||
            !item.app.trim()||typeof item.exact!=='boolean'||typeof item.minimized!=='boolean'||typeof item.hidden!=='boolean'||
            (item.exact?!item.title.trim():item.title!==''||item.minimized))throw Error('窗口资料已变化，请重新读取');
        ids.add(item.id);
    }
    const rows=distinctWindows(data.items);
    return {rows,duplicates:data.duplicates+data.items.length-rows.length};
}
function windows(){
    const titlebar=title('切换窗口','只切换本机前台，不会输入文字或发送按键。',jump('pointer','指针与窗口')+
        btn('windows','刷新列表','refresh','',state.private?'disabled':'id="switchRefresh"'));
    if(state.private)return titlebar+empty('lock','隐私模式已开启','不会读取本机窗口标题。');
    return titlebar+'<section class="panel stack" id="switchSheet"><div class="spread">'+
        '<div class="filter">'+input('query','','搜索应用或窗口标题','type="search" autocomplete="off" spellcheck="false" aria-label="搜索应用或窗口"')+'</div>'+
        '<div id="windowFilters" class="pillbar" role="group" aria-label="窗口类型"></div></div>'+
        '<p class="small" id="windowNotes" role="status"></p><div class="listbox" id="windowRows"></div></section>';
}
function windowCaption(w){
    return [w.exact?'窗口':'仅切换到应用',w.minimized?'已最小化':'',w.hidden?'应用已隐藏':''].filter(Boolean).join(' · ');
}
function renderWindows(){
    const area=$('#windowRows'),field=$('#query'),filter=$('#windowFilters');
    if(!area||!field||!filter)return;
    const c=windowMenu;
    const available=windowCurrent(c)&&!c.submitted;
    $('#switchRefresh').disabled=!!c?.submitted;
    field.disabled=!available;
    if(!available){
        field.value='';filter.innerHTML='';area.replaceChildren();
        $('#windowNotes').textContent=windowLoading?'正在核对本机应用和标题…':c?.submitted?'正在核对原窗口…':windowNotice;
        return;
    }
    const q=windowLabel(field.value);
    const type=w=>w.exact?'exact':'app';
    const picks=c.rows.filter(w=>(windowMode==='all'||type(w)===windowMode)&&windowLabel(w.app+' '+w.title).includes(q));
    const modes=['all',...['exact','app'].filter(t=>c.rows.some(w=>type(w)===t))];
    if(modes.length===3)filter.innerHTML=modes.map(t=>btn('windowFilter',windowTypes[t],'','','data-kind="'+t+'" aria-pressed="'+(windowMode===t)+'"')).join('');
    else filter.replaceChildren();
    $('#windowNotes').textContent='显示 '+picks.length+' / '+c.rows.length+' 项 · 仅本页有效 30 秒'+
        (c.duplicates?' · '+c.duplicates+' 个重名项未列出，请先改名或手动切换':'')+
        (c.mayInterrupt?' · 切换会中断未完成的工作':'');
    area.innerHTML=picks.length?picks.map(w=>{
        const title=w.exact?w.title:w.app;
        return '<button type="button" class="row switch-row" data-action="focus" data-key="'+w.id+'">'+tile(w.exact?'windows':'routines',w.exact?'blue':'violet')+
            '<span class="body"><b><bdi>'+markedText(title)+'</bdi></b><small>'+(w.exact?'<bdi>'+markedText(w.app)+'</bdi> · ':'')+
            windowCaption(w)+'</small></span>'+icon('right',18)+'</button>';
    }).join(''):empty('windows',c.rows.length?'没有匹配的窗口':'没有可安全识别的窗口',
        c.rows.length?'换个关键词或类型试试。':'请检查应用、权限和私密清单。重名窗口可先改名。');
    bindWindowRows($$('#windowRows .switch-row'),picks,'key');
}
async function listWindows(){
    if(!windowHere()||dom.dialog.open||windowMenu?.submitted)return;
    const query=$('#query')?.value||'';
    endWindowList('正在读取本机窗口…');
    cancelGestures();windowLoading=true;renderWindows();
    const view=activeView,serial=windowSerial,revision=state.revision,context=contextVersion;
    const current=()=>windowHere()&&serial===windowSerial&&context===contextVersion&&view===activeView&&revision===state.revision;
    const start=performance.now();
    let data;
    try{
        data=await api('switch_list',{revision,read:true});
        if(!current()){retireWindows(data?.token);return;}
        const parsed=parseWindows(data);
        if(data.revision!==revision||!Number.isSafeInteger(data.remaining)||data.remaining<=0||data.remaining>30000||
            data.remaining<=performance.now()-start)throw Error('列表已变化，请重新读取');
        const c={...parsed,token:data.token,mayInterrupt:data.mayInterrupt,context,view,serial,revision,until:start+data.remaining};
        windowMenu=c;windowLoading=false;
        $('#query').value=query;renderWindows();
        c.timer=setTimeout(()=>{
            if(windowMenu===c)endWindowList(c.submitted?'切换结果未确认，请先核对前台。':'列表已过期，刷新后可重新选择。');
        },Math.max(0,c.until-performance.now()));
        if(fromPad&&!pressed&&document.activeElement===dom.page)$('#windowRows .switch-row')?.focus();
    }catch(e){
        retireWindows(data?.token);
        if(current())endWindowList(e.message||'未能取得列表，请重新读取',false);
    }
}
async function activateWindow(c,w,b,reviewed){
    if(!windowCurrent(c)||c.submitted||shownWindow(b,c.rows)!==w||
        reviewed!==!!c.review||dom.dialog.open!==reviewed||
        (reviewed&&($('#switchReview')?.innerHTML!==c.review.shown||c.review.item!==w)))
        throw Error('窗口或选择已变化，请刷新列表');
    c.submitted=true;cancelGestures();
    for(const field of $$('#switchSheet input,#switchSheet button,#switchRefresh'))field.disabled=true;
    try{
        const receipt=await api('switch_focus',{revision:c.revision,token:c.token,choice:w,
            confirmed:true,reviewed,mayInterrupt:c.mayInterrupt});
        if(!windowCurrent(c))return;
        if(receipt?.token!==c.token||receipt.id!==w.id||receipt.exact!==w.exact||typeof receipt.verified!=='boolean')throw Error();
        const message=receipt.verified?(w.exact?'已核对目标窗口位于前台。':'已切换到应用，未指定窗口。'):'已请求切换，请核对实际前台。';
        endWindowList(message+'刷新后可再次选择。',false);
        notify(message);
    }catch{
        if(windowMenu===c){
            endWindowList('未确认切换成功。请先检查前台，刷新后再选择。');
            notify('未确认切换成功，不会自动重试。',true);
        }
    }
}
function chooseWindow(b){
    const c=windowMenu;
    if(!windowCurrent(c)||c.submitted||dom.dialog.open)return;
    const w=shownWindow(b,c.rows);
    if(!w)return;
    if(w.exact&&!w.minimized&&!w.hidden&&!c.mayInterrupt)return activateWindow(c,w,b,false);
    const body='<div id="switchReview" class="stack"><h3><bdi>'+markedText(w.app)+'</bdi></h3>'+
        (w.exact?'<p class="sample-note"><bdi>'+markedText(w.title)+'</bdi></p>':'<p>只能切换到这个应用，系统决定显示哪个窗口。</p>')+
        (w.minimized?'<p>将先尝试恢复已最小化的窗口。</p>':'')+(w.hidden?'<p>切换时会显示隐藏的应用。</p>':'')+
        (c.mayInterrupt?'<p class="alert">离开后会中断处理并清除待重试的录音。已传出的内容无法收回。</p>':'')+
        '<small>只申请一次切换，不继续输入。</small></div>';
    confirmDialog(w.exact?'核对窗口':'仅切换到应用',body,w.exact?'切换窗口':'打开应用',()=>activateWindow(c,w,b,true));
    c.review={item:w,shown:$('#switchReview').innerHTML};
}
function switchActions(){
    return {windows:listWindows,focus:chooseWindow,windowFilter:b=>{
        if(!b.isConnected||!windowCurrent(windowMenu)||windowMenu.submitted||dom.dialog.open)return;
        cancelGestures();windowMode=b.dataset.kind;renderWindows();
        $('#windowFilters [aria-pressed=true]')?.focus();
    }};
}
window.addEventListener('blur',()=>{if(page==='windows')endWindowList();});
document.addEventListener('visibilitychange',()=>{if(page==='windows'&&document.hidden)endWindowList();});
document.addEventListener('keydown',e=>{
    if(e.target.id!=='query'||page!=='windows'||!windowCurrent(windowMenu)||e.isComposing||e.keyCode===229||
       e.altKey||e.ctrlKey||e.metaKey||e.shiftKey||!['Enter','ArrowDown'].includes(e.key))return;
    e.preventDefault();cancelGestures();
    if(!e.repeat)$('#windowRows .switch-row')?.focus();
});
