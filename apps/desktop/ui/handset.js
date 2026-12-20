// The face is a local control, not a picture. The ring is five independent
// targets and the rocker is two. Printed marks never receive input.
const facePaths={
    power:'M12 2.7v9.2 M6.6 5.8a8.6 8.6 0 1 0 10.8 0',
    voice:'M8 7a4 4 0 0 1 8 0v5a4 4 0 0 1-8 0z M4 11v1a8 8 0 0 0 16 0v-1',
    up:'M5 15l7-7 7 7',down:'M5 9l7 7 7-7',left:'M15 5l-7 7 7 7',right:'M9 5l7 7-7 7',
    back:'M15.5 4.5 8 12l7.5 7.5',home:'M5.2 19.6V9.4L12 3.9l6.8 5.5v10.2z',
    menu:'M4 6.5h16M4 12h16M4 17.5h16',volumeUp:'M4 12h16M12 4v16',volumeDown:'M4 12h16',
    tv:'M5 4.4Q12 3.5 19 4.4Q22 4.7 22 7.2v9.6q0 2.5-3 2.8-7 .9-14 0-3-.3-3-2.8V7.2q0-2.5 3-2.8Z M5.7 9.2h5m-2.5 0v5.5M13 9.2l2.5 5.5 2.6-5.5'
};
function faceSymbol(name){
    if(name==='ok')return '';
    return '<svg viewBox="0 0 24 24" aria-hidden="true" focusable="false" fill="none" stroke="currentColor" stroke-width="'+
        (name==='tv'?1.55:2)+'" stroke-linecap="round" stroke-linejoin="round"><path d="'+facePaths[name]+'"/></svg>';
}
function handset(trial=false,selected=chosen,indicator=false){
    const key=name=>{
        if(indicator)return '<span class="keycap" data-key="'+name+'">'+faceSymbol(name)+'</span>';
        const current=(trial||page==='remote')&&selected===name,label=h(positionNames[name]);
        return '<button type="button" data-action="'+(trial?'trialKey':'key')+'" data-key="'+name+
            '" title="'+label+'" aria-label="'+label+'" aria-pressed="'+current+'" class="keycap'+(current?' chosen':'')+'">'+
            faceSymbol(name)+'</button>';
    };
    const attributes=indicator?'aria-hidden="true" inert':'role="group" aria-label="RC003 十三个实体位置"';
    return '<div class="remote-frame"><div '+attributes+' class="handset">'+
        key('power')+key('voice')+'<div class="ring">'+['up','down','left','right','ok'].map(key).join('')+'</div>'+
        key('back')+key('home')+key('menu')+'<div class="rocker">'+key('volumeUp')+key('volumeDown')+'</div>'+key('tv')+
        '<svg class="contact-mark" aria-hidden="true" focusable="false" viewBox="0 0 24 24" fill="currentColor">'+
        '<path d="M2 2h4v20H3a1 1 0 0 1-1-1zm5 0h2l7 7v5L7 5zm11 0h3a1 1 0 0 1 1 1v19h-4zm-1 20h-2l-7-7v-5l9 9z"/></svg>'+
        '<svg class="maker-mark" aria-hidden="true" focusable="false" viewBox="0 0 100 18">'+
        '<text x="50" y="15" text-anchor="middle" textLength="96" lengthAdjust="spacingAndGlyphs">xiaomi</text></svg>'+
        '</div></div>';
}
