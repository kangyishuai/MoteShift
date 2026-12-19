// WinRT transport commands are directed to a selected GSMTC session.
// Never synthesize global media keys or change the default endpoint volume.
#include <winrt/Windows.Media.h>
#include <winrt/Windows.Media.Control.h>
#include <mmdeviceapi.h>
#include <audiopolicy.h>
#include <appmodel.h>
#include <cmath>
#include <mutex>
namespace ms_players {
using namespace winrt::Windows::Media::Control;
using Session=GlobalSystemMediaTransportControlsSession;
using Manager=GlobalSystemMediaTransportControlsSessionManager;
struct Registry{
    Manager manager{nullptr};
    std::map<std::wstring,Session> list;
    std::wstring selected;
    std::wstring volumeId;
    bool mixerApproved=false;
};
struct Request{
    HWND owner=GetForegroundWindow();
    std::atomic<bool> cancelled{false};
    ULONGLONG until=GetTickCount64()+9000;
    Emitter callback{};
    std::wstring job,id,action;
    bool live() const noexcept{
        return !cancelled && owner && GetTickCount64()<until && isFront() && owner==GetForegroundWindow();
    }
};
struct Context{
    std::mutex stateLock;
    std::shared_ptr<Registry> inventory;
    std::shared_ptr<Request> active;
};
static const auto context=std::make_shared<Context>();

template<class T> static auto bounded(T operation){
    if(operation.wait_for(std::chrono::milliseconds(3500))!=winrt::Windows::Foundation::AsyncStatus::Completed){
        operation.Cancel();throw std::runtime_error("player unavailable");
    }
    return operation.GetResults();
}

static bool current(const Registry& state,const Session& session){
    if(!state.manager||!session)return false;
    auto list=state.manager.GetSessions();if(!list)return false;
    for(auto const& other:list){
        if(other==session)return true;
    }
    return false;
}
struct Volume{
    winrt::com_ptr<ISimpleAudioVolume> control;
    std::wstring id;
    float value{};
};
static Volume volume(const std::wstring& app){
    // Only an unambiguous, active application sound session with matching
    // App User Model ID is eligible. The system mixer is never a fallback.
    Volume result;
    if(app.empty())return result;
    winrt::com_ptr<IMMDeviceEnumerator> devices;
    if(FAILED(CoCreateInstance(__uuidof(MMDeviceEnumerator),nullptr,CLSCTX_INPROC_SERVER,
        __uuidof(IMMDeviceEnumerator),devices.put_void())))return {};
    winrt::com_ptr<IMMDevice> output;
    if(FAILED(devices->GetDefaultAudioEndpoint(eRender,eMultimedia,output.put())))return {};
    winrt::com_ptr<IAudioSessionManager2> manager;
    if(FAILED(output->Activate(__uuidof(IAudioSessionManager2),CLSCTX_INPROC_SERVER,nullptr,manager.put_void())))return {};
    winrt::com_ptr<IAudioSessionEnumerator> entries;
    if(FAILED(manager->GetSessionEnumerator(entries.put())))return {};
    int size=0;
    if(FAILED(entries->GetCount(&size))||size>128)return {};
    for(int i=0;i<size;i++){
        winrt::com_ptr<IAudioSessionControl> entry;
        if(FAILED(entries->GetSession(i,entry.put())))return {};
        AudioSessionState state{};
        if(FAILED(entry->GetState(&state)))return {};
        if(state==AudioSessionStateExpired)continue;
        auto detail=entry.try_as<IAudioSessionControl2>();DWORD pid=0;
        if(!detail)return {};
        if(detail->IsSystemSoundsSession()==S_OK)continue;
        if(detail->GetProcessId(&pid)!=S_OK||!pid)return {};
        HANDLE process=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,FALSE,pid);
        if(!process)return {};
        wchar_t id[512]{};UINT32 n=512;
        const LONG status=GetApplicationUserModelId(process,&n,id);
        CloseHandle(process);
        if(status!=ERROR_SUCCESS||app!=id)continue;
        if(state!=AudioSessionStateActive)return {};
        if(result.control)return {};
        LPWSTR raw=nullptr;
        if(FAILED(detail->GetSessionInstanceIdentifier(&raw))||!raw)return {};
        result.id=raw;CoTaskMemFree(raw);
        result.control=entry.try_as<ISimpleAudioVolume>();
        if(!result.control||result.id.empty()||FAILED(result.control->GetMasterVolume(&result.value))||
              !std::isfinite(result.value)||result.value<0||result.value>1)return {};
    }
    return result;
}

