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
    bool installed{};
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
enum class Registration{Available,Own,OwnUnexpected,Other,Unknown};
static bool releaseUncertain=false;
// Retain at most one clean expiry until the matching host stop is received.
static std::wstring expiredEpoch;
// Registration is per process. Query into an actual bounded buffer:
// a null buffer may report ERROR_INSUFFICIENT_BUFFER even on a size query.
static Registration classify(const RAWINPUTDEVICE* items,UINT count,HWND window){
    Registration result=Registration::Available;
    for(UINT i=0;i<count;++i){
        const auto& item=items[i];
        if(item.usUsagePage!=1||(item.usUsage!=6&&item.usUsage!=0))continue;
        if(result!=Registration::Available)return Registration::Unknown;
        if(window && item.hwndTarget==window && item.usUsage==6){
            // This Windows build can omit DEVNOTIFY on readback. Both
            // forms are foreground only. No other flag is acceptable.
            result=(item.dwFlags==0||item.dwFlags==RIDEV_DEVNOTIFY)
                ?Registration::Own:Registration::OwnUnexpected;
        }else result=Registration::Other;
    }
    return result;
}
static Registration registered(HWND window){
    std::array<RAWINPUTDEVICE,1024> items;
    UINT capacity=static_cast<UINT>(items.size());
    const UINT got=GetRegisteredRawInputDevices(items.data(),&capacity,sizeof(RAWINPUTDEVICE));
    if(got==UINT(-1)||got>items.size())return Registration::Unknown;
    return classify(items.data(),got,window);
}
// A usable observation and the duty to clean up are different questions.
// Remove only an entry we installed on this exact private window. Never
// issue REMOVE on an ambiguous table or another component's registration.
template<class Remove,class Read>
static bool retire(bool installed,Registration before,Remove remove,Read read){
    if(!installed)return true;
    if(before==Registration::Unknown)return false;
    if(before==Registration::Available||before==Registration::Other)return true;
    return remove() && read()==Registration::Available;
}
static JsonObject slot(){
    const auto current=registered(nullptr);
    if(current==Registration::Unknown)return error(L"无法确认当前程序的输入登记");
    JsonObject data;
    data.SetNamedValue(L"available",JsonValue::CreateBooleanValue(current==Registration::Available));
    return data;
}
static bool registrationTest(){
    // No real registration, device list or keyboard events in this check.
    int own{},other{};
    auto owner=reinterpret_cast<HWND>(&own);
    auto peer=reinterpret_cast<HWND>(&other);
    const RAWINPUTDEVICE mouse{1,2,RIDEV_DEVNOTIFY,peer};
    const RAWINPUTDEVICE keyboard{1,6,RIDEV_DEVNOTIFY,owner};
    const RAWINPUTDEVICE foreign{1,6,RIDEV_DEVNOTIFY,peer};
    const RAWINPUTDEVICE noTarget{1,6,0,nullptr};
    const RAWINPUTDEVICE entirePage{1,0,RIDEV_PAGEONLY,peer};
    const RAWINPUTDEVICE plain{1,6,0,owner};
    const RAWINPUTDEVICE wrongFlags{1,6,RIDEV_INPUTSINK,owner};
    const RAWINPUTDEVICE noLegacy{1,6,RIDEV_NOLEGACY|RIDEV_DEVNOTIFY,owner};
    const RAWINPUTDEVICE forward[]={mouse,keyboard,foreign};
    const RAWINPUTDEVICE reverse[]={entirePage,keyboard};
    const RAWINPUTDEVICE duplicate[]={plain,keyboard};
    int removals=0,reads=0;
    const auto remove=[&]{++removals;return true;};
    const auto empty=[&]{++reads;return Registration::Available;};
    return classify(nullptr,0,nullptr)==Registration::Available&&
        classify(&mouse,1,nullptr)==Registration::Available&&
        classify(&keyboard,1,nullptr)==Registration::Other&&
        classify(&foreign,1,owner)==Registration::Other&&
        classify(&noTarget,1,nullptr)==Registration::Other&&
        classify(&entirePage,1,owner)==Registration::Other&&
        classify(&plain,1,owner)==Registration::Own&&
        classify(&plain,1,peer)==Registration::Other&&
        classify(&wrongFlags,1,owner)==Registration::OwnUnexpected&&
        classify(&noLegacy,1,owner)==Registration::OwnUnexpected&&
        classify(duplicate,2,owner)==Registration::Unknown&&
        classify(forward,2,owner)==Registration::Own&&
        classify(forward,3,owner)==Registration::Unknown&&
        classify(reverse,2,owner)==Registration::Unknown&&
        retire(false,Registration::Own,remove,empty)&&
        retire(true,Registration::Other,remove,empty)&&
        retire(true,Registration::Available,remove,empty)&&
        !retire(true,Registration::Unknown,remove,empty)&&
        removals==0&&reads==0&&
        retire(true,classify(&plain,1,owner),remove,empty)&&
        retire(true,Registration::OwnUnexpected,remove,empty)&&
        !retire(true,Registration::Own,[]{return false;},empty)&&
        removals==2&&reads==2&&
        !retire(true,Registration::Own,remove,[]{return Registration::Own;})&&
        !retire(true,Registration::Own,remove,[]{return Registration::Unknown;})&&
        removals==4;
}
static JsonObject refused(const wchar_t* reason){
    JsonObject result;
    result.SetNamedValue(L"ok",JsonValue::CreateBooleanValue(false));
    put(result,L"reason",reason);
    return result;
}
static bool stop(const wchar_t* reason=nullptr,bool timedOut=false,bool* continuous=nullptr) noexcept{
    State old=std::move(session);
    session=State{};
    if(!old.window)return !releaseUncertain;
    KillTimer(old.window,1);
    try{
        const auto ownership=old.installed?registered(old.window):Registration::Available;
        if(ownership!=Registration::Own){
            timedOut=false;
            if(continuous)*continuous=false;
        }
        if(!retire(old.installed,ownership,[]{
            RAWINPUTDEVICE remove{1,6,RIDEV_REMOVE,nullptr};
            return RegisterRawInputDevices(&remove,1,sizeof(remove))!=FALSE;
        },[&]{return registered(old.window);}))releaseUncertain=true;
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
    if(!session.window||!session.installed||!ms_compact::inventoryReady(session.emit)||
       GetForegroundWindow()!=session.owner||!isFront())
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
    const bool released=stop(nullptr,false,&valid);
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
    if(!emit||!isFront()||epoch.empty()||session.window||releaseUncertain)return refused(L"front");
    // A successful DEVNOTIFY request is mandatory. Never infer delivery
    // of device changes from the flags echoed by a query.
    if(!ms_compact::inventoryReady(emit))return refused(L"watch");
    const HWND owner=GetForegroundWindow();
    const auto slotState=registered(nullptr);
    if(slotState==Registration::Unknown)return refused(L"unknown");
    if(slotState!=Registration::Available)return refused(L"occupied");
    if(!mote_ble::uniqueKeyboard(container,&keyboard))return refused(L"identity");
    WNDCLASSW wc{};wc.lpfnWndProc=proc;wc.hInstance=GetModuleHandleW(nullptr);wc.lpszClassName=className;
    if(!RegisterClassW(&wc) && GetLastError()!=ERROR_CLASS_ALREADY_EXISTS)return refused(L"window");
    auto wnd=CreateWindowExW(0,className,L"",0,0,0,0,0,HWND_MESSAGE,nullptr,wc.hInstance,nullptr);
    if(!wnd)return refused(L"window");
    // Device lookup and window creation can outlive the initial check.
    // Never call stop() on a registration we have not made.
    const auto current=registered(nullptr);
    if(current!=Registration::Available||!isFront()||GetForegroundWindow()!=owner){
        if(!DestroyWindow(wnd))releaseUncertain=true;
        if(current==Registration::Unknown)return refused(L"unknown");
        if(current!=Registration::Available)return refused(L"occupied");
        return refused(L"front");
    }
    expiredEpoch.clear();
    session=State{wnd,owner,keyboard,container,std::move(epoch),emit,GetTickCount64()+60000};
    RAWINPUTDEVICE device{1,6,RIDEV_DEVNOTIFY,wnd};
    session.installed=RegisterRawInputDevices(&device,1,sizeof(device))!=FALSE;
    if(!session.installed||registered(wnd)!=Registration::Own){
        stop();return refused(L"registration");
    }
    if(!isFront()||GetForegroundWindow()!=owner){
        stop();return refused(L"front");
    }
    if(!SetTimer(wnd,1,700,nullptr)){
        stop();return refused(L"timer");
    }
    return done();
}
}
