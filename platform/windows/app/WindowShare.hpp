// Revalidate the recipient's own reference before a one-shot foreground request.
// No fallback to application name, captions, replacement HWNDs or elevated apps.
namespace ms_share {
static bool allowed(HWND window,DWORD pid,const JsonObject& r){
    HANDLE proc=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,FALSE,pid);
    if(!proc)return false;
    HANDLE access=nullptr;
    TOKEN_ELEVATION elevation{};DWORD used=0;
    const bool ordinary=OpenProcessToken(proc,TOKEN_QUERY,&access)&&
        GetTokenInformation(access,TokenElevation,&elevation,sizeof(elevation),&used)&&!elevation.TokenIsElevated;
    if(access)CloseHandle(access);
    wchar_t path[32768]{};
    DWORD len=32768;
    const bool valid=ordinary&&QueryFullProcessImageNameW(proc,0,path,&len)&&len;
    CloseHandle(proc);
    if(!valid)return false;
    const auto app=fs::path(path).stem().wstring();
    if(app!=r.GetNamedString(L"bundle").c_str()||app!=r.GetNamedString(L"app").c_str())return false;
    if(excluded(path,app,r.GetNamedArray(L"private")))return false;
    wchar_t title[256]{};
    const int count=GetWindowTextLengthW(window);
    return count>0&&count<256&&GetWindowTextW(window,title,256)==count&&r.GetNamedString(L"title")==title;
}
static JsonObject apply(const JsonObject& request,PermitCheck check){
    auto i=windows.find(std::wstring(request.GetNamedString(L"id")));
    HWND origin=GetForegroundWindow();
    auto start=GetTickCount64();
    if(!lifecycle||!isFront()||i==windows.end()||start>=i->second.until)return error(L"窗口列表已失效");
    auto ref=i->second;
    auto valid=[&](){
        DWORD pid=0;
        return ref.life&&ref.life->load()&&IsWindow(ref.window)&&GetWindowThreadProcessId(ref.window,&pid)==ref.thread&&
            pid==ref.pid&&IsWindowVisible(ref.window)&&!IsIconic(ref.window)&&IsWindowEnabled(ref.window)&&
            !GetWindow(ref.window,GW_OWNER)&&!IsHungAppWindow(ref.window)&&GetLastActivePopup(ref.window)==ref.window;
    };
    if(!valid()||!allowed(ref.window,ref.pid,request)||!valid()||GetForegroundWindow()!=origin||
       !isFront()||GetTickCount64()-start>220)return error(L"窗口或权限已经变化");
    if(request.GetNamedString(L"type")==L"peerPin"){
        auto current=windows.find(std::wstring(request.GetNamedString(L"id")));
        if(current==windows.end()||current->second.life!=ref.life)return error(L"窗口已关闭");
        current->second.until=start+120000;
        return done();
    }
    if(!check||!check())return error(L"一次许可已撤销");
    if(!SetForegroundWindow(ref.window))return error(L"无法请求切换指定窗口");
    return done();
}
}
