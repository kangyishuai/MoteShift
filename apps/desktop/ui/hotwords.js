// No automatic vocabulary. This is an ephemeral, per-service, per-take
// choice. Replacement values never enter the review or voice request.
let hotwordMenu=null;
const hintPageSize=10;
const wordField=service=>service.mapping?.hints||'hotwords';
function eligibleWord(w){
    return typeof w==='string'&&w.length>0&&w.trim()===w&&
        !/[,\u0000-\u001f\u007f-\u009f\u00ad\u061c\u180e\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff]/u.test(w);
}
function hotwordOption(service){
    const p=state.preferences;
    const count=p.dictionaries[p.dictionary]?.length||0;
    if(!count)return '';
    if(!['prompt','hotwords'].includes(wordField(service)))return '<small>此服务不发送词表。</small>';
    return '<div class="hotword-section"><label class="toggle"><span>本次附带热词 · <bdi>'+markedText(p.dictionary)+'</bdi></span>'+
        '<input type="checkbox" id="sendTerms"></label><small>从 '+count+' 项中选，最多 100 项。只发送原词，不发送本机替换文字。</small>'+
        '<div id="hintChoices" hidden></div></div>';
}
function hintLive(c){
    return c&&c===hotwordMenu&&document.hasFocus()&&!document.hidden&&!c.stale()&&
        dom.dialog.open&&c.root.isConnected&&$('#hintChoices')===c.root&&$('#sendTerms')?.checked&&
        c.project===state.preferences.dictionary&&c.service.id===c.serviceId()&&!c.sent;
}
function retireHintProof(c){
    c.request++;clearTimeout(c.timer);
    const token=c.proof?.token;c.proof=null;
    if(token)api('hotwords_drop',{token}).catch(()=>{});
}
function clearWordConsent(){
    const c=hotwordMenu;
    hotwordMenu=null;
    if(!c)return;
    retireHintProof(c);c.picks.clear();
    c.root.replaceChildren();
}
function closeHintPanel(){
    if(!hotwordMenu)return;
    clearWordConsent();if(dom.dialog.open){closeComputer();dismiss();}
}
document.addEventListener('visibilitychange',()=>{if(document.hidden)closeHintPanel();});
function chosenWords(c){
    const ids=[...c.picks].sort((a,b)=>a-b);
    const words=ids.map(n=>c.words[n]);
    const bytes=new TextEncoder().encode(words.join(',')).length;
    return {ids,words,bytes,valid:words.length>0&&words.length<=100&&bytes<=8192&&words.every(eligibleWord)};
}
function hintMatches(c){
    const key=c.filter.trim().toLowerCase();
    return c.words.flatMap((source,index)=>!key||source.toLowerCase().includes(key)?[index]:[]);
}
function showHintTotals(c){
    const {ids,bytes,valid}=chosenWords(c);
    const label=$('#hotwordCount');
    label.textContent='已选 '+ids.length+' / 100 项 · '+bytes+' / 8192 字节';
    label.classList.toggle('badtext',bytes>8192||ids.length>100);
    $('#checkHotwords').disabled=!valid||c.waiting;
    const all=$('#selectMatching');
    const matches=hintMatches(c).filter(i=>eligibleWord(c.words[i]));
    const combined=new Set([...c.picks,...matches]);
    all.disabled=!matches.length||combined.size>100||!chosenWords({...c,picks:combined}).valid;
    all.textContent=c.filter?'选中匹配的可用词':'全选可用词';
    for(const b of $$('[data-hint-index]')){
        const i=Number(b.dataset.hintIndex);
        b.checked=c.picks.has(i);
        b.disabled=!eligibleWord(c.words[i])||!b.checked&&ids.length>=100;
    }
}
function showHintRows(c){
    const indices=hintMatches(c),n=indices.length;
    const shown=indices.slice(c.offset,c.offset+hintPageSize);
    const list=shown.map(i=>{
        const w=c.words[i],enabled=eligibleWord(w);
        return '<label class="peer-check"><input type="checkbox" data-hint-index="'+i+'"'+(enabled?'':' disabled')+'>'+
            '<span><small>'+(i+1)+'</small><bdi>'+markedText(w)+'</bdi>'+(!enabled?' <small>仅本机</small>':'')+'</span></label>';
    }).join('');
    $('#hintRows').innerHTML=list||'<small>没有匹配的热词。</small>';
    $('#hintPaging').innerHTML=n>hintPageSize?btn('hintPrevious','','left','quiet chip','aria-label="上一页" '+(c.offset?'':'disabled'))+
        '<small>'+(c.offset+1)+' – '+(c.offset+shown.length)+' / '+n+'</small>'+
        btn('hintNext','','right','quiet chip','aria-label="下一页" '+(c.offset+hintPageSize<n?'':'disabled')):'';
    showHintTotals(c);
}
function showHintSelector(c){
    retireHintProof(c);c.waiting=false;
    c.accept.disabled=true;c.root.hidden=false;
    c.root.innerHTML='<div class="hint-step">'+input('hotwordSearch',c.filter,'搜索当前项目的原词','aria-label="筛选热词" maxlength="120" autocomplete="off" spellcheck="false"')+
        '<div class="spread"><div class="actions">'+btn('hintAll','全选可用词','','chip','id="selectMatching"')+
        btn('hintClear','清空','','chip quiet')+'</div><div id="hintPaging" class="actions"></div></div>'+
        '<div id="hintRows"></div><small>含英文逗号、首尾空白或隐藏字符的原词仅在本机使用。超过上限请缩小选择范围。</small>'+
        '<div class="spread"><small role="status" id="hotwordCount"></small>'+btn('hintPreview','核对所选热词','right','chip','id="checkHotwords" disabled')+'</div></div>';
    showHintRows(c);
    $('#hotwordSearch').addEventListener('input',e=>{
        if(!hintLive(c))return;
        c.filter=e.target.value;c.offset=0;showHintRows(c);
    });
    $('#hintRows').addEventListener('change',e=>{
        if(!hintLive(c)||!e.target.matches('[data-hint-index]'))return;
        retireHintProof(c);c.waiting=false;
        const i=Number(e.target.dataset.hintIndex);
        if(e.target.checked&&eligibleWord(c.words[i])&&c.picks.size<100)c.picks.add(i);else c.picks.delete(i);
        showHintTotals(c);
    });
}
function bindHotwords(service,getTarget,serviceId,stale){
    clearWordConsent();
    const accept=dom.dialog.querySelector('[data-action=accept]'),toggle=$('#sendTerms');
    accept.disabled=false;
    if(!toggle)return;
    const p=state.preferences;
    const c={view:activeView,project:p.dictionary,words:p.dictionaries[p.dictionary].map(t=>t.source),
        service,getTarget,serviceId,stale,root:$('#hintChoices'),accept,request:0,picks:new Set(),offset:0,filter:'',sent:false};
    hotwordMenu=c;
    toggle.addEventListener('change',()=>{
        if(c!==hotwordMenu||c.sent)return;
        c.picks.clear();c.filter='';c.offset=0;
        if(toggle.checked)showHintSelector(c);
        else{
            retireHintProof(c);c.root.replaceChildren();c.root.hidden=true;c.accept.disabled=false;
        }
    });
}
function matchesTake(a,b){
    return ['type','job','attempt','revision','destination','service','input','inputName','list','tap'].every(k=>(a?.[k]??null)===(b?.[k]??null));
}
function matchesHints(c,proof,take){
    const selected=chosenWords(c),p=proof?.review;
    return selected.valid&&typeof proof?.token==='string'&&/^[a-f0-9]{32}$/.test(proof.token)&&p&&
        matchesTake(take,p.take)&&p.project===c.project&&JSON.stringify(p.service)===JSON.stringify(c.service)&&
        p.field===wordField(c.service)&&p.bytes===selected.bytes&&JSON.stringify(p.indices)===JSON.stringify(selected.ids)&&
        JSON.stringify(p.words)===JSON.stringify(selected.words);
}
async function previewHints(c){
    if(!hintLive(c)||c.waiting||c.proof)return;
    const selected=chosenWords(c),take=c.getTarget();
    if(!selected.valid)throw Error('请核对热词数量和长度');
    const began=performance.now(),request=++c.request;
    c.waiting=true;showHintTotals(c);
    let proof;
    try{proof=await api('hotwords_preview',{take,indices:selected.ids,project:c.project});}
    catch(e){if(hintLive(c)&&request===c.request)throw e;return;}
    finally{if(c===hotwordMenu&&request===c.request){c.waiting=false;if($('#hotwordCount'))showHintTotals(c);}}
    const remaining=proof?.remaining;
    if(!hintLive(c)||c.request!==request||!Number.isInteger(remaining)||remaining<=performance.now()-began||
        remaining>60000||!matchesHints(c,proof,take)){
        if(proof?.token)api('hotwords_drop',{token:proof.token}).catch(()=>{});
        if(hintLive(c)&&c.request===request)throw Error('热词、片段或服务已变化，请重新核对');
        return;
    }
    c.proof=proof;c.until=began+remaining;
    const p=proof.review;
    c.root.innerHTML='<div class="hint-step"><div id="hintProof" role="group" aria-label="核对本次发送的热词" tabindex="-1"><b>本次发送 '+p.words.length+' 个原词</b>'+
        '<p class="small">'+markedText(c.service.name)+' · '+markedText(p.project)+' · 字段 '+h(p.field)+' · '+p.bytes+' 字节</p><small>'+h(c.service.url)+'</small>'+
        '<div class="hint-values">'+p.words.map(w=>'<bdi>'+markedText(w)+'</bdi>').join('')+'</div></div>'+
        peerGrant('hintChecked','已核对服务与全部原词，允许本次随录音提交')+
        btn('hintRevise','返回调整','left','chip')+'</div>';
    c.shown=$('#hintProof').innerHTML;
    $('#hintChecked').addEventListener('change',e=>{if(hintLive(c))c.accept.disabled=!e.target.checked;});
    $('#hintProof').focus({preventScroll:true});
    $('#hintProof').scrollIntoView({block:'start'});
    c.timer=setTimeout(()=>{
        if(hotwordMenu===c&&c.proof===proof&&!c.sent){
            showHintSelector(c);notify('热词确认已过期，请重新核对');
        }
    },Math.max(0,c.until-performance.now()));
}
function approveHotwords(take){
    const c=hotwordMenu;
    if(!$('#sendTerms')?.checked){
        if(c?.proof||c?.picks.size)throw Error('请重新选择本次是否发送热词');
        return {terms:false};
    }
    if(!hintLive(c)||performance.now()>=c.until||!$('#hintChecked')?.checked||
       $('#hintProof')?.innerHTML!==c.shown||!matchesHints(c,c.proof,take))throw Error('请重新核对热词和收件服务');
    c.sent=true;
    return {terms:true,wordReview:{token:c.proof.token,review:c.proof.review}};
}
function hintActions(){
    const step=(b,d)=>{const c=hotwordMenu;if(!b.isConnected||!hintLive(c))return;c.offset+=d*hintPageSize;showHintRows(c);$('#hintRows input:not(:disabled)')?.focus();};
    return {
        hintPrevious:b=>step(b,-1),hintNext:b=>step(b,1),
        hintClear:b=>{const c=hotwordMenu;if(!b.isConnected||!hintLive(c))return;retireHintProof(c);c.picks.clear();c.waiting=false;showHintTotals(c);},
        hintAll:b=>{
            const c=hotwordMenu;if(!b.isConnected||b.disabled||!hintLive(c))return;
            retireHintProof(c);c.waiting=false;
            for(const i of hintMatches(c))if(eligibleWord(c.words[i]))c.picks.add(i);
            showHintTotals(c);
        },
        hintPreview:b=>{if(b.isConnected)return previewHints(hotwordMenu);},
        hintRevise:b=>{if(b.isConnected&&hintLive(hotwordMenu))showHintSelector(hotwordMenu);}
    };
}
