// Keep both full versions visible. Limit alignment work on very long
// edits instead of dropping any part of the original or proposed text.
function markedText(text,plain=false){
    return h(text).replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f\u00ad\u061c\u180e\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff]/gu,
        c=>{
            const code='U+'+c.codePointAt(0).toString(16).toUpperCase().padStart(4,'0');
            return plain?'['+code+']':'<span class="invisible-char">'+code+'</span>';
        });
}
function textDiff(before,after){
    const split=s=>{
        const glyphs=typeof Intl.Segmenter==='function'&&s.length<=4096?
            Array.from(new Intl.Segmenter(undefined,{granularity:'grapheme'}).segment(s),p=>p.segment):[...s];
        const runs=[];let token='';
        for(const ch of glyphs){
            if(/^[A-Za-z0-9０-９_.%％+−-]$/u.test(ch)){token+=ch;continue;}
            if(token){runs.push(token);token='';}
            runs.push(ch);
        }
        if(token)runs.push(token);
        return runs;
    };
    const a=split(before),b=split(after);
    let l=0,r=0;
    while(l<a.length&&l<b.length&&a[l]===b[l])l++;
    while(l+r<a.length&&l+r<b.length&&a[a.length-r-1]===b[b.length-r-1])r++;
    const m=a.length-l-r,n=b.length-l-r,coarse=m*n>180000;
    const left=new Uint8Array(a.length),right=new Uint8Array(b.length);
    left.fill(1,l,l+m);right.fill(1,l,l+n);
    if(!coarse&&m&&n){
        const width=n+1,table=new Uint16Array(width*(m+1));
        for(let i=m-1;i>=0;i--)for(let j=n-1;j>=0;j--){
            const k=i*width+j;
            table[k]=a[i+l]===b[j+l]?table[k+width+1]+1:Math.max(table[k+width],table[k+1]);
        }
        let i=0,j=0;
        while(i<m&&j<n){
            if(a[i+l]===b[j+l]){left[l+i++]=0;right[l+j++]=0;}
            else if(table[(i+1)*width+j]>=table[i*width+j+1])i++;
            else j++;
        }
    }
    function renderSide(text,marks,tag){
        let result='',from=0;
        for(let i=1;i<=text.length;i++){
            if(i<text.length&&marks[i]===marks[from])continue;
            const piece=markedText(text.slice(from,i).join(''));
            result+=marks[from]?'<'+tag+'>'+piece+'</'+tag+'>':piece;
            from=i;
        }
        return result;
    }
    return {before:renderSide(a,left,'del'),after:renderSide(b,right,'ins'),coarse};
}
function comparison(before,after,changes=[]){
    const diff=textDiff(before,after);
    const example=(v,caption,moved)=>v?'<span class="review-example"><small>'+caption+(moved?' · 短句 '+h(v.part):'')+'</small><bdi>'+markedText(v.text)+'</bdi></span>':'';
    const items=changes.map(c=>'<label class="review-change"><input type="checkbox" data-review="'+h(c.kind)+'">'+
        '<span><b>'+h(c.label)+'</b><span class="review-pair">'+example(c.before,'原文',c.after&&c.before?.part!==c.after.part)+example(c.after,'建议',c.before&&c.after?.part!==c.before.part)+'</span></span></label>').join('');
    return '<section id="textReview">'+pagingControls()+
        '<div class="comparison" id="reviewVersions"><div><strong>原文</strong><p class="limit" dir="auto">'+diff.before+'</p></div>'+
        '<div><strong>建议</strong><p class="limit" dir="auto">'+diff.after+'</p></div></div>'+
        (diff.coarse?'<p class="small">改动范围较大，已标出首尾之间的整段。请核对全文。</p>':'')+
        (items?'<div class="spread"><b>逐项核对后采用</b><span id="reviewCount" role="status"></span></div>'+
            '<p class="small">每类只列第一处相关变化。请对照上方全文，取消会保留原文。</p>'+items:
            '<p class="small">请核对完整建议。没有检测到关键变化，仍可能改变原意。</p>')+'</section>';
}
function pagingControls(){
    return '<div id="reviewPaging" class="spread" hidden><b id="reviewPage" role="status"></b>'+
        '<div class="actions">'+btn('reviewUp','上一屏','','chip')+btn('reviewDown','下一屏','','chip')+'</div></div>';
}
function bindPaging(){
    $('#reviewVersions').addEventListener('scroll',()=>reviewPage(),{passive:true});
    requestAnimationFrame(()=>reviewPage());
}
function reviewPage(delta=0){
    const pane=$('#reviewVersions'),paging=$('#reviewPaging');
    if(!pane||!paging||!dom.dialog.open)return;
    const height=pane.clientHeight;
    if(!height)return;
    if(pane.classList.contains('comparison'))for(const column of pane.children)column.classList.toggle('review-short',column.offsetHeight<=height);
    const max=pane.scrollHeight-height;
    paging.hidden=max<=1;
    if(paging.hidden)return;
    const step=Math.max(1,Math.floor(height*.78));
    pane.scrollTop=Math.min(max,Math.max(0,pane.scrollTop+delta*step));
    const first=pane.scrollTop<=1,last=pane.scrollTop>=max-1;
    $('#reviewPage').textContent=first?'开头':last?'已到末尾':'当前位置 '+Math.floor(100*pane.scrollTop/max)+'%';
    for(const [action,blocked] of [['reviewUp',first],['reviewDown',last]]){
        const b=paging.querySelector('[data-action='+action+']');
        b.setAttribute('aria-disabled',String(blocked));
    }
    if(delta)paging.scrollIntoView({block:'nearest'});
}
window.addEventListener('resize',()=>reviewPage());
function reviewDialog(name,extra,before,after,changes,accept,commit){
    if(!Array.isArray(changes))throw Error('缺少当前修改的核对信息，请重新打开');
    const read=()=>{
        const controls=[...root.querySelectorAll('[data-review]')];
        if(!root.isConnected||!dom.dialog.open||controls.length!==changes.length||
            controls.some((el,i)=>!el.checked||el.dataset.review!==changes[i].kind))return null;
        return controls.map(el=>el.dataset.review);
    };
    confirmDialog(name,extra+comparison(before,after,changes),accept,async()=>{
        const reviewed=read();
        if(!reviewed)throw Error('请先核对每一类变化');
        await commit(reviewed);
    });
    const root=$('#textReview'),apply=dom.dialog.querySelector('[data-action=accept]');
    bindPaging();
    if(!changes.length)return;
    const update=()=>{
        const done=root.querySelectorAll('[data-review]:checked').length;
        $('#reviewCount').textContent=done+' / '+changes.length+' 已核对';
        apply.disabled=read()===null;
    };
    root.addEventListener('change',update);
    update();
}
