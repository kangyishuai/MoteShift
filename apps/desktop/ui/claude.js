// One observation at a time. This rendering path accepts an enum pair
// only. Nothing in a listing can act as a message or a trusted receipt.
const claudeLabels={
    busy:'正在处理',working:'仍在工作或等待下一步',approval:'等待权限决定',
    input:'等待输入',sandbox:'等待沙箱决定',waiting:'等待处理',blocked:'需要回原助手核对',
    idle:'当前空闲',done:'上轮已完成',failed:'报告失败',stopped:'报告已停止',unknown:'状态不明'
};
function claudeLine(t){
    const sample=t.claude,info=sample?.info;
    if(t.provider!=='claude'||!info||!Number.isFinite(sample.until)||sample.until<=performance.now())return '';
    const name=info.host==='background'?'后台任务':info.host==='interactive'?'交互会话':'';
    if(!name||!Object.hasOwn(claudeLabels,info.state))return '';
    return '<small class="activity" data-claude="'+h(t.id)+'">Claude Code · '+name+' · 查询时'+h(claudeLabels[info.state])+'</small>';
}
function claudeSection(t,attributes){
    if(t.provider!=='claude')return '';
    const note=t.claudePrivate?'私密清单已禁用本机状态查询。':!state.monitored?'请先核对系统会话保护。':!t.canReadClaude?'状态核对需要完整的会话 UUID。短编号和名称只能用作登记。':
        '只查本机活跃列表，不接管会话。需用 MOTESHIFT_CLAUDE_BINARY 指定可信的原生程序路径。';
    return '<div class="panel inset"><div class="spread"><b>Claude Code 状态</b>'+
        (state.monitored&&t.canReadClaude?btn('taskClaude','查当前状态','info','chip',attributes):'')+
        '</div><small>'+h(note)+'</small>'+claudeLine(t)+'</div>';
}
function claudeWarning(preview){
    return '<p>需要运行你指定的本机程序。请确认来源可信。</p>'+
        '<code class="sample-note" id="claudeProgram" dir="ltr">'+h(preview.claudeProgram)+'</code>'+
        '<p>固定命令为 <code>claude agents --json</code>。命令会列出当前用户的活跃会话，可能包括其他项目的名称、目录、进程号和等待原因。</p>'+
        '<p class="small">轻遥只显示本次完整编号唯一匹配的状态，最多 40 秒。不保存列表，不发消息、不恢复或中断会话、不给出审批。宿主自身的联网和日志行为由其版本及设置决定。</p>'+
        '<label class="peer-check"><input id="claudeScope" type="checkbox">已核对程序，允许本次读取活跃会话列表</label>';
}
