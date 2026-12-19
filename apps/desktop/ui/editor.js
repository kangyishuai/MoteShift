// Explicit local handoff. The copied code contains no draft text. It gets
// cleared from the sheet before contacting the one approved endpoint.
let editorShare=null,editorSequence=0;
const EDITOR_PROOF=/^MS1-([1-9][0-9]{3,4})-([0-9a-f]{32})-([0-9a-f]{32})$/;
function validCode(value){
    const parts=EDITOR_PROOF.exec(value);
    return !!parts&&Number(parts[1])>=1024&&Number(parts[1])<=65535&&parts[2]!==parts[3];
}
function releaseEditor(token){
    api('editor_drop',{token}).catch(()=>notify('请在 VS Code 中核对接收状态',true));
}
function clearEditorShare(){
    const active=editorShare;
    editorShare=null;editorSequence++;
    if($('#editorCode'))$('#editorCode').value='';
    if(!active)return;
    clearTimeout(active.timer);
    releaseEditor(active.token);
    if(active.stage==='sent')notify('已请求停止。文字可能已到达，请先在原编辑器核对。',true);
}
function rejectShare(c,message){
    if(editorShare!==c)return;
    const sent=c.stage==='sent';
    clearEditorShare();dismiss();
    if(!sent)notify(message||'编辑器交付已停止，保留原稿。',true);
}
function editorValid(c){
    return editorShare===c&&c.same()&&performance.now()<c.until&&dom.dialog.open;
}
function limitEditor(c,cutoff){
    c.until=Math.min(c.until,cutoff);
    clearTimeout(c.timer);
    c.timer=setTimeout(()=>rejectShare(c,'接收或核对时间已过，请从原位置重新准备'),Math.max(0,c.until-performance.now()));
}
function editorInfo(target){
    return '<section class="tip edit-target"><div class="line">'+icon('note',18)+'<strong dir="auto">'+h(target.name)+'</strong></div>'+
        '<p class="small">第 '+h(target.line)+' 行 · 第 '+h(target.column)+' 列 · 版本 '+h(target.version)+'</p></section>';
}
function matchEditor(c,p){
    const span=c.span,t=p.location;
    return p.token===c.token&&typeof p.body==='string'&&p.body.replace(/\r\n?/g,'\n')===span.text&&
        span.start===p.span?.start&&span.end===p.span.end&&span.selected===p.span.selected&&
        span.edit===p.span.edit&&span.revision===p.span.revision&&
        typeof t?.name==='string'&&!!t.name&&[t.line,t.column,t.version].every(i=>Number.isSafeInteger(i)&&i>0)&&
        Number.isFinite(p.remaining)&&p.remaining>0&&p.remaining<=90000;
}
async function offerEditor(){
    if(!state.monitored)throw Error('请先在通用设置检查会话保护');
    const span=editorSpan(),view=activeView,ctx=contextVersion,sequence=++editorSequence,started=performance.now();
    const same=()=>page==='voice'&&view===activeView&&ctx===contextVersion&&editorSequence===sequence&&
        !state.private&&!state.locked&&state.monitored&&!document.hidden&&document.hasFocus()&&sameSpan(span)&&
        !peerActive()&&!voiceStatus.group&&!voiceStatus.destination?.bound&&voiceStatus.phase==='idle';
    if(editorShare||!same())throw Error('请在本机先结束其他操作，再核对选区');
    const preview=await api('editor_begin',{span});
    if(!same()||dom.dialog.open||!preview?.token||!Number.isFinite(preview.remaining)||preview.remaining<=0||preview.remaining>90000){
        if(preview?.token)releaseEditor(preview.token);return;
    }
    const c={span,same,stage:'code',token:preview.token,until:started+preview.remaining};
    editorShare=c;
    limitEditor(c,c.until);
    confirmDialog('交给本机 VS Code','<section id="editorShare"><p>先在可信工作区的 .txt 或 Markdown 文件里放好光标，运行轻遥扩展的「在当前光标准备接收」。</p>'+
        field('粘贴本次接收码',input('editorCode','','MS1-…','type="password" autocomplete="off" spellcheck="false" maxlength="80"'))+
        '<p class="small">只连接本机 127.0.0.1。先核对文件名、版本和位置，此时不发草稿。接收码可能被其他应用读取，只使用自己刚生成的码。</p>'+
        '<p class="small">轻遥不会安装扩展。若尚未准备好，请先取消，草稿会保留。</p></section>',
        '核对位置',async()=>{
            if(!editorValid(c)||c.stage!=='code'){rejectShare(c);return;}
            const input=$('#editorCode'),code=input.value.trim();
            if(!validCode(code))throw Error('接收码不完整，请从原编辑器重新复制');
            input.value='';c.stage='connecting';c.since=performance.now();
            confirmDialog('核对编辑器','<p role="status">正在核对本机接收位置。尚未交付文字。</p>',null,null,false,'editor');
            try{await api('editor_connect',{span,token:c.token,code,confirmed:true});}
            catch(error){rejectShare(c,error.message);}
        },false,'editor');
}
function editorNotice(p){
    const c=editorShare;
    if(!c||p.token!==c.token)return;
    if(!editorValid(c)){rejectShare(c);return;}
    if(p.type==='editorDone'){
        const staged=c.stage==='sent'&&p.state==='staged';
        const unsure=p.state!=='notSent'&&!staged;
        clearTimeout(c.timer);editorShare=null;editorSequence++;
        dismiss();
        if(staged)notify('文字已到编辑器待核对区。请回 VS Code 预览并确认插入。');
        else notify(unsure?'未收到完整回执，请先在原编辑器核对。不会自动重发。':'没有交付文字。请确认接收码、光标和有效期，原稿已保留。',true);
        return;
    }
    if(c.stage!=='connecting'||!matchEditor(c,p)){rejectShare(c,'位置或内容不一致，未交付文字');return;}
    c.stage='review';
    limitEditor(c,c.since+p.remaining);
    if(!editorValid(c)){rejectShare(c);return;}
    confirmDialog('核对编辑器和文字','<section id="editorShare">'+editorInfo(p.location)+
        '<b>'+(c.span.selected?'仅交付下方选区':'将交付整份草稿')+'</b>'+pagingControls()+
        '<p class="queue-body" id="reviewVersions" dir="auto">'+markedText(p.body)+'</p>'+
        '<p class="small">经本机回环明文传给持码程序。接收码不能证明程序身份。请核对来源和光标，敏感内容请勿交付。</p>'+
        '<label class="peer-check"><input id="editorChecked" type="checkbox">已核对位置和文字，允许交给编辑器预览</label></section>'+
        '<p class="small">回到编辑器后还需要确认插入。不会自动保存、按回车或执行命令。</p>',
        '交付预览',async()=>{
            if(!editorValid(c)||c.stage!=='review'||!$('#editorChecked')?.checked){rejectShare(c);return;}
            c.stage='sent';
            confirmDialog('等待接收回执','<p>正在交付当前片段。关闭会停止未送出的部分，已交付的文字无法收回。</p>',null,null,false,'editor');
            try{await api('editor_send',{span:c.span,location:p.location,expected:p.body,token:c.token,checked:true,confirmed:true});}
            catch(error){rejectShare(c,error.message);}
        },true,'editor');
    bindPaging();
    const accept=dom.dialog.querySelector('[data-action=accept]');
    accept.disabled=true;
    $('#editorChecked').addEventListener('change',e=>{accept.disabled=!e.target.checked;});
}
document.addEventListener('visibilitychange',()=>{
    if(editorShare&&document.hidden)rejectShare(editorShare);
});
