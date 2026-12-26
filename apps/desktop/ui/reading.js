// Local presentation only. Neither these references nor comparison results
// are part of a voice request, saved service, draft or diagnostic export.
const examplesToRead=Object.freeze([
    '白鹭飞过河边的青草','小路两旁开满了鲜花','海风吹动窗前的风铃','明天我们去湖边散步',
    '橘子放在蓝色的盘子里','雨后屋顶出现一道彩虹','阳光照在书架的左边','冬天的山顶盖满了白雪',
    '石桥下面游过一群小鱼','春雨落在嫩绿的树叶上','远处传来悠扬的歌声','午后院子里飘来茶香',
    '山谷里的小溪流向大海','天空飘过几朵洁白的云','清风轻轻吹开窗帘','红色的气球飞过操场',
    '竹林深处有一座凉亭','夜晚的街道亮起了路灯','泉水沿着石阶慢慢流下','燕子衔着树枝飞回屋檐'
]);
let readingTrial=null;
const readingNumber=index=>String(index+1).padStart(2,'0');
function readingCompare(expected,actual){
    // Keep digits, negation, homophones, invisible marks and script variants.
    const letters=Array.from(actual.replace(/[ \t\r\n，。！？、,.!?]/gu,''));
    if(letters.length===0)return null;
    const ref=Array.from(expected);
    return {first:letters.slice(0,2).join('')===ref.slice(0,2).join(''),
        last:letters.slice(-2).join('')===ref.slice(-2).join(''),whole:letters.join('')===expected};
}
function canCompareReading(kind,service){
    if(kind!=='voice_start'||page!=='voice'||!state||state.private||state.locked||activeFlow()!=='W01'||
        state.preferences.microphone!=='remote'||deviceKind(device)!=='single'||!state.monitored||
        service?.kind!=='asr'||service.boundary!=='local'||service.id!==state.preferences.selected.asr||
        !voiceStatus.destination?.tag||voiceStatus.group||voiceStatus.destination.bound||
        voiceStatus.destination.picker||voiceStatus.destination.pending||peerActive())return false;
    try{
        const url=new URL(service.url);
        const loopback=url.hostname==='[::1]'||/^127(?:\.\d{1,3}){3}$/.test(url.hostname);
        return ['http:','https:'].includes(url.protocol)&&loopback&&!url.username&&!url.password&&
            !url.hash&&!url.search&&!/[?@#\\\s]/u.test(service.url)&&url.port!=='0';
    }catch{return false;}
}
const readingLabel=i=>readingNumber(i)+'　'+examplesToRead[i];
function readingPicker(){
    const items=Object.fromEntries(examplesToRead.map((_,i)=>['sample'+i,readingLabel(i)]));
    return '<div class="reading-choice">'+field('本机试读（可选）',select('readingChoice',{'':'正常听写，不对照样句',...items},''))+
        '<div class="reading-note" id="readingNote" hidden><b id="readingPhrase" aria-live="polite"></b>'+
        '<small>等提示后再按住语音键。声音交给上面的识别服务，不附带样句或热词。离开本页或失焦后结束对照。</small></div></div>';
}
function readingIndex(field){
    if(!field?.isConnected)return -1;
    const i=examplesToRead.findIndex((_,i)=>field.value==='sample'+i);
    return i>=0&&field.selectedOptions[0]?.textContent===readingLabel(i)?i:-1;
}
function showReadingChoice(field){
    const note=$('#readingNote'),i=readingIndex(field);
    if(!note)return;
    note.hidden=i<0;
    $('#readingPhrase').textContent=examplesToRead[i]||'';
}
function chosenReading(field,kind,service){
    if(!field)return null;
    if(field!==$('#readingChoice')||!field.isConnected)throw Error('样句已变化，请重新准备');
    if(field.value===''&&$('#readingNote')?.hidden)return null;
    const i=readingIndex(field);
    if(i<0||!canCompareReading(kind,service)||$('#readingNote')?.hidden||
        $('#readingPhrase')?.textContent!==examplesToRead[i])throw Error('请重新核对本次样句与本机识别服务');
    if($('#sendTerms')?.checked)throw Error('试读不能附带热词。请取消附带热词，或改回正常听写。');
    return i;
}
function readingCurrent(field,index,kind,service){
    try{return chosenReading(field,kind,service)===index;}
    catch{return false;}
}
function clearReading(){
    readingTrial=null;
    const box=$('#readingCheck');
    if(box){box.hidden=true;box.replaceChildren();}
}
function beginReading(index,take,receipt){
    clearReading();
    if(!Number.isInteger(index)||!examplesToRead[index]||take.type!=='voice_start'||take.tap||receipt.attempt!==1)return;
    readingTrial={index,job:receipt.job,service:take.service,destination:take.destination,
        rev:state.revision,view:activeView,ctx:contextVersion,device:inventoryVersion,accepted:false};
    paintReading();
    // Keep the recording status and the stop control visible alongside
    // the phrase when the user has enlarged the text.
    if(readingTrial&&voiceStatus.job===receipt.job)$('#captureState')?.closest('.voicebar')?.scrollIntoView({block:'start'});
    return readingTrial;
}
function readingResult(trial,row){
    if(!trial.accepted||row.readingSource!==true||row.capturing!==false||!row.text||typeof row.text!=='string')return '';
    const result=readingCompare(examplesToRead[trial.index],row.text);
    if(!result)return '';
    const cell=(label,ok)=>'<li class="'+(ok?'same':'different')+'">'+label+' · '+(ok?'相同':'不同')+'</li>';
    const line=examplesToRead[trial.index];
    return '<ul class="reading-scores">'+cell('开头「'+line.slice(0,2)+'」',result.first)+
        cell('结尾「'+line.slice(-2)+'」',result.last)+cell('整句',result.whole)+'</ul>'+
        '<small>实际识别文字见下方第 '+h(row.order)+' 段。忽略常用标点与空格，不能据此判断录音是否丢音。</small>';
}
function readingPanel(){
    const t=readingTrial;
    if(!t)return '';
    const service=state.preferences.services.find(s=>s.id===t.service);
    const rows=voiceStatus.rows?.filter(r=>r.job===t.job);
    const row=rows?.length===1?rows[0]:null;
    if(!canCompareReading('voice_start',service)||t.rev!==state.revision||t.ctx!==contextVersion||
        t.view!==activeView||t.device!==inventoryVersion||voiceStatus.destination.tag!==t.destination||
        !row||row.from!==t.destination||row.serviceId!==t.service||row.attempt!==1||row.kind!=='asr'||
        row.moved||row.group||row.realtime||row.original||row.adopted||row.error||row.retaking||
        voiceStatus.job&&voiceStatus.job!==t.job){
        readingTrial=null;return '';
    }
    const score=readingResult(t,row);
    if(!score&&t.accepted&&row.text){readingTrial=null;return '';}
    return '<div class="reading-note"><small>试读原句 '+readingNumber(t.index)+'</small>'+
        '<b>'+examplesToRead[t.index]+'</b>'+score+'</div>';
}
function paintReading(){
    const box=$('#readingCheck');
    if(!box)return;
    const html=readingPanel();
    if(box.innerHTML!==html)box.innerHTML=html;
    box.hidden=!html;
}
function finishReading(trial,approved){
    if(!trial||trial!==readingTrial)return;
    if(!approved){clearReading();return;}
    trial.accepted=true;paintReading();
}
window.addEventListener('blur',clearReading);
document.addEventListener('visibilitychange',()=>{if(document.hidden)clearReading();});