static JsonObject operate(Registry& state,const std::shared_ptr<Request>& op,bool& sent){
    auto row=state.list.find(op->id);
    if(row==state.list.end()||!op->live())throw std::runtime_error("target");
    auto session=row->second;if(!session||!state.manager)throw std::runtime_error("missing");
    const std::wstring source(session.SourceAppUserModelId());
    if(!current(state,session))throw std::runtime_error("session");
    const bool inspect=op->action==L"inspect";
    if(!inspect&&state.selected!=op->id)throw std::runtime_error("unselected");
    bool one=true;
    auto all=state.manager.GetSessions();
    if(!all)throw std::runtime_error("sessions");
    for(auto const& entry:all)
        if(!entry||(entry!=session&&std::wstring(entry.SourceAppUserModelId())==source))one=false;
    auto vol=one?volume(source):Volume{};
    if(inspect){state.selected=op->id;state.volumeId=vol.id;state.mixerApproved=false;}
    const bool approval=op->action==L"mixer";
    if(approval){
        if(!vol.control||vol.id.empty()||vol.id!=state.volumeId||!op->live())throw std::runtime_error("mixer");
        state.mixerApproved=true;
    }
    const auto query=[&](){
        auto time=session.GetTimelineProperties();
        auto liveInfo=session.GetPlaybackInfo();
        if(!liveInfo)throw std::runtime_error("player data");
        auto controls=liveInfo.Controls();
        if(!controls)throw std::runtime_error("controls");
        int64_t pos=time?time.Position().count():0,end=time?time.EndTime().count():0;
        const bool canSeek=controls.IsPlaybackPositionEnabled()&&pos>=0&&end>0&&pos<=end&&end<315360000000000LL;
        JsonObject facts;JsonArray allowed;
        auto allow=[&](std::wstring_view name){allowed.Append(JsonValue::CreateStringValue(name));};
        if(controls.IsPlayEnabled())allow(L"play");
        if(controls.IsPauseEnabled())allow(L"pause");
        if(canSeek){
            facts.SetNamedValue(L"position",JsonValue::CreateNumberValue(static_cast<double>(pos)/1e7));
            facts.SetNamedValue(L"duration",JsonValue::CreateNumberValue(static_cast<double>(end)/1e7));
            allow(L"backward");allow(L"forward");
        }
        if(vol.control&&!state.volumeId.empty()&&vol.id==state.volumeId){
            facts.SetNamedValue(L"volume",JsonValue::CreateNumberValue(std::round(vol.value*100.0f)));
            if(state.mixerApproved){allow(L"lower");allow(L"raise");}else allow(L"mixer");
        }
        auto status=liveInfo.PlaybackStatus();
        if(status==GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing ||
           status==GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused ||
           status==GlobalSystemMediaTransportControlsSessionPlaybackStatus::Stopped)
            facts.SetNamedValue(L"playing",JsonValue::CreateBooleanValue(status==GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing));
        facts.SetNamedValue(L"allowed",allowed);
        return facts;
    };
    if(inspect||approval)return query();
    auto liveInfo=session.GetPlaybackInfo();
    if(!liveInfo)throw std::runtime_error("inactive");
    auto controls=liveInfo.Controls();
    if(!controls)throw std::runtime_error("controls");
    if(!current(state,session)||!op->live())throw std::runtime_error("changed");
    bool accepted=false;
    if(op->action==L"play"&&controls.IsPlayEnabled()){
        sent=true;accepted=bounded(session.TryPlayAsync());
    }else if(op->action==L"pause"&&controls.IsPauseEnabled()){
        sent=true;accepted=bounded(session.TryPauseAsync());
    }else if((op->action==L"lower"||op->action==L"raise")&&state.mixerApproved&&vol.control&&vol.id==state.volumeId){
        auto live=volume(source);
        if(!live.control||live.id!=state.volumeId||!op->live())throw std::runtime_error("volume");
        const float level=std::clamp(live.value+(op->action==L"lower"?-0.05f:0.05f),0.0f,1.0f);
        sent=true;accepted=SUCCEEDED(live.control->SetMasterVolume(level,nullptr));
    }else if((op->action==L"backward"||op->action==L"forward")&&controls.IsPlaybackPositionEnabled()){
        auto timeline=session.GetTimelineProperties();
        if(!timeline)throw std::runtime_error("time");
        int64_t now=timeline.Position().count(),end=timeline.EndTime().count();
        if(now<0||end<=0||now>end||end>=315360000000000LL||!op->live())throw std::runtime_error("time");
        const int64_t next=std::clamp<int64_t>(now+(op->action==L"forward"?100000000LL:-100000000LL),0,end);
        sent=true;accepted=bounded(session.TryChangePlaybackPositionAsync(next));
    }
    if(!accepted||!op->live()||!current(state,session))throw std::runtime_error("rejected");
    if(vol.control)vol=volume(source);
    return query();
}

