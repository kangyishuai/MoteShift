// A saved ACP record says nothing about a live turn or a queued operation.
const dshPaths={node:'Node 程序',entry:'命令行入口',home:'本机配置目录',cwd:'本次工作目录'};
function dshLine(t,detail=false){
    if(t.provider!=='dsh'||!t.dsh?.info||!Number.isFinite(t.dsh.until)||t.dsh.until<=performance.now())return '';
    const at=t.dsh.info.updated;
    const updated=Number.isSafeInteger(at)&&at>0&&at<=(Date.now()+30000)/1000?
        new Date(at*1000).toLocaleString():'未知';
    const label=detail?'找到指定目录中的保存记录 · 更新时间 '+updated+'。当前是否在运行仍需回原助手确认。':'已找到保存记录 · 运行状态未知';
    return '<small class="activity" data-dsh="'+h(t.id)+'">'+h(label)+'</small>';
}
function dshSection(t,attributes){
    if(t.provider!=='dsh')return '';
    const available=t.canReadDsh&&state.monitored&&!t.dshPrivate;
    const note=t.dshPrivate?'私密清单已禁用此查询。':!state.monitored?'请先核对系统会话保护。':
        '仅适用于已有可信 ACP 配置的命令行环境。桌面应用和命令行可以是不同实例。';
    return '<div class="panel inset"><div class="spread"><b>DeepSeek Harness</b>'+
        (available?btn('taskDsh','核对保存记录','info','chip',attributes):'')+
        '</div><small>'+note+'</small>'+dshLine(t,true)+'</div>';
}
function offerDsh(b){
    const t=taskAt(b),view=activeView,ctx=contextVersion;
    if(!t.canReadDsh||t.provider!=='dsh'||!state.monitored||state.private||state.locked)return;
    confirmDialog('核对已保存的会话',identity(t)+
        field('原工作目录的完整路径',input('dshWorkspace','','填写本机绝对路径','maxlength="1024" spellcheck="false" autocomplete="off"'))+
        '<p>先核对本机程序、已有 ACP 配置清单和工作目录。此步不会启动程序或读取会话列表。</p>'+
        '<details><summary>需要哪些本机设置</summary><p class="small">需事先指定 MOTESHIFT_DSH_NODE、MOTESHIFT_DSH_PACKAGE 和 MOTESHIFT_DSH_HOME。请使用可信安装和已经初始化的 ACP 配置。</p></details>',
        '查看核对范围',async()=>{
            const workspace=$('#dshWorkspace')?.value;
            if(!workspace?.trim()||!document.hasFocus()||ctx!==contextVersion||view!==activeView||!currentTaskOnBoard(board,t)){
                throw Error('请核对本机工作目录和原任务');
            }
            const button=dom.dialog.querySelector('[data-action="accept"]');
            await prepareTask(button,'dsh_list',{workspace,reviewPaths:true},t);
        });
}
function dshReview(paths){
    return '<div class="panel inset dsh-paths">'+Object.entries(dshPaths).map(([key,label])=>
        '<div><small>'+label+'</small><p dir="ltr" class="limit" data-local-path="'+key+'">'+h(paths[key])+'</p></div>').join('')+'</div>'+
        '<p>将启动一次本机 ACP 程序，向它提供上面的工作目录，最多核对四页保存记录。列表可能含其他会话的标题和目录。</p>'+
        '<p class="small">不恢复或新建会话，不提交、批准或取消任务。程序会加载已有配置和插件，可能自行联网或写入日志。请只使用你信任的环境。</p>'+
        '<label class="peer-check"><input type="checkbox" id="dshScope">已核对路径，允许启动并查看这个目录的列表</label>';
}
function validateDshPreview(data){
    return data&&Object.keys(dshPaths).every(k=>typeof data[k]==='string'&&data[k].trim());
}
function dshMatch(data){
    return !!$('#dshScope')?.checked&&Object.keys(dshPaths).every(k=>$('[data-local-path="'+k+'"]')?.textContent===data[k]);
}
