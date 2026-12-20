// Foreground navigation never receives pointer or peer handles. Check the
// original process, title, window state and one-shot permit before any OS call.
namespace ms_switch {
static JsonObject list(JsonObject const& r){
    if(!isFront())return error(L"请回到前台");
    const std::wstring owner(r.GetNamedString(L"owner"));
    if(owner.empty())return error(L"缺少列表编号");
    Scan scan;
    scan.local=true;
    scan.strict=true;
    scan.blocked=r.GetNamedArray(L"private");
    clearSwitch();
    switchLifetime=SetWinEventHook(EVENT_OBJECT_DESTROY,EVENT_OBJECT_DESTROY,nullptr,destroyed,
        0,0,WINEVENT_OUTOFCONTEXT|WINEVENT_SKIPOWNPROCESS);
    if(!switchLifetime)return error(L"无法核对窗口生命周期");
    switchOwner=owner;
    if(!EnumWindows(enumerate,reinterpret_cast<LPARAM>(&scan))||scan.failed||!isFront()){
        clearSwitch();
        return error(L"窗口清单不完整或已离开前台");
    }
    JsonObject out;
    out.SetNamedValue(L"items",scan.items);
    return out;
}

static JsonObject activate(JsonObject const& r,PermitCheck check){
    const auto start=GetTickCount64();
    const HWND origin=GetForegroundWindow();
    const std::wstring owner(r.GetNamedString(L"owner"));
    const std::wstring id(r.GetNamedString(L"id"));
    auto found=switchWindows.find(id);
    if(!switchLifetime||owner!=switchOwner||found==switchWindows.end()||!isFront()||
       !r.GetNamedBoolean(L"exact",false)||r.GetNamedBoolean(L"hidden",true))return error(L"列表已失效");
    const WindowRef ref=found->second;
    const bool minimized=r.GetNamedBoolean(L"minimized");
    auto valid=[&](){
        DWORD pid=0;
        return ref.life&&ref.life->load()&&IsWindow(ref.window)&&
            GetWindowThreadProcessId(ref.window,&pid)==ref.thread&&pid==ref.pid&&
            IsWindowVisible(ref.window)&&IsWindowEnabled(ref.window)&&
            !GetWindow(ref.window,GW_OWNER)&&!IsHungAppWindow(ref.window)&&
            !(GetWindowLongPtrW(ref.window,GWL_EXSTYLE)&WS_EX_TOOLWINDOW)&&
            GetLastActivePopup(ref.window)==ref.window;
    };
    if(!valid()||!ms_share::allowed(ref.window,ref.pid,r)||!valid()||
       (IsIconic(ref.window)!=FALSE)!=minimized||!isFront()||GetForegroundWindow()!=origin||
       switchOwner!=owner||GetTickCount64()>=ref.until||GetTickCount64()-start>300||
       !check||!check())return error(L"窗口或本次许可已变化");
    if(minimized&&!ShowWindowAsync(ref.window,SW_RESTORE))return error(L"系统未确认恢复窗口");
    if(GetForegroundWindow()!=ref.window){
        if(!valid()||!isFront()||GetForegroundWindow()!=origin)return error(L"前台已经变化");
        if(minimized&&(!ms_share::allowed(ref.window,ref.pid,r)||!valid()||switchOwner!=owner||
           !isFront()||GetForegroundWindow()!=origin||GetTickCount64()>=ref.until||
           GetTickCount64()-start>650||!check()))return error(L"恢复后窗口或授权已改变");
        if(!SetForegroundWindow(ref.window))return error(L"系统没有允许切换窗口");
    }
    const bool verified=GetForegroundWindow()==ref.window&&!IsIconic(ref.window)&&
        valid()&&ms_share::allowed(ref.window,ref.pid,r)&&GetForegroundWindow()==ref.window;
    JsonObject reply=done();
    reply.SetNamedValue(L"verified",JsonValue::CreateBooleanValue(verified));
    return reply;
}
}
