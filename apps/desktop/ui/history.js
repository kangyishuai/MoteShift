// Ephemeral local history. Re-read before showing a body and before
// committing a choice. Never use the visible row number as its identity.
let historySheet=null,pendingRecall=null;
const historyLabels={append:'追加到草稿',copy:'复制这条',remove:'删除这条',clear:'清空全部历史',save:'保存到历史'};
const historyToken=s=>typeof s==='string'&&/^[a-f0-9]{32}$/.test(s);
const historyTime=n=>new Date(n*1000).toLocaleString('zh-CN',{month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false});
const historyVisible=()=>state&&page==='voice'&&!state.private&&!state.locked&&!locking&&document.hasFocus()&&!document.hidden;
const fitsDraft=text=>!text.includes('\0')&&new TextEncoder().encode(text).length<=65536;
function historyClock(c){
    const now=Date.now();
    return performance.now()<Math.min(c.until,c.freshBefore)&&now>=c.wallBegin&&now<c.wallEnd&&now<c.freshThrough&&
        (!c.lastObserved||now+500>=c.lastObserved);
}
function checkHistoryLease(c,event){
    const now=Date.now();
    if(!historyClock(c)||event?.type!=='historyChecked'||event.token!==c.token||
       !Number.isSafeInteger(event.observed)||event.observed>now+500||now-event.observed>=2500)return false;
    // A replayed or delayed notification cannot restart either clock.
    if(event.observed<=c.lastObserved)return true;
    c.lastObserved=event.observed;
    c.freshThrough=event.observed+2500;
    c.freshBefore=performance.now()+Math.min(2500,c.freshThrough-now);
    clearTimeout(c.timer);historyWatch(c);
    return true;
}
function historyNotice(event){
    const c=historySheet;
    if(!c||!historyToken(event.token))return;
    if(!c.token){
        if(event.type==='historyEnded'){
            if(c.retired.size>=8){expireHistory(c);return;}
            c.retired.add(event.token);
        }
        return;
    }
    if(event.token!==c.token)return;
    if(event.type==='historyEnded'||!historyClock(c)){expireHistory(c);return;}
    checkHistoryLease(c,event);
}
function protectHistory(next){
    if(!next?.private&&!next?.locked)return false;
    cover();
    if(!next.locked){
        state={...next,draft:'',undo:false};render();
    }
    return true;
}
function historyWatch(c){
    if(c!==historySheet)return;
    if(!historyClock(c)){expireHistory(c);return;}
    const ttl=Math.min(500,Math.min(c.freshBefore,c.until)-performance.now(),Math.min(c.wallEnd,c.freshThrough)-Date.now());
    c.timer=setTimeout(()=>historyWatch(c),Math.max(1,ttl));
}
function historyCurrent(c){
    return !!c&&c===historySheet&&historyVisible()&&dom.dialog.open&&!!$('#historyPane')&&
        c.view===activeView&&c.context===contextVersion&&c.user===userEdit&&c.edit===state.edit&&
        c.revision===state.revision&&historyClock(c);
}
function releaseHistory(token){
    if(historyToken(token))api('history_drop',{token}).catch(()=>{});
}
function closeHistory(){
    const c=historySheet;
    if(!c)return;
    historySheet=null;c.serial++;clearTimeout(c.timer);
    if($('#historyPane'))$('#historyPane').replaceChildren();
    releaseHistory(c.token);
    c.record=null;c.list=null;c.shown=null;c.span=null;
}
function expireHistory(c){
    if(historySheet===c){
        dismiss();
        if(historyVisible())notify(c.writing?'未确认操作结果，请先核对。不会自动重试。':'记录或查看时间已到，请重新打开历史。',true);
    }
}
function historyProofTime(c,reply,began){
    if(!Number.isSafeInteger(reply?.remaining)||reply.remaining<1||reply.remaining>120000||
       !historyToken(reply.token)||c.token&&reply.token!==c.token||reply.revision!==c.revision||reply.edit!==c.edit)
        throw Error('历史记录或页面已变化，请重新打开');
    if(!Number.isSafeInteger(reply.started)||reply.started<0||reply.expires!==null&&
        (!Number.isSafeInteger(reply.expires)||reply.expires<=reply.started))throw Error('请核对记录时间');
    c.wallBegin=Math.max(c.wallBegin,reply.started*1000);
    c.wallEnd=Math.min(c.wallEnd,reply.expires===null?Infinity:reply.expires*1000);
    if(c.retired.has(reply.token))throw Error('这份历史已经失效');
    c.token=reply.token;c.until=Math.min(c.until,began+reply.remaining);
    if(!historyClock(c))throw Error('记录已到期或系统时间已变化，请重新查看');
    clearTimeout(c.timer);historyWatch(c);
}
async function historyRead(c,method,args={}){
    if(!historyCurrent(c)||c.writing)return;
    const began=performance.now(),serial=++c.serial;
    const current=()=>historyCurrent(c)&&serial===c.serial;
    let reply;
    try{
        reply=await api('history_'+method,{revision:c.revision,edit:c.edit,token:c.token,...args});
        if(!current()){
            if(historySheet!==c)releaseHistory(reply?.token);
            return;
        }
        historyProofTime(c,reply,began);
        const check=await api('history_validate',{token:c.token,revision:c.revision,edit:c.edit});
        if(!current())return;
        if(!checkHistoryLease(c,check))throw Error('查看许可已失效，请重新打开');
        return reply;
    }catch(e){
        if(historySheet!==c||c.serial!==serial)return;
        releaseHistory(reply?.token);dismiss();notify(e.message||'无法读取本机历史，请重新查看',true);
    }
}
function historyRowValid(v){
    return historyToken(v?.id)&&Number.isSafeInteger(v.saved)&&v.saved>=0&&Number.isSafeInteger(v.expires)&&
        v.expires>v.saved&&v.expires-v.saved<=604800&&v.expires<8640000000000;
}
function historyListValid(d,query,page){
    if(!d||d.size!==6||d.query!==query||d.page!==page||!Number.isSafeInteger(d.total)||d.total<0||d.total>100||
        !Number.isSafeInteger(d.matches)||d.matches<0||d.matches>d.total||!query.trim()&&d.matches!==d.total||
        !Array.isArray(d.items)||d.items.length!==Math.min(6,d.matches-page*6))return false;
    const keys=new Set();
    for(const v of d.items){
        if(!historyRowValid(v)||keys.has(v.id)||typeof v.sample!=='string'||!Number.isSafeInteger(v.characters)||
            v.characters<1||[...v.sample].length!==Math.min(v.characters,80)||typeof v.bodyMatch!=='boolean')return false;
        keys.add(v.id);
    }
    return true;
}
function showHistory(c,data,query,page){
    if(!historyCurrent(c))return;
    if(!historyListValid(data,query,page)){dismiss();throw Error('未能核对历史列表，请重新打开');}
    c.list=data;c.record=null;c.step='list';c.pagePending=false;
    const content=data.items.map(v=>'<button type="button" class="row past-item" data-action="historyDetail" data-record="'+v.id+'">'+
        '<span class="body"><small>'+h(historyTime(v.saved))+' · '+v.characters+' 字'+(v.bodyMatch?' · 正文匹配':'')+'</small>'+
        '<b><bdi>'+markedText(v.sample)+'</bdi>'+(v.characters>80?'…':'')+'</b></span>'+icon('right',18)+'</button>').join('');
    const pager=data.matches>6?'<div class="actions">'+btn('historyPrevious','','left','quiet chip','aria-label="上一页" '+(page===0?'disabled':''))+
        '<small>'+(page+1)+' / '+Math.ceil(data.matches/6)+'</small>'+btn('historyNext','','right','quiet chip','aria-label="下一页" '+((page+1)*6>=data.matches?'disabled':''))+'</div>':'';
    const search=data.total?'<div class="history-search">'+input('historySearch',query,'搜索保存过的全文','maxlength="120" autocomplete="off" spellcheck="false" aria-label="搜索本机历史"')+
        btn('historyFind','搜索','search','chip')+(query?btn('historyReset','清除','','quiet chip'):'')+'</div>':'';
    const count=query?'找到 '+data.matches+' / '+data.total+' 条':'本机保存 '+data.total+' / 100 条';
    const body='<div class="stack" id="historyPane">'+search+'<div class="spread"><small role="status">'+count+'</small>'+pager+'</div>'+
        (content?'<div id="savedRows">'+content+'</div>':'<p class="small">'+(query?'没有匹配的记录。':'还没有保存的历史。回到草稿，选中需要保留的文字再点「保存历史」。')+'</p>')+
        '<div class="spread">'+btn('privacySettings','保留期限','settings','quiet chip')+
        (data.total&&!query?btn('historyClear','清空全部历史','trash','danger chip'):'')+'</div></div>';
    confirmDialog('本机历史',body,null,null,false,'history');
    c.buttons=new Map($$('#savedRows [data-record]').map(b=>[b,b.innerHTML]));
    const field=$('#historySearch');
    if(field){
        field.addEventListener('input',()=>{
            if(!historyCurrent(c)||!field.isConnected)return;
            c.serial++;
            if(c.pagePending){
                const status=$('#historyPane [role=status]');
                if(status)status.textContent='筛选条件已修改，请点搜索更新结果。';
            }
            for(const b of $$('#historyPane [data-record],#historyPane [data-action=historyClear]'))b.disabled=c.pagePending||field.value!==query;
            for(const b of $$('#historyPane [data-action=historyPrevious],#historyPane [data-action=historyNext]')){
                b.disabled=c.pagePending||field.value!==query||(b.dataset.action==='historyPrevious'?!page:(page+1)*6>=data.matches);
            }
        });
        field.addEventListener('keydown',e=>{
            if(e.key==='Enter'&&!e.isComposing&&e.keyCode!==229&&!e.repeat){
                e.preventDefault();e.stopPropagation();$('[data-action=historyFind]')?.click();
            }
        });
    }
}
async function searchHistory(c,query,page){
    c.pagePending=true;
    for(const b of $$('#historyPane [data-record],#historyPane [data-action=historyClear],#historyPane [data-action=historyNext],#historyPane [data-action=historyPrevious]'))b.disabled=true;
    const reply=await historyRead(c,'search',{query,page});
    if(reply)showHistory(c,reply.list,query,page);
}
function historyRecord(row){
    return '<div class="stack" id="historyRecord"><small>保存于 '+h(historyTime(row.saved))+' · 到期 '+h(historyTime(row.expires))+'</small>'+
        '<div class="past-text"><bdi>'+markedText(row.text)+'</bdi></div></div>';
}
function historyRecordMatches(summary,v){
    return historyRowValid(v)&&summary?.id===v.id&&summary.saved===v.saved&&summary.expires===v.expires&&
        typeof v.text==='string'&&v.text.startsWith(summary.sample)&&[...v.text].length===summary.characters;
}
async function historyDetail(c,b){
    if(c.pagePending||c.step!=='list'||!c.buttons?.has(b)||b.innerHTML!==c.buttons.get(b)||b.disabled)return;
    const row=c.list.items.find(v=>v.id===b.dataset.record);
    if(!row)return;
    const result=await historyRead(c,'detail',{id:row.id});
    if(!result||!historyCurrent(c))return;
    if(!historyRecordMatches(row,result.record)){dismiss();throw Error('记录已变化，请重新打开');}
    c.record=result.record;c.step='record';
    showRecord(c);
}
function showRecord(c){
    const body='<div class="stack" id="historyPane">'+historyRecord(c.record)+
        '<div class="actions">'+btn('historyAppend','追加到草稿','plus','primary')+btn('historyCopy','复制这条','copy')+'</div>'+
        '<div class="spread">'+btn('historyBack','返回列表','left','quiet chip')+btn('historyRemove','删除这条','trash','danger chip')+'</div></div>';
    confirmDialog('查看记录',body,null,null,false,'history');
    c.shown=$('#historyRecord').innerHTML;c.step='record';
}
async function openHistory(save=false){
    if(!historyVisible()||dom.dialog.open)return;
    if(pendingRecall){await syncRecalled();return;}
    if(!state.preferences.history_minutes){
        confirmDialog('历史记录已关闭','<p>目前仅保留本次草稿。启用后也只保存你手动选择的内容。</p>'+
            btn('privacySettings','设置历史期限','settings'),null,null);
        return;
    }
    const span=save?editorSpan():null;
    if(span&&new TextEncoder().encode(span.text).length>16384)throw Error('单条历史最多 16 KiB，请改选较短的文字');
    const c={view:activeView,context:contextVersion,user:userEdit,revision:state.revision,edit:state.edit,
        until:performance.now()+120000,freshThrough:Infinity,freshBefore:Infinity,lastObserved:0,retired:new Set(),wallBegin:Date.now()-1000,wallEnd:Date.now()+120000,serial:0,span,step:'opening'};
    historySheet=c;
    confirmDialog(save?'核对保存内容':'本机历史','<div role="status" id="historyPane">正在核对本机记录…</div>',null,null,false,'history');
    const reply=await historyRead(c,save?'save_review':'open',save?{span}:{});
    if(!reply||!historyCurrent(c))return;
    if(save)historyConfirm(c,'save',reply.proof);
    else showHistory(c,reply.list,'',0);
}
async function prepareHistory(c,operation){
    if(c.pagePending)return;
    if(operation==='append'&&c.record&&!fitsDraft((state.draft?state.draft+'\n':'')+c.record.text))
        throw Error('追加后草稿会超过 64 KiB，请先缩短草稿或单独复制记录');
    const all=operation==='clear';
    if(all?(c.step!=='list'||c.list.query||$('#historySearch')?.value||!c.list.total):
        c.step!=='record'||$('#historyRecord')?.innerHTML!==c.shown)return;
    const result=await historyRead(c,'review',{operation,...(all?{count:c.list.total}:{id:c.record.id,record:c.record})});
    if(result&&historyCurrent(c))historyConfirm(c,operation,result.proof);
}
function historyCheck(c,op,p){
    if(!historyToken(p?.receipt)||p.token!==c.token||p.operation!==op||!p.data)return false;
    const d=p.data;
    if(op==='clear')return d.count===c.list?.total&&d.count>0&&c.list.query==='';
    if(op==='save'){
        const region=c.span;
        return sameSpan(region)&&d.minutes===state.preferences.history_minutes&&d.minutes>0&&typeof d.text==='string'&&
            d.text.replace(/\r\n?/g,'\n')===region.text&&['start','end','selected','edit','revision'].every(k=>d.span?.[k]===region[k]);
    }
    return c.record&&JSON.stringify(c.record)===JSON.stringify(d);
}
function historyConfirm(c,op,proof){
    if(!historyCheck(c,op,proof)){dismiss();throw Error('历史内容或选择范围已变化，请重新确认');}
    const d=proof.data,clear=op==='clear',remove=op==='remove';
    const info=clear?'<p>清空本机全部 '+d.count+' 条记录，包含未翻到的页面。草稿保持原样，删除无法撤回。</p>':
        op==='save'?'<p>本次保存'+(c.span.selected?'选中的文字':'整份草稿')+'，在这台电脑保留 '+d.minutes+' 分钟。最多 100 条，超出后移除最早的记录。</p>'+
            '<div class="past-text"><bdi>'+markedText(d.text)+'</bdi></div>':
        historyRecord(d)+'<p class="small">'+(op==='append'?'只追加到当前轻遥草稿，可立即撤回。不会直接写入其他应用。':
            op==='copy'?'系统剪贴板可能被其他应用读取或同步到其他设备。不会自动粘贴。':'仅删除这条本机历史，不能撤回。已复制或追加到草稿的内容不受影响。')+'</p>';
    const body='<div id="historyPane" class="stack"><div class="stack" id="historyProof">'+info+'</div>'+
        (op!=='save'?btn('historyRevise','返回查看','left','quiet chip'):'')+
        (clear?peerGrant('historyAllChecked','确认删除本机全部 '+d.count+' 条记录'):'')+'</div>';
    c.step='confirm';c.operation=op;
    confirmDialog(historyLabels[op],body,historyLabels[op],()=>applyHistory(c,op,proof),clear||remove,'history');
    c.shown=$('#historyProof').innerHTML;
    if(clear)restoreCheckbox('historyAllChecked');
}

