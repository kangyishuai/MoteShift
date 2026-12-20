// Dedicated, short foreground Raw Input observation. Do not opt in to
// INPUTSINK, NOLEGACY, a global hook or a second keyboard registration.
namespace mote_practice {
constexpr wchar_t className[]=L"MoteShiftPracticeReceiver";
struct State {
    HWND window{},owner{};
    HANDLE device{};
    GUID container{};
    std::wstring epoch;
    Emitter emit{};
    ULONGLONG deadline{};
};
static State session{};
static const wchar_t* candidate(USHORT vk){
    switch(vk){
        case VK_UP:return L"up";case VK_DOWN:return L"down";
        case VK_LEFT:return L"left";case VK_RIGHT:return L"right";
        case VK_RETURN:return L"ok";case VK_ESCAPE:case VK_BROWSER_BACK:return L"back";
        case VK_HOME:case VK_BROWSER_HOME:return L"home";
        case VK_APPS:return L"menu";case VK_F5:return L"voice";
        case VK_VOLUME_UP:return L"volumeUp";case VK_VOLUME_DOWN:return L"volumeDown";
        case VK_OEM_3:return L"tv";
        default:return nullptr;
    }
}
enum class Registration{Available,Own,Other,Unknown};
static bool releaseUncertain=false;
// Retain at most one clean expiry until the matching host stop is received.
static std::wstring expiredEpoch;
static Registration registered(HWND window){
    UINT count=0;
    if(GetRegisteredRawInputDevices(nullptr,&count,sizeof(RAWINPUTDEVICE))!=0||count>1024)return Registration::Unknown;
    if(count==0)return Registration::Available;
    std::vector<RAWINPUTDEVICE> items(count);
    const UINT n=GetRegisteredRawInputDevices(items.data(),&count,sizeof(RAWINPUTDEVICE));
    if(n==UINT(-1)||n>items.size())return Registration::Unknown;
    for(UINT i=0;i<n;++i){
        if(items[i].usUsagePage==1&&(items[i].usUsage==6||items[i].usUsage==0))
            return window && window==items[i].hwndTarget && items[i].usUsage==6 ? Registration::Own:Registration::Other;
    }
    return Registration::Available;
}
static bool stop(const wchar_t* reason=nullptr,bool timedOut=false) noexcept{
    State old=std::move(session);
    session=State{};
    if(!old.window)return !releaseUncertain;
    KillTimer(old.window,1);
    try{
        const auto ownership=registered(old.window);
        if(ownership==Registration::Own){
            RAWINPUTDEVICE remove{1,6,RIDEV_REMOVE,nullptr};
            if(!RegisterRawInputDevices(&remove,1,sizeof(remove)))releaseUncertain=true;
        }else{
            timedOut=false;
            if(ownership==Registration::Unknown)releaseUncertain=true;
        }
    }catch(...){releaseUncertain=true;}
    if(!DestroyWindow(old.window))releaseUncertain=true;
    if(releaseUncertain)reason=L"未确认释放，请退出轻遥";
    if(old.emit && reason){
        try{
            JsonObject event;put(event,L"type",L"practiceEnd");put(event,L"epoch",old.epoch);
            put(event,L"reason",reason);
            auto payload=to_string(event.Stringify());
            old.emit(reinterpret_cast<const uint8_t*>(payload.data()),payload.size());
        }catch(...){}
    }
    if(timedOut&&!releaseUncertain)expiredEpoch=std::move(old.epoch);
    else expiredEpoch.clear();
    return !releaseUncertain;
}
static bool same(){
    if(!session.window||GetForegroundWindow()!=session.owner||!isFront())
        return false;
    GUID current{};HANDLE found{};
    return mote_ble::uniqueKeyboard(current,&found) && found==session.device &&
        IsEqualGUID(current,session.container) && registered(session.window)==Registration::Own;
}
static JsonObject finishObservation(std::wstring_view epoch){
    bool valid=false;
    try{
        if(!epoch.empty()){
            valid=session.window ? epoch==session.epoch && same() : epoch==expiredEpoch && isFront();
        }
    }catch(...){valid=false;}
    const bool released=stop();
    expiredEpoch.clear();
    if(!released)return error(L"未确认释放，请退出轻遥");
    auto reply=done();
    reply.SetNamedValue(L"reviewable",JsonValue::CreateBooleanValue(valid));
    return reply;
}
static void readKey(HRAWINPUT handle){
    RAWINPUTHEADER header{};UINT size=sizeof(header);
    if(GetRawInputData(handle,RID_HEADER,&header,&size,sizeof(RAWINPUTHEADER))!=sizeof(header)
      || header.dwType!=RIM_TYPEKEYBOARD || header.hDevice!=session.device || header.dwSize>sizeof(RAWINPUT))
        return;
    RAWINPUT info{};size=sizeof(info);
    if(GetRawInputData(handle,RID_INPUT,&info,&size,sizeof(RAWINPUTHEADER))!=header.dwSize
        ||info.header.dwType!=RIM_TYPEKEYBOARD||info.header.hDevice!=session.device||info.data.keyboard.VKey==255)return;
    auto key=candidate(info.data.keyboard.VKey);
    if(!key)return;
    JsonObject event;put(event,L"type",L"practiceInput");put(event,L"epoch",session.epoch);put(event,L"key",key);
    const DWORD elapsed=static_cast<DWORD>(GetMessageTime())-static_cast<DWORD>(session.deadline-60000);
    if(elapsed>=60000)return;
    event.SetNamedValue(L"ms",JsonValue::CreateNumberValue(elapsed));
    event.SetNamedValue(L"down",JsonValue::CreateBooleanValue((info.data.keyboard.Flags&RI_KEY_BREAK)==0));
    auto value=to_string(event.Stringify());
    session.emit(reinterpret_cast<const uint8_t*>(value.data()),value.size());
}
static LRESULT CALLBACK proc(HWND wnd,UINT msg,WPARAM w,LPARAM l) noexcept{
    if(wnd!=session.window || (msg!=WM_INPUT && msg!=WM_INPUT_DEVICE_CHANGE && msg!=WM_TIMER))
        return DefWindowProcW(wnd,msg,w,l);
    bool finish=false,timedOut=false;
    try{
        if((msg==WM_INPUT_DEVICE_CHANGE && w==GIDC_REMOVAL && reinterpret_cast<HANDLE>(l)==session.device) ||
            (msg==WM_INPUT && GET_RAWINPUT_CODE_WPARAM(w)!=RIM_INPUT)){
            finish=true;
        }else if(GetTickCount64()>=session.deadline){
            finish=true;
            timedOut=same();
        }else if(msg==WM_INPUT){
            if(isFront() && GetForegroundWindow()==session.owner)readKey(reinterpret_cast<HRAWINPUT>(l));
            else finish=true;
        }else finish=!same();
    }catch(...){finish=true;timedOut=false;}
    const auto result=DefWindowProcW(wnd,msg,w,l);
    if(finish && wnd==session.window)
        stop(timedOut?L"一分钟已到，观察已停止":L"观察结束或设备状态变化",timedOut);
    return result;
}
static JsonObject start(std::wstring epoch,Emitter emit){
    HANDLE keyboard{};GUID container{};
    if(!emit || !isFront() || epoch.empty() || session.window || releaseUncertain || registered(nullptr)!=Registration::Available
       || !mote_ble::uniqueKeyboard(container,&keyboard))return error(L"无法识别唯一的前台遥控器");
    WNDCLASSW wc{};wc.lpfnWndProc=proc;wc.hInstance=GetModuleHandleW(nullptr);wc.lpszClassName=className;
    if(!RegisterClassW(&wc) && GetLastError()!=ERROR_CLASS_ALREADY_EXISTS)return error(L"无法初始化观察窗口");
    HWND owner=GetForegroundWindow();
    auto wnd=CreateWindowExW(0,className,L"",0,0,0,0,0,HWND_MESSAGE,nullptr,wc.hInstance,nullptr);
    if(!wnd)return error(L"无法创建观察窗口");
    expiredEpoch.clear();
    session=State{wnd,owner,keyboard,container,std::move(epoch),emit,GetTickCount64()+60000};
    RAWINPUTDEVICE device{1,6,RIDEV_DEVNOTIFY,wnd};
    if(!RegisterRawInputDevices(&device,1,sizeof(device))||!SetTimer(wnd,1,700,nullptr)){
        stop();return error(L"无法开始观察");
    }
    return done();
}
}
