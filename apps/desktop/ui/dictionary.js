// Browsing another project does not select it. The host previews one
// explicit change against the saved order, then consumes that exact review.
let wordBrowser=null,wordSheet=null,wordSaving=false;
const wordPageSize=12;
const wordNames={new:'新建词表',copy:'复制词表',rename:'重命名',delete:'删除词表',select:'启用词表',
    add:'添加词条',update:'编辑词条',first:'移到最前',remove:'移除词条',append:'批量添加'};
function wordContext(next){
    const p=state.preferences;
    if(next!==undefined||!wordBrowser||wordBrowser.revision!==state.revision||wordBrowser.view!==activeView||
        !Object.hasOwn(p.dictionaries,wordBrowser.project)){
        const project=next!==undefined&&Object.hasOwn(p.dictionaries,next)?next:p.dictionary;
        wordBrowser={revision:state.revision,view:activeView,project,offset:0,filter:''};
    }
    return wordBrowser;
}
function wordPair(t){
    return '<span class="word-pair"><bdi>'+markedText(t.source)+'</bdi>'+
        (t.replacement?icon('arrow',16)+'<bdi>'+markedText(t.replacement)+'</bdi>':'<small>仅热词</small>')+'</span>';
}
function wordRows(){
    const c=wordContext(),items=state.preferences.dictionaries[c.project];
    const key=c.filter.trim().toLowerCase();
    const filtered=items.map((term,index)=>({term,index})).filter(({term})=>
        !key||[term.source,term.replacement].some(v=>v.toLowerCase().includes(key)));
    const n=filtered.length;
    if(!n)return '<p class="tip">'+(items.length?'没有找到匹配词条。':'还没有词条。可以单独添加，也可以每行一个批量粘贴。')+'</p>';
    const pos=Math.min(Math.max(0,c.offset),Math.floor((n-1)/wordPageSize)*wordPageSize);
    const rows=filtered.slice(pos,pos+wordPageSize).map(({term:t,index:i})=>{
        const attr=' data-word="'+i+'"';
        const label='第 '+(i+1)+' 条';
        const edit=btn('wordEdit','','edit','quiet square',attr+' data-kind="update" aria-label="编辑'+label+'"');
        const move=btn('wordEdit','','up','quiet square',attr+' data-kind="first" aria-label="将'+label+'移到最前" title="移到最前"'+(i?'':' disabled'));
        const remove=btn('wordEdit','','trash','quiet square',attr+' data-kind="remove" aria-label="移除'+label+'"');
        return '<div class="word-item"><small>'+(i+1)+'</small>'+wordPair(t)+'<div class="actions">'+move+edit+remove+'</div></div>';
    }).join('');
    const disabled=ok=>ok?'':'disabled';
    return rows+'<div class="spread word-pages"><small role="status">'+(pos+1)+' – '+Math.min(pos+wordPageSize,n)+' / '+n+' 项</small>'+
        '<div class="actions">'+btn('wordPage','上一页','left','chip',disabled(pos>0)+' data-step="-1"')+
        btn('wordPage','下一页','right','chip',disabled(pos+wordPageSize<n)+' data-step="1"')+'</div></div>';
}
function wordPanel(){
    if(state.private||state.locked)return '<section class="panel"><p>隐私模式下隐藏词表，不能修改或试算。</p></section>';
    const c=wordContext(),p=state.preferences,items=p.dictionaries[c.project],active=p.dictionary===c.project;
    const action=(kind,icon='',style='chip',disabled=false)=>btn('wordEdit',wordNames[kind],icon,style,'data-kind="'+kind+'" '+(disabled?'disabled':''));
    const options=Object.keys(p.dictionaries).map(k=>'<option value="'+h(k)+'"'+(k===c.project?' selected':'')+'>'+markedText(k,true)+'</option>').join('');
    return '<section id="wordPanel" class="panel stack"><div class="spread"><div><h2>项目词表</h2><small>使用中 · <bdi>'+markedText(p.dictionary)+'</bdi></small></div>'+
        '<div class="actions">'+action('new','plus')+btn('wordTest','本机试算','star','chip')+'</div></div>'+
        '<div class="word-project"><select id="dictionary" aria-label="浏览项目词表">'+options+'</select>'+
        (active?badge('当前使用','good'):action('select','check','primary chip'))+
        action('copy','copy')+action('rename','edit')+action('delete','trash','quiet chip',active)+'</div>'+
        '<div><div class="spread"><h3><bdi>'+markedText(c.project)+'</bdi> · '+items.length+' 项</h3>'+
        '<small>固定替换 '+items.filter(t=>t.replacement).length+' 项</small></div>'+
        '<small>浏览和试算不会切换项目。本机纠错使用完整规则。录音时是否传热词需另行确认，单次最多 100 项。</small></div>'+
        '<div class="word-toolbar">'+input('wordFilter',c.filter,'查找原词或替换文字','aria-label="筛选词条"  autocomplete="off" spellcheck="false"')+
        action('append','copy','chip',items.length>=500)+action('add','plus','primary chip',items.length>=500)+'</div>'+
        '<div id="wordRows">'+wordRows()+'</div></section>';
}
function paintWords(project){
    const panel=$('#wordPanel');
    if(!panel||page!=='settings'||tab!=='terms'||state.private||state.locked)return;
    wordContext(project);
    panel.outerHTML=wordPanel();
}
function wordFilter(field){
    if(!field.isConnected||!$('#wordRows')||state.private||state.locked)return;
    const c=wordContext();c.filter=field.value;c.offset=0;
    cancelGestures();$('#wordRows').innerHTML=wordRows();
}
document.addEventListener('input',e=>{if(e.target.id==='wordFilter'&&!e.isComposing)wordFilter(e.target);});
document.addEventListener('compositionend',e=>{if(e.target.id==='wordFilter')wordFilter(e.target);});
function validSheet(c){
    return wordSheet===c&&c.project===wordBrowser?.project&&c.view===activeView&&c.rev===state.revision&&
        c.ctx===contextVersion&&page==='settings'&&tab==='terms'&&!state.locked&&!state.private&&
        document.hasFocus()&&!document.hidden&&!!$('#wordSheet')&&dom.dialog.open;
}
function retireWordToken(c){
    clearTimeout(c.timer);
    const token=c.token;c.token=null;
    if(token)api('dictionary_drop',{token}).catch(()=>{});
}
function discardWords(){
    const c=wordSheet;wordSheet=null;
    if(!c)return;
    retireWordToken(c);
    $('#wordSheet')?.replaceChildren();
}
function wordBase(){
    const ctx=wordContext();
    return {project:ctx.project,rev:state.revision,view:activeView,ctx:contextVersion,round:0};
}
function wordEditor(c){
    const kind=c.kind,draft=c.edit;
    let body='<small>当前查看 · <bdi>'+markedText(c.project)+'</bdi></small>';
    const attr=' autocomplete="off" spellcheck="false"';
    if(['new','copy','rename'].includes(kind)){
        body+=field(kind==='copy'?'新词表名称':'项目名称',input('wordName',draft.name,'例如，移动应用',attr))+
            '<small>限 90 字节。新建和复制后仍使用原来的词表。</small>';
    }else if(kind==='append'){
        body+=field('每行一个原词，固定纠错可写成「原词 => 新词」',
            area('terms',draft.lines,'MoteShift\n轻摇 => 轻遥','rows="7" '+attr))+
            '<small>一次最多 64 KiB，词表共 500 条。原词含有 => 时请用「添加词条」。遇到重复原词将整批停止。</small>';
    }else{
        body+=field('原词',input('wordSource',draft.term.source,'识别时可能出现的文字',attr))+
            field('替换文字（选填）',input('wordReplacement',draft.term.replacement,'留空时仅作为热词',attr))+
            '<small>原词最多 120 字节，替换文字最多 180 字节。大小写不同的原词分开处理。</small>';
    }
    confirmDialog(wordNames[kind],'<div class="stack" id="wordSheet"><div class="stack" id="wordEntry">'+body+'</div></div>','预览变化',()=>{
        if(!validSheet(c))throw Error('编辑已失效');
        if($('#wordName'))draft.name=$('#wordName').value;
        else if($('#terms'))draft.lines=$('#terms').value;
        else draft.term={source:$('#wordSource').value,replacement:$('#wordReplacement').value};
        const bytes=v=>new TextEncoder().encode(v).length;
        if(draft.lines!==undefined&&bytes(draft.lines)>65536)throw Error('整批超过 64 KiB，未提交任何词条，请拆分后重试');
        if(draft.name!==undefined&&bytes(draft.name)>90)throw Error('名称超过 90 字节，请缩短');
        if(draft.term&&(bytes(draft.term.source)>120||bytes(draft.term.replacement)>180))throw Error('原词限 120 字节，替换限 180 字节，请缩短后再试');
        return previewWords(c);
    });
}
function beginWords(b){
    if(!b.isConnected||wordSaving||dom.dialog.open||state.private||state.locked||!$('#wordPanel'))return;
    const kind=b.dataset.kind;
    if(!Object.hasOwn(wordNames,kind))return;
    const c={...wordBase(),kind};
    const index=Number(b.dataset.word);
    const previous=state.preferences.dictionaries[c.project][index];
    c.edit={kind};
    if(['update','remove','first'].includes(kind)){
        if(!previous)throw Error('词条已变化，请重新选择');
        Object.assign(c.edit,{index,previous});
    }
    if(['add','update'].includes(kind))c.edit.term=previous?{...previous}:{source:'',replacement:''};
    if(['new','rename','copy'].includes(kind))c.edit.name=kind==='rename'?c.project:'';
    if(kind==='append')c.edit.lines='';
    wordSheet=c;
    c.editable=['update','append','new','rename','add','copy'].includes(kind);
    if(c.editable){wordEditor(c);return;}
    confirmDialog(wordNames[kind],'<div id="wordSheet" role="status">正在核对本机词表…</div>',null,null);
    return previewWords(c);
}

