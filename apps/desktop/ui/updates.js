// No remote release prose, command or URL is used as application content.
let updateReview=null,updateTimer,updateAttempt=0;
function stopVersionCheck(){
    clearTimeout(updateTimer);
    const token=updateReview;
    updateReview=null;
    if(token)api('update_drop',{token}).catch(()=>{});
}
function developmentLabel(build,platform){
    const arch=platform==='macos'?'aarch64':platform==='windows'?'x86_64':null;
    if(!arch||build?.platform!==platform||build.arch!==arch||!['debug','release'].includes(build.profile))
        return '构建信息未核对';
    const chip=arch==='aarch64'?'Mac arm64':'Windows x64';
    const mode=build.profile==='debug'?'调试版':'优化版';
    const id=build.source;
    const source=typeof id==='string'&&[40,64].includes(id.length)&&!(/[^0-9a-f]/.test(id))?
        '提交 '+id.slice(0,12):typeof id==='string'&&id.length===18&&/^local-[0-9a-f]{12}$/.test(id)?
        '本地编号 '+id.slice(6):'本地源码 · 未标注提交';
    return [source,chip,mode].join(' · ');
}
function runningBuild(){
    if(state.locked||state.private||state.version!=='0.0.0')return '';
    return '<p class="small running-build"><b>当前开发包</b> · '+h(developmentLabel(state.build,state.platform))+'</p>';
}
function versionPanel(){
    const here=state.version==='0.0.0'?'开发构建 · 0.0.0':'v'+state.version;
    const online=!state.private&&state.preferences.boundary==='cloud';
    const caption=state.private?'隐私模式下暂停版本核对':online?'仅在你确认时查询公开稳定版':'当前处理范围不允许外网查询，可在本机核对安装包';
    return '<section class="panel"><div class="spread"><h2>版本与更新</h2>'+badge(here)+'</div>'+runningBuild()+
        '<p class="small">'+h(caption)+'。轻遥不会自动下载或安装。</p><div class="actions">'+
        btn('updateOnline','检查更新','refresh','',online?'':'disabled')+
        btn('updateLocal','核对本地安装包','folder','',state.private?'disabled':'')+'</div></section>';
}
const releaseCaution='<p class="alert">文件相符只说明内容与所给摘要一致。还须核对发布者签名、系统提示和恢复说明。未确认来源时不要打开安装包。</p>';
function localVersionForm(version='',digest=''){
    if(state.private||state.locked)return;
    confirmDialog('核对本地安装包',
        '<p class="small">从可信的正式发布记录取得稳定版号和 SHA-256。电脑上已有安装包时再继续。轻遥不会上传文件或运行安装包。请先把文件下载到本机普通目录，避开云盘占位文件。</p>'+
        field('稳定版号',input('stableVersion',version,'例如 1.2.3','maxlength="64" autocomplete="off" spellcheck="false"'))+
        field('SHA-256',input('stableDigest',digest,'64 位十六进制摘要','maxlength="64" autocomplete="off" spellcheck="false"'))+
        '<p class="small">选中时记录文件身份，确认后才读取内容。保留原名，最大 2 GiB。'+(state.platform==='macos'?'Mac 支持 DMG 和 PKG。':'Windows 支持 MSIX、MSI 和 EXE。')+'</p>',
        '选择文件',async()=>{
            const data={choose:true,version:$('#stableVersion').value.trim(),digest:$('#stableDigest').value.trim()};
            if(!/^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(data.version)||data.version==='0.0.0'||!/^[a-f0-9]{64}$/i.test(data.digest))
                throw Error('请核对版本号和 64 位文件摘要');
            dismiss();
            await prepareVersion('local',data);
        });
}
function expireVersion(token,seconds){
    clearTimeout(updateTimer);
    updateTimer=setTimeout(()=>{
        if(token===updateReview){
            stopVersionCheck();dismiss();notify('本次核对已到期，未更改当前版本');
        }
    },seconds*1000);
}
async function prepareVersion(kind,extra={}){
    if(state.private||state.locked||!document.hasFocus()||dom.dialog.open)return;
    const view=activeView,revision=state.revision,attempt=++updateAttempt;
    const current=state.version,online=kind==='online';
    const invalid=()=>view!==activeView||state.revision!==revision||state.locked||state.private||
        !document.hasFocus()||page!=='settings'||tab!=='data'||attempt!==updateAttempt;
    let selection;
    if(!online){
        const candidate=await api('update_choose',{choose:true,current,revision,...extra});
        if(candidate.cancelled)return;
        selection=candidate.selection;
        // Wait for the main window to regain focus after a native picker.
        for(let n=0;n<40&&!document.hasFocus();n++)await new Promise(resolve=>setTimeout(resolve,50));
        if(invalid()||dom.dialog.open){
            await api('update_drop',{token:selection});
            throw Error('请回到轻遥再重新选择文件');
        }
    }
    const result=await api('update_prepare',{kind,current,revision,selection});
    if(result.cancelled)return;
    const {token,details}=result;
    if(invalid()||dom.dialog.open||details.kind!==kind){
        await api('update_drop',{token});return;
    }
    updateReview=token;
    expireVersion(token,90);
    const info=online?'<p>只向 GitHub 请求一次轻遥的公开稳定版信息。不会发送当前版本、凭据、草稿、设备或会话资料。</p>'+
        '<code class="sample-note">api.github.com/repos/kangyishuai/MoteShift/releases/latest</code>'+
        '<p class="small">GitHub 能看到来源 IP 和应用标识。查询不会下载附件。已送出的请求无法撤回。</p>':
        '<p>只读核对下列本机文件，不运行安装包。</p><div class="panel inset"><b>'+h(details.name)+'</b>'+
        '<p class="small">比对 SHA-256</p><code class="sample-note">'+h(details.expected.sha256)+'</code></div>'+releaseCaution;
    confirmDialog(online?'查询公开稳定版':'确认核对文件',info,online?'查询一次':'开始核对',async()=>{
        if(invalid()||token!==updateReview)throw Error('本次确认已失效');
        const pending=api('update_confirm',{token,kind,confirmed:true});
        confirmDialog(online?'正在查询版本':'正在核对文件','<p id="checkingVersion" role="status">关闭本窗口即可停止。当前程序和设置保持不变。</p>',null,null);
        expireVersion(token,60);
        try{await pending;}catch(error){
            if(token===updateReview){stopVersionCheck();dismiss();throw error;}
        }
    });
}
function checkReply(result){
    if(!updateReview||result.token!==updateReview||!$('#checkingVersion')||!dom.dialog.open||
        state.private||state.locked||page!=='settings'||tab!=='data'||!document.hasFocus())return;
    updateReview=null;
    clearTimeout(updateTimer);
    if(result.error){confirmDialog('未完成核对','<p>'+h(result.error)+'</p>',null,null);return;}
    const data=result.data;
    if(data.kind==='local'){
        confirmDialog('文件摘要相符','<b>v'+h(data.expected.version)+' · '+h(data.bytes)+' 字节</b><code class="sample-note">'+h(data.expected.sha256)+'</code>'+releaseCaution,null,null);
        return;
    }
    const r=data.release;
    const label={newer:'有较新的稳定版',same:'与公开稳定版相同',older:'当前版本较新，保留现有版本',development:'当前为开发构建，单独显示公开版本'}[r.relation];
    confirmDialog('公开版本信息','<p>'+h(label)+'</p><div class="panel inset"><b>'+h(r.name)+'</b><p class="small">'+h(r.bytes)+' 字节 · SHA-256</p>'+
        '<code class="sample-note">'+h(r.sha256)+'</code></div><p class="small">没有下载或安装文件。可在 85 秒内选择本机文件，核对名称、大小和摘要。仍需检查发布者签名。</p>'+
        btn('updateCompare','选择已有文件','folder','chip','data-publication="'+h(result.token)+'"'),null,null);
    const button=dom.dialog.querySelector('[data-action="updateCompare"]');
    updateTimer=setTimeout(()=>{
        if(!button?.isConnected||button.dataset.publication!==result.token)return;
        button.disabled=true;button.textContent='已过期，请重新查询或手动填写摘要';
    },85000);
}
function versionActions(){
    return {updateOnline:()=>prepareVersion('online'),updateLocal:()=>localVersionForm(),
        updateCompare:b=>{
            const publication=b.dataset.publication;
            dismiss();
            return prepareVersion('local',{publication});
        }};
}