function resultUnknown(c,op){
    if(!state||state.private||state.locked)return;
    if(op==='append'&&state.edit===c.edit&&userEdit===c.user){
        pendingRecall={edit:c.edit,user:c.user};
        syncRecalled();
    }
    if(page==='voice'&&!dom.dialog.open&&document.hasFocus()&&!document.hidden)
        notify(op==='copy'?'复制结果未确认，请先检查系统剪贴板。':'结果未确认，请核对草稿或历史。不会自动重试。',true);
}
async function syncRecalled(){
    const previous=pendingRecall;
    if(!previous||previous.reading||!historyVisible()||dom.dialog.open)return;
    if(previous.user!==userEdit||previous.edit!==state.edit){pendingRecall=null;return;}
    const ctx=contextVersion,view=activeView;
    previous.reading=true;
    const snapshot=await api('snapshot').catch(()=>null);
    previous.reading=false;
    if(pendingRecall===previous&&ctx===contextVersion&&protectHistory(snapshot))return;
    if(pendingRecall!==previous||!historyVisible()||ctx!==contextVersion||view!==activeView||dom.dialog.open||
        state.edit!==previous.edit||previous.user!==userEdit)return;
    if(!snapshot){
        notify('未能核实本机草稿。请重新打开历史以核对，不会重复追加。',true);return;
    }
    pendingRecall=null;
    if(snapshot.revision!==state.revision){
        notify('本机设置已变化，请回主页重新检查。',true);return;
    }
    if(snapshot.edit!==state.edit){
        state=snapshot;userEdit++;rememberedRange=null;
        render();notify('已重新读取本机草稿，请核对内容。');
    }
}
async function applyHistory(c,op,proof){
    if(c.writing||!historyCurrent(c)||c.operation!==op||c.step!=='confirm'||!historyCheck(c,op,proof)||
        $('#historyProof')?.innerHTML!==c.shown||op==='clear'&&!$('#historyAllChecked')?.checked)
        throw Error('请重新核对操作和内容');
    c.writing=true;
    const before=state.draft;
    for(const b of $$('#historyPane button,#historyPane input'))b.disabled=true;
    let reply;
    try{
        reply=await api('history_apply',{revision:c.revision,edit:c.edit,token:c.token,proof,confirmed:true});
    }catch(e){
        const owned=historySheet===c;
        if(owned)dismiss();
        if(owned||op==='append')resultUnknown(c,op);
        return;
    }
    if(!historyCurrent(c)||reply?.receipt!==proof.receipt||reply.operation!==op){
        if(historySheet===c)dismiss();
        resultUnknown(c,op);return;
    }
    if(op==='append'){
        const expected=(before?before+'\n':'')+proof.data.text;
        if(reply.draft!==expected||reply.edit!==String(BigInt(c.edit)+1n)||reply.undo!==true){
            dismiss();resultUnknown(c,op);return;
        }
        dismiss();
        state.draft=expected;state.undo=true;state.edit=reply.edit;userEdit++;rememberedRange=null;
        render();notify('已追加到本机草稿，可以撤回。未发送。');return;
    }
    dismiss();
    notify(({save:'已保存到本机历史',copy:'已复制这条记录，未粘贴',remove:'已删除这条历史',clear:'已清空本机历史'})[op]);
}
function historyActions(){
    const run=(b,action)=>{
        const c=historySheet;
        if(!b.isConnected||b.disabled||!historyCurrent(c)||c.writing)return;
        return action(c);
    };
    return {
        history:()=>openHistory(),remember:()=>openHistory(true),
        historyFind:b=>run(b,c=>searchHistory(c,$('#historySearch').value,0)),
        historyReset:b=>run(b,c=>searchHistory(c,'',0)),
        historyPrevious:b=>run(b,c=>searchHistory(c,c.list.query,c.list.page-1)),
        historyNext:b=>run(b,c=>searchHistory(c,c.list.query,c.list.page+1)),
        historyDetail:b=>run(b,c=>historyDetail(c,b)),
        historyAppend:b=>run(b,c=>prepareHistory(c,'append')),
        historyCopy:b=>run(b,c=>prepareHistory(c,'copy')),
        historyRemove:b=>run(b,c=>prepareHistory(c,'remove')),
        historyClear:b=>run(b,c=>prepareHistory(c,'clear')),
        historyBack:b=>run(b,c=>searchHistory(c,c.list.query,c.list.page)),
        historyRevise:b=>run(b,c=>c.operation==='clear'?searchHistory(c,'',c.list.page):historyDetailAgain(c))
    };
}
async function historyDetailAgain(c){
    const old=c.record;
    const result=await historyRead(c,'detail',{id:old.id});
    if(!result||!historyCurrent(c))return;
    if(JSON.stringify(result.record)!==JSON.stringify(old)){dismiss();throw Error('记录已变化，请重新打开');}
    showRecord(c);
}
window.addEventListener('blur',()=>{if(historySheet)dismiss();});
window.addEventListener('focus',syncRecalled);
document.addEventListener('visibilitychange',()=>{
    if(document.hidden&&historySheet)dismiss();
    if(!document.hidden)syncRecalled();
});
