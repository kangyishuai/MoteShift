// The only exportable bytes are the immutable reviewed JSON. Labels and
// observations are for local display, never additional inputs to the file.
let reportReview=null;
function dropReport(){
    const token=reportReview;
    reportReview=null;
    if(token)api('diagnostic_drop',{token}).catch(()=>{});
}
function intervalLabel(n){
    return n==null?'未测到':n>=1000?(n/1000).toFixed(2)+' 秒':n+' 毫秒';
}
function reportGrid(label,entries){
    const cells=entries.filter(([,value])=>value!=null);
    if(!cells.length)return '';
    return '<section><h3>'+h(label)+'</h3><dl class="measure">'+cells.map(([caption,value])=>{
        const stat=typeof value==='object';
        const shown=stat?value.median_ms:value;
        const detail=stat?'<small>'+h(value.count)+' 次'+(value.count>1?' · 最长 '+h(intervalLabel(value.max_ms)):'')+'</small>':'';
        return '<div><dt>'+h(caption)+'</dt><dd>'+h(intervalLabel(shown))+'</dd>'+detail+'</div>';
    }).join('')+'</dl></section>';
}
function reportContent(text){
    const data=JSON.parse(text);
    if(data.schema!==2||!data.timings)throw Error('摘要格式有变化，请重新打开');
    const {capture:c,recognition:a,rewrite:w,draft:d}=data.timings;
    const service=(label,t)=>reportGrid(label,[['建立连接',t.connect],['等待响应头',t.to_headers],['接收响应正文',t.response_body],
        ['模型自报',t.model_reported],['请求全程',t.total]]);
    const metrics=reportGrid('收音',[['设备就绪',c.ready],['准备至收音通知',c.request_to_first],['起流到收音通知',c.press_to_first],['声音长度',c.audio_length]])+
        service('语音识别',a)+service('文字整理',w)+reportGrid('最近一次应用到轻遥',[['提交草稿',d.commit_ms],['界面刷新回执',d.frame_ack_ms]]);
    const permissions=[data.matched===true?'检测到遥控器':'未确认遥控器',data.read===true?'允许读键':'读键未确认',data.permissions?.computer_mic===true?'允许电脑收音':'电脑麦权限未确认',
        data.monitored?'锁定监听已就绪':'锁定监听未就绪'].join(' · ');
    return '<div id="reportPreview" class="stack"><div class="panel inset"><b>'+h(hostName())+' · '+h(data.architecture)+'</b>'+
        '<p class="small">'+h(permissions)+'</p><p class="small">原操作待核对 · '+h(data.pending)+' 项</p></div>'+
        (metrics?metrics+'<p class="small">仅保留片段的中位数，服务只统计成功响应。起流和收音按通知到达时间计。等待响应包含连接和服务处理，各项不能相加。外部应用上屏时间未知。</p>':
            '<p class="small">当前还没有可展示的阶段计时。完成一次听写或整理后，可在这里查看实际用时。</p>')+
        '<p>只会保存下列 JSON。不含正文、录音、窗口名、设备地址或服务凭据。</p>'+
        '<details><summary>查看完整导出内容</summary><pre class="limit">'+h(text)+'</pre></details></div>';
}
async function reviewReport(){
    const view=activeView,context=contextVersion,cycle=focusCycle;
    const result=await api('diagnostic_preview');
    if(!document.hasFocus()||cycle!==focusCycle||activeView!==view||contextVersion!==context||dom.dialog.open||state.private||state.locked){
        await api('diagnostic_drop',{token:result.token});return;
    }
    reportReview=result.token;
    confirmDialog('诊断摘要',reportContent(result.preview),'选择保存位置',async()=>{
        if(reportReview!==result.token||!document.hasFocus()||state.private||state.locked||activeView!==view||contextVersion!==context)throw Error('请重新打开摘要');
        const saving=api('diagnostic_export',{...result,confirmed:true});
        reportReview=null;
        dismiss();
        const response=await saving;
        if(response.ok&&!state.private&&!state.locked)notify('诊断摘要已保存');
    });
    setTimeout(()=>{
        if(reportReview===result.token){dropReport();dismiss();notify('摘要已过期，请重新预览');}
    },90000);
}