function formSnapshot(){
    return JSON.stringify($$('#wordSheet input,#wordSheet textarea').map(el=>[el.id,el.value]));
}
function matchesWords(c,review){
    if(!review||review.source!==c.project||review.kind!==c.kind||review.used!==state.preferences.dictionary||
        !Array.isArray(review.rows)||review.rows.length>500||review.before!==state.preferences.dictionaries[c.project]?.length)return false;
    if(c.edit.name!==undefined&&review.name!==c.edit.name)return false;
    if(c.edit.term&&(review.rows.length!==1||review.rows[0].source!==c.edit.term.source||review.rows[0].replacement!==c.edit.term.replacement))return false;
    if(c.edit.index!==undefined&&c.edit.index!==review.from)return false;
    return true;
}
async function previewWords(c){
    if(!validSheet(c)||wordSaving)return;
    const prior=formSnapshot(),round=++c.round,started=performance.now();
    const p=await api('dictionary_review',{revision:c.rev,project:c.project,edit:c.edit});
    if(!validSheet(c)||round!==c.round||prior!==formSnapshot()){
        if(p.token)api('dictionary_drop',{token:p.token}).catch(()=>{});
        if(validSheet(c))throw Error('输入已修改，请重新预览');
        return;
    }
    if(p.issue)throw Error((p.issue.line?'第 '+p.issue.line+' 行 · ':'')+p.issue.message);
    const d=p.review;
    if(!p.token||p.revision!==c.rev||!Number.isInteger(p.remaining)||p.remaining>90000||
        p.remaining<=performance.now()-started||!matchesWords(c,d)){
        if(p.token)api('dictionary_drop',{token:p.token}).catch(()=>{});
        throw Error('预览内容已变化，请重新核对');
    }
    c.token=p.token;c.until=started+p.remaining;
    const project=d.name||d.source;
    const heading=c.kind==='delete'?'移除「'+markedText(d.source)+'」的全部 '+d.before+' 条记录':
        c.kind==='select'?'启用「'+markedText(project)+'」':
        ['new','copy','rename'].includes(c.kind)?wordNames[c.kind]+' · '+markedText(project):
        '<bdi>'+markedText(project)+'</bdi> · '+d.before+' 项 → '+d.after+' 项';
    const list=d.rows.map((v,i)=>'<div class="word-item"><small>'+(c.kind==='first'?1:c.kind==='update'?d.from+1:d.before+i+1)+'</small>'+wordPair(v)+'</div>').join('');
    const content='<div class="stack" id="wordProof"><h3>'+heading+'</h3>'+
        (['rename','copy'].includes(c.kind)?'<p>原项目 · '+markedText(c.project)+'，含 '+d.before+' 个词条。</p>':'')+
        (d.old?'<div><small>原来的第 '+(d.from+1)+' 项</small>'+wordPair(d.old)+'</div>':'')+
        (c.kind==='first'?'<p>把原来的第 '+(d.from+1)+' 项提到第一项，其余条目顺序不变。</p>':'')+
        (list?'<div class="word-review">'+list+'</div>':'')+
        '<div class="tip">保存后使用「'+markedText(d.active)+'」。只更改本机词表，不改草稿，不提交热词。</div></div>';
    confirmDialog('确认'+wordNames[c.kind],'<div id="wordSheet" class="stack">'+content+
        (c.editable?btn('wordBack','返回修改','left','chip'):'')+'</div>',c.kind==='delete'?'删除这个词表':c.kind==='remove'?'移除这一项':'确认保存',async()=>{
        if(!validSheet(c)||!c.token||wordSaving||performance.now()>=c.until||
            $('#wordProof')?.innerHTML!==shown||!matchesWords(c,d))throw Error('请重新预览变更');
        wordSaving=true;
        const token=c.token;c.token=null;clearTimeout(c.timer);
        try{
            const saved=await api('dictionary_save',{token,confirmed:true,revision:c.rev,review:d});
            if(!validSheet(c)){
                await syncWords(c.rev);
                return;
            }
            if(saved.revision!==c.rev+1||saved.preferences?.dictionary!==d.active||
               (d.name?saved.preferences.dictionaries[d.name]?.length!==d.after:Object.hasOwn(saved.preferences.dictionaries,c.project))){
                throw Error('保存结果已改变，请重新核对');
            }
            if(!readWords(saved,c.rev))throw Error('设置已变化，请重新检查');
            paintWords(d.name||d.active);
            lastFocus=$('#dictionary');
            notify('已保存 · 正在使用「'+d.active+'」');
        }catch(e){
            api('dictionary_drop',{token}).catch(()=>{});
            const unchanged=await syncWords(c.rev);
            if(unchanged&&validSheet(c)&&c.editable){
                wordEditor(c);$('#modalError').textContent=e.message;
            }else{
                if(wordSheet===c&&dom.dialog.open)dismiss();
                if(c.ctx===contextVersion&&!state.private&&!state.locked)notify(e.message,true);
            }
        }finally{wordSaving=false;}
    },['delete','remove'].includes(c.kind));
    const shown=$('#wordProof').innerHTML;
    dom.dialog.querySelector('[data-action=dismiss]')?.focus();
    c.timer=setTimeout(()=>{
        if(wordSheet!==c||!c.token)return;
        if(c.editable&&validSheet(c)){retireWordToken(c);wordEditor(c);}
        else dismiss();
        notify('预览已到期，请重新核对');
    },Math.max(0,c.until-performance.now()));
}
function readWords(next,rev){
    if(!next||next.locked||next.private||state.private||state.locked||state.revision!==rev||next.revision!==rev+1)return false;
    const without=p=>JSON.stringify({...p,dictionaries:{},dictionary:''});
    if(without(next.preferences)!==without(state.preferences))return false;
    state.preferences=next.preferences;state.revision=next.revision;state.recognizerPoint=next.recognizerPoint;
    wordBrowser=null;
    return true;
}
let pendingWords=null;
async function syncWords(rev){
    pendingWords=rev;
    if(state.private||state.locked||!document.hasFocus()||document.hidden)return;
    const ctx=contextVersion;
    const latest=await api('snapshot').catch(()=>null);
    if(ctx!==contextVersion||!document.hasFocus()||pendingWords!==rev)return;
    pendingWords=null;
    if(latest?.revision===state.revision)return latest.revision===rev&&!latest.locked&&!latest.private;
    if(readWords(latest,rev))paintWords();
    else notify('本机设置已变化，请在主页重新检查',true);
}
function tryWords(b){
    if(!b.isConnected||state.locked||state.private||dom.dialog.open)return;
    const c=wordBase();wordSheet=c;
    const body='<div class="stack" id="wordSheet"><p>试用「'+markedText(c.project)+'」。仅处理下方文字，不改动草稿或词表。</p>'+
        field('示例文字',area('wordSample','轻摇使用 git。保留 `git status` 和 src/git/main.rs。','','rows="4"  spellcheck="false"'))+
        btn('wordSimulate','在本机试算','star','primary')+'<div id="wordResult" role="status" class="stack"></div></div>';
    confirmDialog('本机试算',body,null,null);
    $('#wordSample').addEventListener('input',()=>{c.round++;$('#wordResult').replaceChildren();});
}
function wordActions(){
    return {
        wordEdit:beginWords,wordTest:tryWords,
        wordBack:b=>{
            const c=wordSheet;
            if(!c||!b.isConnected||!validSheet(c)||!c.editable||wordSaving||!c.token)return;
            retireWordToken(c);wordEditor(c);
        },
        wordPage:b=>{
            if(!b.isConnected||b.disabled||!$('#wordRows'))return;
            const c=wordContext();c.offset+=wordPageSize*Number(b.dataset.step);
            cancelGestures();$('#wordRows').innerHTML=wordRows();
            $('#wordRows [data-kind=update]')?.focus();
        },
        wordSimulate:async b=>{
            const c=wordSheet;
            if(!c||!validSheet(c)||!b.isConnected||!$('#wordSample'))return;
            const round=++c.round,sample=$('#wordSample').value;
            if(new TextEncoder().encode(sample).length>16384)throw Error('示例最多 16 KiB，请缩短内容');
            const data=await api('dictionary_sample',{project:c.project,revision:c.rev,sample});
            if(!validSheet(c)||c.round!==round||!b.isConnected||sample!==$('#wordSample').value||data.project!==c.project)return;
            $('#wordResult').innerHTML='<h3>'+(sample===data.text?'未发生替换':'试算结果')+'</h3>'+
                '<div class="tip limit">'+markedText(data.text)+'</div>'+
                (data.changes?.length?'<small>请留意 · '+h(data.changes.map(v=>v.label).join('、'))+'</small>':'');
            $('#wordResult').scrollIntoView({block:'nearest'});
        }
    };
}
document.addEventListener('visibilitychange',()=>{
    if(document.hidden&&wordSheet){discardWords();dismiss();}
    if(!document.hidden&&pendingWords!=null)syncWords(pendingWords).catch(report);
});
window.addEventListener('focus',()=>{
    if(wordSheet&&$('#wordEntry')&&!wordSheet.token&&dom.dialog.open&&!state.locked&&!state.private&&
        state.revision===wordSheet.rev&&wordSheet.view===activeView){
        wordSheet.ctx=contextVersion;wordSheet.round++;
    }
    if(pendingWords!=null)syncWords(pendingWords).catch(report);});
