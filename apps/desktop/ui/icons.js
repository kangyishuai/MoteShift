'use strict';
const icons={
routines:'M4 5h8l3 3h5v11H4z M10 10l5 3-5 3z',
home:'M3 10.5 12 3l9 7.5v9.2a1.3 1.3 0 0 1-1.3 1.3H15v-7H9v7H4.3A1.3 1.3 0 0 1 3 19.7z',
windows:'M8 8V4h13v11h-4M3 9h13v11H3z M3 12h13',
remote:'M9 2h6q3 0 3 3v14q0 3-3 3H9q-3 0-3-3V5q0-3 3-3Z M12 6a3 3 0 1 0 .01 0 M10 15h4 M10 18h4',
voice:'M8 6a4 4 0 0 1 8 0v6a4 4 0 0 1-8 0z M4 11v1a8 8 0 0 0 16 0v-1 M12 20v2',
agents:'M4 4h16a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H10l-6 4v-4H3V5a1 1 0 0 1 1-1z M7 9l3 3-3 3 M13 15h4',
peer:'M2 4h13v11H2z M8 15v4M4 19h7 M18 9h4v12h-8v-3 M18 18h.1',
settings:'M3 7h3m4 0h11M8 5a2 2 0 1 0 .01 0 M3 17h11m4 0h3M16 15a2 2 0 1 0 .01 0',
up:'m6 15 6-6 6 6',down:'m6 9 6 6 6-6',left:'m15 6-6 6 6 6',right:'m9 6 6 6-6 6',
arrow:'M4 12h16m-6-6 6 6-6 6',back:'M19 20v-6a4 4 0 0 0-4-4H4m5-5-5 5 5 5',
plus:'M12 5v14M5 12h14',minus:'M5 12h14',close:'m6 6 12 12 M6 18 18 6',
lock:'M6 10h12a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1v-9a1 1 0 0 1 1-1ZM8 10V7a4 4 0 0 1 8 0v3 M12 15v2',
bluetooth:'m5 17 12-10-5-5v20l5-5L5 7',power:'M12 2v10m-6-7a9 9 0 1 0 12 0',
check:'m4 12 5 5L20 6',menu:'M4 6h16M4 12h16M4 18h16',target:'M12 3a9 9 0 1 0 .01 0M12 8a4 4 0 1 0 .01 0M12 1v4M12 19v4M1 12h4M19 12h4',
tv:'M3 4h18v13H3zM8 21h8M3 10h9m-3-3 3 3-3 3',
refresh:'M20 5v5h-5M4 19v-5h5 M20 10a8 8 0 0 0-15-2m-1 6a8 8 0 0 0 15 2',
copy:'M9 8h12v13H9z M5 16H3V3h12v2',edit:'M4 16 16 4l4 4L8 20l-5 1z M14 6l4 4',
trash:'M3 6h18M9 6V3h6v3M6 6l1 15h10l1-15 M10 10v7M14 10v7',
history:'M4 5v5h5M4 10a8 8 0 1 1 1 8M12 7v6l4 2',
search:'M10 3a7 7 0 1 0 .01 0M15 15l6 6',play:'m7 4 12 8-12 8z',
pause:'M8 5v14M16 5v14',stop:'M5 5h14v14H5z',
note:'M5 3h10l4 4v14H5zM14 3v5h5M9 12h6M9 16h5',
more:'M4 12h.2M12 12h.2M20 12h.2',warn:'m12 3 10 17H2z M12 9v4m0 3v.1',
info:'M12 3a9 9 0 1 0 .01 0M12 11v5m0-9v.1',download:'M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5',
folder:'M3 5h7l2 3h9v12H3z',send:'m3 4 18 8-18 8 3-8zM6 12h15',
wave:'M3 10v4M7 6v12M12 3v18M17 7v10M21 10v4',
bolt:'M13 2 4 14h7l-1 8L20 9h-8z',
star:'M12 2q0 10-10 10 10 0 10 10 0-10 10-10Q12 12 12 2z'
};
function icon(name,size=20){return '<svg aria-hidden="true" viewBox="0 0 24 24" width="'+size+'" height="'+size+'" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="'+(icons[name]||icons.info)+'"/></svg>'}
function emblem(){return '<svg viewBox="0 0 42 42" width="35" height="35" aria-hidden="true"><rect width="42" height="42" rx="13" fill="#087c6d"/><circle cx="21" cy="21" r="13" fill="none" stroke="#e4fff6" stroke-width="2.5" stroke-dasharray="15.2 5.22" transform="rotate(11 21 21)"/><circle cx="21" cy="21" r="5" fill="#bef6d2"/></svg>'}