static void run(std::shared_ptr<Request> op,std::shared_ptr<Registry> state,std::shared_ptr<Context> owner) noexcept{
    auto& stateLock=owner->stateLock;auto& inventory=owner->inventory;auto& active=owner->active;
    bool sent=false;
    try{
        winrt::init_apartment(apartment_type::multi_threaded);
        struct Lease{std::shared_ptr<Registry>& ref;~Lease(){ref.reset();winrt::uninit_apartment();}}lease{state};
        JsonObject event;
        bool ok=false;
        try{
            if(!op->live())throw std::runtime_error("focus");
            if(op->action==L"list"){
                state->manager=bounded(Manager::RequestAsync());
                if(!state->manager)throw std::runtime_error("no manager");
                JsonArray items;
                size_t n=0;
                auto list=state->manager.GetSessions();if(!list)throw std::runtime_error("sessions");
                for(auto const& entry:list){
                    if(!entry)continue;
                    if(n>=32)break;
                    std::wstring source(entry.SourceAppUserModelId());
                    if(source.empty()||source.size()>256)continue;
                    auto label=source.substr(source.find_last_of(L"\\/")+1);
                    auto key=op->job+L"-"+std::to_wstring(++n);
                    JsonObject row;put(row,L"id",key);put(row,L"name",label);
                    state->list.emplace(key,entry);items.Append(row);
                }
                event.SetNamedValue(L"items",items);
            }else event.SetNamedValue(L"facts",operate(*state,op,sent));
            ok=op->live();
        }catch(...){ok=false;}
        put(event,L"type",L"player");put(event,L"job",op->job);
        event.SetNamedValue(L"ok",JsonValue::CreateBooleanValue(ok));
        event.SetNamedValue(L"issued",JsonValue::CreateBooleanValue(sent));
        auto json=to_string(event.Stringify());
        {
            std::lock_guard<std::mutex> guard(stateLock);
            if(active!=op||op->cancelled)return;
            active.reset();if(!ok)inventory.reset();
        }
        op->callback(reinterpret_cast<const uint8_t*>(json.data()),json.size());
    }catch(...){
        std::lock_guard<std::mutex> guard(stateLock);
        if(active==op){
            active.reset();inventory.reset();
            // Job is a native, Rust-generated hexadecimal ID.
            try{
                auto text=std::string("{\"type\":\"player\",\"ok\":false,\"job\":\"")+winrt::to_string(op->job)+"\"}";
                op->callback(reinterpret_cast<const uint8_t*>(text.data()),text.size());
            }catch(...){}
        }
    }
}
static JsonObject handle(const JsonObject& request,Emitter callback){
    auto& stateLock=context->stateLock;auto& inventory=context->inventory;auto& active=context->active;
    std::lock_guard<std::mutex> guard(stateLock);
    if(request.GetNamedString(L"type")==L"playerStop"){
        if(active)active->cancelled=true;
        active.reset();inventory.reset();return done();
    }
    if(!isFront()||!callback||active)return error(L"播放器未就绪");
    auto op=std::make_shared<Request>();op->callback=callback;op->job=request.GetNamedString(L"job");
    if(request.GetNamedString(L"type")==L"playerList"){
        inventory=std::make_shared<Registry>();
        op->action=L"list";
    }else{
        if(!inventory)return error(L"请刷新播放器");
        op->id=request.GetNamedString(L"id");op->action=request.GetNamedString(L"action");
    }
    active=op;
    try{std::thread(run,op,inventory,context).detach();}
    catch(...){active.reset();inventory.reset();return error(L"无法加载播放器");}
    return done();
}
}
