// Only the just-created local UI-thread window may host the compact controls.
#include <commctrl.h>
#include <cfgmgr32.h>
#include <wtsapi32.h>
#include <psapi.h>
namespace ms_compact {
static JsonObject measureHost(){
    PROCESS_MEMORY_COUNTERS_EX info{};
    info.cb=sizeof(info);
    FILETIME made{},ended{},kernel{},user{};
    auto self=GetCurrentProcess();
    if(!GetProcessTimes(self,&made,&ended,&kernel,&user)||
        !GetProcessMemoryInfo(self,reinterpret_cast<PROCESS_MEMORY_COUNTERS*>(&info),sizeof(info)))return error(L"进程用量不可用");
    auto ticks=[](FILETIME ft){return (static_cast<ULONGLONG>(ft.dwHighDateTime)<<32)|ft.dwLowDateTime;};
    JsonObject out;
    out.SetNamedValue(L"cpu_us",JsonValue::CreateNumberValue(static_cast<double>((ticks(user)+ticks(kernel))/10)));
    out.SetNamedValue(L"resident_bytes",JsonValue::CreateNumberValue(static_cast<double>(info.WorkingSetSize)));
    out.SetNamedValue(L"private_bytes",JsonValue::CreateNumberValue(static_cast<double>(info.PrivateUsage)));
    put(out,L"metric",L"private-commit");
    return out;
}
struct State {
    HWND owner{},title{},hint{};
    std::array<HWND,5> buttons{};
    std::array<std::wstring,5> labels{};
    HFONT normal{},head{},hintFont{};
    std::wstring token;
    Emitter emit{};
    LONG width=0;
    bool interrupted=false;
};
static State panel{};
static void fontsOff(){
    for(auto font:{panel.normal,panel.head,panel.hintFont})if(font)DeleteObject(font);
    panel.normal=panel.head=panel.hintFont=nullptr;
}
static bool front(){
    return panel.owner&&IsWindowVisible(panel.owner)&&!IsIconic(panel.owner)&&GetForegroundWindow()==panel.owner;
}
static LRESULT CALLBACK controls(HWND parent,UINT msg,WPARAM w,LPARAM l,UINT_PTR subclass,DWORD_PTR){
    if(msg==WM_NCDESTROY){
        RemoveWindowSubclass(parent,controls,subclass);
        if(panel.owner==parent){fontsOff();panel=State{};}
    }
    if(panel.owner!=parent)return DefSubclassProc(parent,msg,w,l);
    if(msg==WM_ACTIVATEAPP&&!w)panel.interrupted=true;
    if(msg==WM_ERASEBKGND){
        RECT r{};
        GetClientRect(parent,&r);
        FillRect(reinterpret_cast<HDC>(w),&r,GetSysColorBrush(COLOR_BTNFACE));
        return TRUE;
    }
    if(msg==WM_COMMAND && HIWORD(w)==BN_CLICKED && front()&&l){
        for(size_t i=0;i<panel.buttons.size();++i){
            const auto child=panel.buttons[i];
            if(reinterpret_cast<HWND>(l)!=child||!IsWindowEnabled(child))continue;
            SetFocus(parent);
            try{
                JsonObject event;
                put(event,L"type",L"compactPick");put(event,L"token",panel.token);
                event.SetNamedValue(L"index",JsonValue::CreateNumberValue(static_cast<double>(i)));
                auto value=to_string(event.Stringify());
                panel.emit(reinterpret_cast<const uint8_t*>(value.data()),value.size());
            }catch(...){}
            return 0;
        }
    }
    return DefSubclassProc(parent,msg,w,l);
}
static void closePanel(){
    if(panel.owner){
        RemoveWindowSubclass(panel.owner,controls,1);
        for(auto child:panel.buttons)if(child)DestroyWindow(child);
        if(panel.title)DestroyWindow(panel.title);
        if(panel.hint)DestroyWindow(panel.hint);
    }
    fontsOff();panel=State{};
}

static JsonObject run(JsonObject const& request,Emitter callback){
    auto type=request.GetNamedString(L"type");
    std::wstring token(request.GetNamedString(L"token"));
    if(token.size()!=16)return error(L"面板标识无效");
    if(type==L"compactBuild"){
        const auto owner=reinterpret_cast<HWND>(std::stoull(std::wstring(request.GetNamedString(L"owner"))));
        auto labels=request.GetNamedArray(L"labels");
        DWORD pid=0;
        if(panel.owner||!owner||labels.Size()!=5||IsWindowVisible(owner)||GetAncestor(owner,GA_ROOT)!=owner||
           GetWindowThreadProcessId(owner,&pid)!=GetCurrentThreadId()||pid!=GetCurrentProcessId())return error(L"无法核对面板");
        if(!SetWindowSubclass(owner,controls,1,0))return error(L"无法初始化面板");
        panel.owner=owner;panel.emit=callback;panel.token=token;
        const auto create=[owner](LPCWSTR cls,DWORD style,UINT_PTR id){
            return CreateWindowExW(0,cls,L"",WS_CHILD|WS_VISIBLE|style,0,0,1,1,owner,
                reinterpret_cast<HMENU>(id),GetModuleHandleW(nullptr),nullptr);
        };
        panel.title=create(L"STATIC",SS_LEFT|SS_NOPREFIX,201);
        panel.hint=create(L"STATIC",SS_LEFT|SS_NOPREFIX,202);
        if(!panel.title||!panel.hint){closePanel();return error(L"标题不可用");}
        for(unsigned i=0;i<5;++i){
            panel.labels[i]=std::wstring(labels.GetStringAt(i));
            panel.buttons[i]=create(L"BUTTON",BS_PUSHBUTTON,301+i);
            if(!panel.buttons[i]){closePanel();return error(L"面板按钮不可用");}
        }
        JsonObject out;out.SetNamedValue(L"count",JsonValue::CreateNumberValue(5));return out;
    }
    if(!panel.owner||panel.token!=token)return error(L"面板已失效");
    if(type==L"compactEnd"){closePanel();return done();}
    if(type==L"compactState"){
        const bool here=front();
        if(request.GetNamedBoolean(L"claim",false)&&here)panel.interrupted=false;
        bool moved=false;
        if(request.HasKey(L"into")&&!panel.interrupted){
            const auto target=reinterpret_cast<HWND>(std::stoull(std::wstring(request.GetNamedString(L"into"))));
            DWORD pid=0;
            moved=target&&target!=panel.owner&&GetForegroundWindow()==target&&IsWindowVisible(target)&&!IsIconic(target)&&
                GetWindowThreadProcessId(target,&pid)==GetCurrentThreadId()&&pid==GetCurrentProcessId();
        }
        JsonObject out;out.SetNamedValue(L"front",JsonValue::CreateBooleanValue(here));
        out.SetNamedValue(L"interrupted",JsonValue::CreateBooleanValue(panel.interrupted));
        out.SetNamedValue(L"moved",JsonValue::CreateBooleanValue(moved));return out;
    }
    if(type!=L"compactPaint")return error(L"未知面板命令");
    RECT r{};
    if(!GetClientRect(panel.owner,&r)||r.right<=0||r.bottom<=0)return error(L"窗口大小无效");
    const double ratio=std::min(r.right/472.0,r.bottom/156.0);
    auto px=[ratio](int n){return std::max(1,static_cast<int>(ratio*n+0.5));};
    bool update=panel.width!=r.right;
    auto old=std::array<HFONT,3>{panel.normal,panel.head,panel.hintFont};
    if(update){
        auto font=[&px](int size,int weight){
            return CreateFontW(-px(size),0,0,0,weight,FALSE,FALSE,FALSE,DEFAULT_CHARSET,OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,CLEARTYPE_QUALITY,DEFAULT_PITCH,L"Microsoft YaHei UI");
        };
        panel.width=r.right;panel.normal=font(14,FW_MEDIUM);
        panel.head=font(16,FW_SEMIBOLD);panel.hintFont=font(12,FW_NORMAL);
    }
    auto layout=[&px](HWND child,HFONT font,int x,int y,int width,int height,LPCWSTR text){
        MoveWindow(child,px(x),px(y),px(width),px(height),TRUE);
        SendMessageW(child,WM_SETFONT,reinterpret_cast<WPARAM>(font),FALSE);
        SetWindowTextW(child,text);
    };
    const bool on=request.GetNamedBoolean(L"enabled",false)&&front();
    const auto action=request.GetNamedString(L"action",L"");
    const bool single=!action.empty();
    const int selected=static_cast<int>(request.GetNamedNumber(L"selected"));
    layout(panel.title,panel.head,20,17,432,27,request.GetNamedString(L"title").c_str());
    layout(panel.hint,panel.hintFont,20,119,432,32,request.GetNamedString(L"hint").c_str());
    for(int i=0;i<5;++i){
        const auto child=panel.buttons[i];
        if(single&&i!=1&&i!=selected){ShowWindow(child,SW_HIDE);EnableWindow(child,FALSE);continue;}
        const std::wstring caption=single?(i==1?std::wstring(L"取消并收起"):std::wstring(action)):(i==selected?L"● ":L"")+panel.labels[i];
        layout(child,panel.normal,single?(i==1?300:18):18+89*i,52,single?(i==1?154:272):80,47,caption.c_str());
        if(single)ShowWindow(child,SW_SHOWNA);
        EnableWindow(child,on);
        SendMessageW(child,BM_SETSTYLE,i==selected?BS_DEFPUSHBUTTON:BS_PUSHBUTTON,TRUE);
    }
    if(update)for(auto font:old)if(font)DeleteObject(font);
    JsonObject out;out.SetNamedValue(L"selected",JsonValue::CreateNumberValue(selected));return out;
}

// The notification thread passes a fixed event only. Do not inspect paths,
// open handles or collect values from any keyboard here. Any HID change may
// invalidate a prior match, including an unrelated accessory.
static HCMNOTIFICATION inventoryWatch{};
static std::atomic<Emitter> inventoryEmit{nullptr};
static bool inventoryReady(Emitter callback){
    return callback&&inventoryWatch&&inventoryEmit.load()==callback;
}
static DWORD CALLBACK inventoryEvent(HCMNOTIFICATION,PVOID,CM_NOTIFY_ACTION action,PCM_NOTIFY_EVENT_DATA,DWORD) noexcept {
    if(action==CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL||action==CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL){
        constexpr char event[]=R"({"type":"inventoryChange"})";
        if(auto send=inventoryEmit.load())send(reinterpret_cast<const uint8_t*>(event),sizeof(event)-1);
    }
    return ERROR_SUCCESS;
}
static bool inventoryBegin(Emitter callback){
    inventoryEmit=callback;
    if(inventoryWatch)return true;
    CM_NOTIFY_FILTER filter{};
    filter.cbSize=sizeof(filter);
    filter.FilterType=CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE;
    HidD_GetHidGuid(&filter.u.DeviceInterface.ClassGuid);
    HCMNOTIFICATION next{};
    if(CM_Register_Notification(&filter,nullptr,inventoryEvent,&next)!=CR_SUCCESS)return false;
    inventoryWatch=next;
    return true;
}
static HWND listener{};
static Emitter powerEvent{};
static bool registered=false;
static LRESULT CALLBACK power(HWND hwnd,UINT msg,WPARAM w,LPARAM l){
    if(((msg==WM_POWERBROADCAST&&(w==PBT_APMSUSPEND||w==PBT_APMRESUMEAUTOMATIC))||
        (msg==WM_WTSSESSION_CHANGE&&(w==WTS_SESSION_LOCK||w==WTS_CONSOLE_DISCONNECT||w==WTS_REMOTE_DISCONNECT)))
        &&powerEvent){
        constexpr char event[]=R"({"type":"powerPause"})";
        powerEvent(reinterpret_cast<const uint8_t*>(event),sizeof(event)-1);
    }
    return DefWindowProcW(hwnd,msg,w,l);
}
static JsonObject watchPower(bool on,bool inventory,Emitter callback){
    if(!on){
        inventoryEmit=nullptr;
        if(inventoryWatch&&CM_Unregister_Notification(inventoryWatch)==CR_SUCCESS)inventoryWatch=nullptr;
        powerEvent=nullptr;
        if(registered)WTSUnRegisterSessionNotification(listener);
        if(listener)DestroyWindow(listener);
        listener=nullptr;registered=false;
        return done();
    }
    if(!listener){
        WNDCLASSW clazz{};
        clazz.lpfnWndProc=power;
        clazz.hInstance=GetModuleHandleW(nullptr);
        clazz.lpszClassName=L"MoteShiftSessionEvents";
        if(!RegisterClassW(&clazz)&&GetLastError()!=ERROR_CLASS_ALREADY_EXISTS)return error(L"电源通知不可用");
        // Broadcast power events are not delivered to message-only windows.
        listener=CreateWindowExW(WS_EX_TOOLWINDOW|WS_EX_NOACTIVATE,clazz.lpszClassName,L"",
            WS_POPUP,0,0,0,0,nullptr,nullptr,clazz.hInstance,nullptr);
        if(!listener)return error(L"会话通知不可用");
        powerEvent=callback;
    }
    if(!registered)registered=WTSRegisterSessionNotification(listener,NOTIFY_FOR_THIS_SESSION)!=FALSE;
    JsonObject out;out.SetNamedValue(L"ok",JsonValue::CreateBooleanValue(registered));
    out.SetNamedValue(L"inventory",JsonValue::CreateBooleanValue(inventory&&inventoryBegin(callback)));
    return out;
}
}
