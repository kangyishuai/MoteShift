// Foreground, selected-window movement and limited UI Automation controls.
// No SendInput, low-level hooks, message-based clicks or latched mouse buttons.
#include <UIAutomation.h>
namespace ms_point {
struct Proof{
    POINT point{};
    std::vector<int> ids;
    std::wstring label;
    ULONGLONG until=0;
};
struct Target{
    HWND owner{};
    std::wstring id;
    std::wstring title;
    WindowRef ref{};
    Proof proof{};
    std::atomic<bool> closed{false},busy{false};
    ULONGLONG until=0;
    bool live(ULONGLONG expires) const{
        if(closed||!ref.life||!ref.life->load()||GetTickCount64()>=std::min(expires,until)||
            !isFront()||GetForegroundWindow()!=owner||IsIconic(ref.window)||!IsWindowVisible(ref.window))return false;
        for(int button:{VK_LBUTTON,VK_RBUTTON,VK_MBUTTON,VK_XBUTTON1,VK_XBUTTON2})
            if(GetAsyncKeyState(button)&0x8000)return false;
        DWORD pid=0;
        wchar_t observed[256]{};
        const int size=GetWindowTextLengthW(ref.window);
        return GetWindowThreadProcessId(ref.window,&pid)==ref.thread && pid==ref.pid&&
            size>0&&size<256&&GetWindowTextW(ref.window,observed,256)==size&&title==observed;
    }
    bool hit(POINT point,ULONGLONG expires) const{
        POINT now{};
        return live(expires)&&GetCursorPos(&now)&&now.x==point.x&&now.y==point.y
            &&GetAncestor(WindowFromPoint(point),GA_ROOT)==ref.window;
    }
};
static std::shared_ptr<Target> selected;
static void clear(){
    if(selected)selected->closed=true;
    selected.reset();
}
static std::vector<int> runtimeId(IUIAutomationElement* element){
    SAFEARRAY *raw=nullptr;
    if(FAILED(element->GetRuntimeId(&raw))||!raw)return {};
    struct Array{SAFEARRAY* p;~Array(){SafeArrayDestroy(p);}}owned{raw};
    long first=0,last=0;
    if(SafeArrayGetDim(raw)!=1||SafeArrayGetElemsize(raw)!=sizeof(int)||
        FAILED(SafeArrayGetLBound(raw,1,&first))||FAILED(SafeArrayGetUBound(raw,1,&last))||
        first!=0||last<1||last>64)return {};
    std::vector<int> result;
    for(long index=first;index<=last;++index){
        int part{};
        if(FAILED(SafeArrayGetElement(raw,&index,&part)))return {};
        result.push_back(part);
    }
    return result;
}
static bool eligible(IUIAutomationElement* item,DWORD pid){
    int source=0;BOOL hidden=TRUE,privateField=TRUE,enabled=FALSE;
    return item && SUCCEEDED(item->get_CurrentProcessId(&source))&&source>0&&static_cast<DWORD>(source)==pid&&
        SUCCEEDED(item->get_CurrentIsEnabled(&enabled))&&enabled&&
        SUCCEEDED(item->get_CurrentIsOffscreen(&hidden))&&!hidden&&
        SUCCEEDED(item->get_CurrentIsPassword(&privateField))&&!privateField;
}
static bool belongs(IUIAutomation* bridge,IUIAutomationElement* candidate,const Target& t,ULONGLONG deadline){
    winrt::com_ptr<IUIAutomationElement> root;
    winrt::com_ptr<IUIAutomationTreeWalker> walker;
    if(FAILED(bridge->ElementFromHandle(t.ref.window,root.put()))||!root||
        FAILED(bridge->get_RawViewWalker(walker.put()))||!walker)return false;
    winrt::com_ptr<IUIAutomationElement> node;
    node.copy_from(candidate);
    for(int depth=0;node&&depth<32&&t.live(deadline);++depth){
        BOOL equal=FALSE;
        if(FAILED(bridge->CompareElements(root.get(),node.get(),&equal)))return false;
        if(equal)return true;
        winrt::com_ptr<IUIAutomationElement> parent;
        if(FAILED(walker->GetParentElement(node.get(),parent.put())))return false;
        node=std::move(parent);
    }
    return false;
}
static bool operate(Target& t,const Proof& before,const std::wstring& action,POINT point,int dy,ULONGLONG deadline,std::wstring& label){
    if(!t.hit(point,deadline))return false;
    winrt::com_ptr<IUIAutomation> bridge;
    if(FAILED(CoCreateInstance(__uuidof(CUIAutomation),nullptr,CLSCTX_INPROC_SERVER,__uuidof(IUIAutomation),bridge.put_void()))||!bridge)return false;
    winrt::com_ptr<IUIAutomationElement> item;
    if(FAILED(bridge->ElementFromPoint(point,item.put()))||!eligible(item.get(),t.ref.pid)
       ||!belongs(bridge.get(),item.get(),t,deadline))return false;
    if(action==L"scroll"){
        winrt::com_ptr<IUIAutomationTreeWalker> walker;
        if(FAILED(bridge->get_ControlViewWalker(walker.put()))||!walker)return false;
        for(int i=0;i<9&&eligible(item.get(),t.ref.pid)&&t.hit(point,deadline);++i){
            if(!belongs(bridge.get(),item.get(),t,deadline))return false;
            winrt::com_ptr<IUIAutomationScrollPattern> scroll;
            if(SUCCEEDED(item->GetCurrentPatternAs(UIA_ScrollPatternId,__uuidof(IUIAutomationScrollPattern),scroll.put_void()))&&scroll){
                BOOL supports=FALSE;
                if(FAILED(scroll->get_CurrentVerticallyScrollable(&supports))||!supports||!t.hit(point,deadline))return false;
                return SUCCEEDED(scroll->Scroll(ScrollAmount_NoAmount,dy>0?ScrollAmount_SmallIncrement:ScrollAmount_SmallDecrement));
            }
            winrt::com_ptr<IUIAutomationElement> parent;
            if(FAILED(walker->GetParentElement(item.get(),parent.put())))break;
            item=std::move(parent);
        }
        return false;
    }
    CONTROLTYPEID kind=0;
    if(FAILED(item->get_CurrentControlType(&kind))||kind!=UIA_ButtonControlTypeId)return false;
    auto ids=runtimeId(item.get());
    if(ids.empty())return false;
    BSTR name=nullptr;
    if(FAILED(item->get_CurrentName(&name))||!name)return false;
    std::wstring text(name,SysStringLen(name));SysFreeString(name);
    if(text.empty()||text.size()>100)return false;
    winrt::com_ptr<IUIAutomationInvokePattern> invoke;
    if(FAILED(item->GetCurrentPatternAs(UIA_InvokePatternId,__uuidof(IUIAutomationInvokePattern),invoke.put_void()))||
        !invoke||!t.hit(point,deadline))return false;
    if(action==L"probe"){
        t.proof=Proof{point,std::move(ids),text,GetTickCount64()+8000};
        label=text;return true;
    }

    if(action!=L"press"||before.point.x!=point.x||before.point.y!=point.y||
        before.ids!=ids||before.label!=text||!t.hit(point,std::min(before.until,deadline)))return false;
    winrt::com_ptr<IUIAutomationElement> live;
    BOOL equal=FALSE;
    if(FAILED(bridge->ElementFromPoint(point,live.put()))||!eligible(live.get(),t.ref.pid)
        ||FAILED(bridge->CompareElements(item.get(),live.get(),&equal))||!equal
        ||!belongs(bridge.get(),live.get(),t,deadline)||!t.hit(point,std::min(before.until,deadline)))return false;
    return SUCCEEDED(invoke->Invoke());
}
static void execute(std::shared_ptr<Target> t,std::wstring action,POINT point,int dy,
    std::wstring job,Emitter emit,ULONGLONG deadline,Proof before) noexcept{
    try{
        winrt::init_apartment(apartment_type::multi_threaded);
        struct Scope{~Scope(){winrt::uninit_apartment();}}scope;
        std::wstring label;
        bool ok=false;
        if(action==L"window"){
            RECT updated{};
            ok=t->live(deadline)&&!IsHungAppWindow(t->ref.window)&&
                SetWindowPos(t->ref.window,nullptr,point.x,point.y,0,0,SWP_NOSIZE|SWP_NOACTIVATE|SWP_NOZORDER)
                &&GetWindowRect(t->ref.window,&updated)&&updated.left==point.x&&updated.top==point.y;
        }else ok=operate(*t,before,action,point,dy,deadline,label);
        ok=ok&&t->live(deadline);
        JsonObject report;
        put(report,L"type",L"pointer");put(report,L"job",job);put(report,L"label",label);
        report.SetNamedValue(L"verified",JsonValue::CreateBooleanValue(ok&&action==L"window"));
        report.SetNamedValue(L"ok",JsonValue::CreateBooleanValue(ok));
        if(!ok&&action==L"probe")report.SetNamedValue(L"targetValid",JsonValue::CreateBooleanValue(t->live(deadline)));
        report.SetNamedValue(L"x",JsonValue::CreateNumberValue(point.x));
        report.SetNamedValue(L"y",JsonValue::CreateNumberValue(point.y));
        auto data=to_string(report.Stringify());
        t->busy=false;
        if(!t->closed&&t->ref.life&&t->ref.life->load()&&GetTickCount64()<deadline)emit(reinterpret_cast<const uint8_t*>(data.data()),data.size());
    }catch(...){
        t->busy=false;
        try{
            auto text=std::string("{\"type\":\"pointer\",\"ok\":false,\"job\":\"")+winrt::to_string(job)+"\"}";
            if(!t->closed)emit(reinterpret_cast<const uint8_t*>(text.data()),text.size());
        }catch(...){}
    }
}

static JsonObject action(const JsonObject& request,Emitter emit){
    const std::wstring cmd(request.GetNamedString(L"action"));
    if(cmd==L"stop"){clear();return done();}
    const std::wstring id(request.GetNamedString(L"id"));
    const auto now=GetTickCount64();
    if(cmd==L"select"){
        clear();auto i=windows.find(id);
        if(!lifecycle||i==windows.end()||now>=i->second.until||!isFront())return error(L"窗口已过期");
        const auto original=i->second;
        if(!ms_share::allowed(original.window,original.pid,request)||!original.life->load()||
           !isFront()||GetTickCount64()>=original.until)return error(L"窗口标题或权限已变化");
        selected=std::make_shared<Target>();
        selected->ref=original;selected->id=id;selected->until=now+90000;
        selected->title=std::wstring(request.GetNamedString(L"title"));
        selected->owner=GetForegroundWindow();
    }
    auto t=selected;
    auto expires=now+3000;
    if(!t||t->busy)return error(L"窗口不可用");
    Proof before=std::move(t->proof);t->proof=Proof{};
    if(t->id!=id||!t->live(expires))return error(L"请重新核对窗口");
    RECT bounds{};POINT p{};
    if(!GetCursorPos(&p)||!GetWindowRect(t->ref.window,&bounds)||bounds.right-bounds.left<12||bounds.bottom-bounds.top<12)
        return error(L"无法读取位置");
    const int x=static_cast<int>(request.GetNamedNumber(L"dx",0.0)),y=static_cast<int>(request.GetNamedNumber(L"dy",0.0));
    if(x<-96||x>96||y<-96||y>96||(x&&y))return error(L"无效步长");
    if((cmd==L"window"||cmd==L"move")&&!x&&!y)return error(L"请明确方向");
    if(cmd==L"scroll"&&(x||!y))return error(L"请明确方向");
    if(cmd==L"move"){
        if(!PtInRect(&bounds,p))p=POINT{(bounds.left+bounds.right)/2,(bounds.top+bounds.bottom)/2};
        p.x=std::clamp<LONG>(p.x+x,bounds.left+2,bounds.right-2);
        p.y=std::clamp<LONG>(p.y+y,bounds.top+2,bounds.bottom-2);
        if(!MonitorFromPoint(p,MONITOR_DEFAULTTONULL)||GetAncestor(WindowFromPoint(p),GA_ROOT)!=t->ref.window
            ||!t->live(expires)||!SetCursorPos(p.x,p.y)||!t->hit(p,expires))
            return error(L"指针无法到达目标位置");
    }else if(cmd==L"window"){
        POINT grip{bounds.left+x+16,bounds.top+y+12};
        if(IsZoomed(t->ref.window)||!MonitorFromPoint(grip,MONITOR_DEFAULTTONULL)||!t->live(expires))
            return error(L"不能移动此窗口");
        p=POINT{bounds.left+x,bounds.top+y};
    }else if(cmd!=L"probe"&&cmd!=L"press"&&cmd!=L"scroll"&&cmd!=L"select")return error(L"不支持此操作");
    if(cmd==L"probe"||cmd==L"press"||cmd==L"scroll"||cmd==L"window"){
        if(cmd==L"probe"&&!PtInRect(&bounds,p)&&t->live(expires)){
            JsonObject out;
            out.SetNamedValue(L"ok",JsonValue::CreateBooleanValue(false));
            out.SetNamedValue(L"targetValid",JsonValue::CreateBooleanValue(true));
            return out;
        }
        if(!emit||(cmd!=L"window"&&!PtInRect(&bounds,p)))return error(L"请先将指针移入窗口");
        t->busy=true;
        try{std::thread(execute,t,cmd,p,y,std::wstring(request.GetNamedString(L"job")),emit,expires,std::move(before)).detach();}
        catch(...){t->busy=false;return error(L"无法开始核对");}
        JsonObject queued=done();queued.SetNamedValue(L"async",JsonValue::CreateBooleanValue(true));return queued;
    }
    JsonObject out=done();out.SetNamedValue(L"verified",JsonValue::CreateBooleanValue(cmd==L"move"));
    out.SetNamedValue(L"x",JsonValue::CreateNumberValue(p.x));
    out.SetNamedValue(L"y",JsonValue::CreateNumberValue(p.y));return out;
}
}
