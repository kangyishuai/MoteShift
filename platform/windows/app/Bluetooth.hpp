// Receives only a paired RC003 already connected to this computer. Requires
// a Windows container match, GATT identity and an explicit physical start.
// No audio upload, keyboard injection or microphone-open command here.
#include <cfgmgr32.h>
#include <devpropdef.h>
extern "C" const DEVPROPKEY* ms_instance_key() noexcept;
extern "C" const DEVPROPKEY* ms_container_key() noexcept;
#include <mutex>
#include <condition_variable>
#include <winrt/Windows.Devices.Bluetooth.h>
#include <winrt/Windows.Devices.Bluetooth.GenericAttributeProfile.h>
#include <winrt/Windows.Devices.Enumeration.h>
#include "../../RemoteAudio.h"
#include "../../Battery.h"

namespace mote_ble {
using namespace winrt::Windows::Devices::Bluetooth;
using namespace winrt::Windows::Devices::Bluetooth::GenericAttributeProfile;
using namespace winrt::Windows::Devices::Enumeration;
using namespace winrt::Windows::Foundation;
using namespace winrt::Windows::Storage::Streams;
using winrt::Windows::Security::Cryptography::CryptographicBuffer;
using Clock=std::chrono::steady_clock;

static bool containerOf(const std::vector<wchar_t>& path,GUID& container) {
    DEVPROPTYPE type=0;
    ULONG size=0;
    if(CM_Get_Device_Interface_PropertyW(path.data(),ms_instance_key(),&type,nullptr,&size,0)!=CR_BUFFER_SMALL ||
        size<sizeof(wchar_t) || size>65536 || type!=DEVPROP_TYPE_STRING) return false;
    std::vector<wchar_t> instance(size/sizeof(wchar_t)+1);
    if(CM_Get_Device_Interface_PropertyW(path.data(),ms_instance_key(),&type,
        reinterpret_cast<PBYTE>(instance.data()),&size,0)!=CR_SUCCESS || type!=DEVPROP_TYPE_STRING)return false;
    DEVINST node{};
    if(CM_Locate_DevNodeW(&node,instance.data(),CM_LOCATE_DEVNODE_NORMAL)!=CR_SUCCESS)return false;
    size=sizeof(container);
    return CM_Get_DevNode_PropertyW(node,ms_container_key(),&type,reinterpret_cast<PBYTE>(&container),&size,0)==CR_SUCCESS
           && size==sizeof(container) && type==DEVPROP_TYPE_GUID && !IsEqualGUID(container,GUID_NULL);
}

static bool uniqueKeyboard(GUID& found,HANDLE* chosen=nullptr) {
    UINT count=0;
    if(GetRawInputDeviceList(nullptr,&count,sizeof(RAWINPUTDEVICELIST))!=0 || count>4096)return false;
    std::vector<RAWINPUTDEVICELIST> devices(count);
    const UINT got=GetRawInputDeviceList(devices.data(),&count,sizeof(RAWINPUTDEVICELIST));
    if(got==UINT(-1)||got>devices.size())return false;
    unsigned matches=0;
    for(UINT i=0;i<got;i++){
        if(devices[i].dwType!=RIM_TYPEKEYBOARD)continue;
        UINT chars=0;
        auto source=devices[i].hDevice;
        if(!source || GetRawInputDeviceInfoW(source,RIDI_DEVICENAME,nullptr,&chars)!=0 || !chars || chars>32768)return false;
        std::vector<wchar_t> path(static_cast<size_t>(chars)+1);
        if(GetRawInputDeviceInfoW(source,RIDI_DEVICENAME,path.data(),&chars)==UINT(-1))return false;
        HANDLE h=CreateFileW(path.data(),0,FILE_SHARE_READ|FILE_SHARE_WRITE,nullptr,OPEN_EXISTING,0,nullptr);
        if(h==INVALID_HANDLE_VALUE)return false;
        HIDD_ATTRIBUTES attributes{};
        attributes.Size=sizeof(attributes);
        bool read=HidD_GetAttributes(h,&attributes)!=FALSE;
        CloseHandle(h);
        if(!read)return false;
        if(attributes.VendorID!=0x2717||attributes.ProductID!=0x32b8)continue;
        if(++matches>1 || !containerOf(path,found))return false;
        if(chosen)*chosen=source;
    }
    return matches==1;
}

inline guid voiceId(uint32_t index){
    return guid{0xab5e0000U+index,0x5a21,0x4f05,{0xbc,0x7d,0xaf,0x01,0xf6,0x17,0xb6,0x64}};
}
inline guid standard(uint32_t value){
    return guid{value,0x0000,0x1000,{0x80,0,0,0x80,0x5f,0x9b,0x34,0xfb}};
}

struct StreamState {
    enum class Stage {Negotiating, Offer, Ready, Active, Ending, Closed};
    Stage stage=Stage::Negotiating;
    std::mutex guard;
    std::condition_variable wake;
    Clock::time_point readyUntil{},queryAt{};
    MSVoiceFormat format=MSFormatIdle;
    std::shared_ptr<Recording> recording;
    Signal decoder{};
    MSLevelMeter meter{};
    unsigned serial=0;
    Clock::time_point started{},stopped{},lastPacket{};
    bool failed=false;
    explicit StreamState(std::shared_ptr<Recording> session):recording(std::move(session)){}
    void reject() noexcept{failed=true;recording->revoke();}
    bool valid() const {
        return !recording->cancelled && !recording->finished && recording->active() && !failed;
    }
    void notification(bool control,const IBuffer& packet,Clock::time_point received) noexcept {
        try {
            if(!packet || packet.Length()>512 || !packet.Length()) {recording->revoke();return;}
            com_array<uint8_t> b;CryptographicBuffer::CopyToByteArray(packet,b);
            std::lock_guard<std::mutex> lock(guard);
            if(stage==Stage::Closed)return;
            if(!valid()){recording->revoke();return;}
            auto now=Clock::now();
            if(control) {
                if(b[0]==11 && (stage==Stage::Negotiating||stage==Stage::Offer)){
                    const auto action=ms_format_receive(&format,b.data(),b.size(),received>=queryAt);
                    if(action==MSFormatDuplicate)return;
                    if(action!=MSFormatEnableAudio){reject();return;}
                    stage=Stage::Offer;
                }else if (b[0]==4){
                    if(stage!=Stage::Ready || now>=readyUntil || b.size()<4 || b[1]!=3 || b[2]!=2 || !b[3] || b[3]>128){
                        reject();return;
                    }
                    if(received>now){reject();return;}
                    serial=b[3];started=received;stage=Stage::Active;
                    wake.notify_one();
                    recording->state(L"starting",L"按键已收到，等待首帧");
                }else if(b[0]==10 && (stage==Stage::Active||stage==Stage::Ending)) {
                    if(b.size()<7 || b[1]!=2 || b[2]*256u+b[3]!=decoder.samples/240 ||
                       !syncSignal(&decoder,static_cast<int16_t>(b[4]*256+b[5]),b[6]))reject();
                }else if(b[0]==0 && (stage==Stage::Active||stage==Stage::Ending)){
                    using namespace std::chrono;
                    const bool draining=stage==Stage::Ending;
                    if(!ms_meter_ordered(draining?stopped:started,received,now)||
                       (!draining&&decoder.samples&&!ms_remote_release_covers(lastPacket,received))){
                        reject();return;
                    }
                    const auto at=static_cast<uint64_t>(duration_cast<microseconds>(received-started).count());
                    const auto handled=static_cast<uint64_t>(duration_cast<microseconds>(now-started).count());
                    int edge=recording->checking?ms_meter_release(b.data(),b.size(),draining,at,handled)
                                                :ms_remote_release(b.data(),b.size(),draining,at,handled);
                    if(edge<0){reject();return;}
                    if(!edge)return;
                    serial=0;stopped=received;stage=Stage::Ending;
                }else if(b[0]==12)reject();
                return;
            }
            if(stage!=Stage::Active && stage!=Stage::Ending)return;
            if(stage==Stage::Ending && now-stopped>=std::chrono::milliseconds(80))return;
            using namespace std::chrono;
            if(!ms_meter_ordered(decoder.samples?lastPacket:started,received,now)){reject();return;}
            if(recording->checking){
                if(now-started>=seconds(6)){
                    if(stage!=Stage::Ending)reject();
                    return;
                }
                const auto elapsed=static_cast<uint64_t>(duration_cast<microseconds>(received-started).count());
                if(stage==Stage::Ending && !ms_meter_before_tail(elapsed,
                    static_cast<uint64_t>(duration_cast<microseconds>(stopped-started).count())))return;
                int level=ms_meter_packet(&meter,&decoder,b.data(),b.size(),elapsed);
                if(level<0){reject();return;}
                lastPacket=received;
                if(meter.packets%6==1)recording->state(L"listening",L"",level);
                return;
            }
            const bool draining=stage==Stage::Ending;
            const auto release=draining?static_cast<uint64_t>(duration_cast<microseconds>(stopped-started).count()):0;
            const auto handled=static_cast<uint64_t>(duration_cast<microseconds>(now-started).count());
            int window=ms_remote_window(draining,release,handled);
            if(!window)return;
            int16_t decoded[240];
            if(window<0 || !ms_remote_frame(&decoder,b.data(),b.size(),decoded)){reject();return;}
            lastPacket=received;
            if(recording->trackArrivals)
                ms_packet_arrived(&meter,static_cast<uint64_t>(duration_cast<microseconds>(received-started).count()));
            unsigned peak=0;
            for(int sample:decoded){
                peak=std::max(peak,static_cast<unsigned>(std::abs(sample)));
                auto u=static_cast<uint16_t>(sample);
                recording->pcm.push_back(static_cast<uint8_t>(u&255));
                recording->pcm.push_back(static_cast<uint8_t>(u>>8));
            }
            recording->emitBlock();
            if((decoder.samples/240)%6==1)recording->state(L"listening",L"正在听 · 松开结束",int(std::min(100u,peak/110)));
        } catch(...) {recording->revoke();}
    }
};

// Block only on the worker, never the window thread. Cancellation is best
// effort at the OS layer; no late result is eligible to start another request.
template<class Op> auto bounded(const Op& action,Clock::time_point until=Clock::time_point::max()) {
    auto limit=std::min(until,Clock::now()+std::chrono::seconds(5));
    auto left=std::chrono::duration_cast<TimeSpan>(limit-Clock::now());
    if(left<=TimeSpan::zero()||action.wait_for(left)!=AsyncStatus::Completed){
        action.Cancel();
        throw std::runtime_error("timeout");
    }
    return action.GetResults();
}

inline GattDeviceService service(BluetoothLEDevice const& remote,guid id,Clock::time_point until=Clock::time_point::max()) {
    auto list=bounded(remote.GetGattServicesForUuidAsync(id,BluetoothCacheMode::Uncached),until);
    if(list.Status()!=GattCommunicationStatus::Success || list.Services().Size()!=1)throw std::runtime_error("service");
    return list.Services().GetAt(0);
}
inline GattCharacteristic channel(GattDeviceService const& s,guid id,Clock::time_point until=Clock::time_point::max()) {
    auto found=bounded(s.GetCharacteristicsForUuidAsync(id,BluetoothCacheMode::Uncached),until);
    if(found.Status()!=GattCommunicationStatus::Success||found.Characteristics().Size()!=1)throw std::runtime_error("channel");
    return found.Characteristics().GetAt(0);
}
inline std::string read(GattCharacteristic const& item,Clock::time_point until){
    auto value=bounded(item.ReadValueAsync(BluetoothCacheMode::Uncached),until);
    if(value.Status()!=GattCommunicationStatus::Success||value.Value().Length()>128)throw std::runtime_error("identity");
    com_array<uint8_t> bytes;
    CryptographicBuffer::CopyToByteArray(value.Value(),bytes);
    return {reinterpret_cast<const char*>(bytes.data()),bytes.size()};
}
inline bool notify(const GattCharacteristic& c,bool enable) {
    return bounded(c.WriteClientCharacteristicConfigurationDescriptorAsync(enable ?
        GattClientCharacteristicConfigurationDescriptorValue::Notify :
        GattClientCharacteristicConfigurationDescriptorValue::None))==GattCommunicationStatus::Success;
}

// In a live relay any HID arrival or removal retires the source. A new
// short recording must verify the actual input association again.
struct HidWatch {
    using Weak=std::weak_ptr<Recording>;
    std::unique_ptr<Weak> client;
    HCMNOTIFICATION handle{};
    static DWORD CALLBACK notify(HCMNOTIFICATION,PVOID raw,CM_NOTIFY_ACTION,PCM_NOTIFY_EVENT_DATA,DWORD) noexcept{
        if(auto op=static_cast<Weak*>(raw)->lock())op->revoke();
        return ERROR_SUCCESS;
    }
    bool begin(const std::shared_ptr<Recording>& op){
        CM_NOTIFY_FILTER filter{};
        filter.cbSize=sizeof(filter);
        filter.FilterType=CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE;
        HidD_GetHidGuid(&filter.u.DeviceInterface.ClassGuid);
        client=std::make_unique<Weak>(op);
        return CM_Register_Notification(&filter,client.get(),notify,&handle)==CR_SUCCESS;
    }
    bool close()noexcept{
        auto owned=handle;
        handle=nullptr;
        if(!owned)return true;
        if(CM_Unregister_Notification(owned)==CR_SUCCESS)return true;
        (void)client.release(); // Never free callback state while registered.
        return false;
    }
    ~HidWatch(){close();}
};

// The callback guard has retired this stream before reading the aggregate.
// Nothing from a checking job goes through Recording::deliver or emitBlock.
inline void finishCheck(const StreamState& state){
    using namespace std::chrono;
    const auto& op=state.recording;
    const auto& m=state.meter;
    const auto& d=state.decoder;
    auto us=static_cast<uint64_t>(duration_cast<microseconds>(state.stopped-state.started).count());
    if(!op->checking||!op->receipt||!op->receipt->reusable()||
       !ms_meter_end(&m,&d,us,state.serial==0)||op->cancelled||!op->active()){
        op->abort(L"未确认正常松键");return;
    }
    JsonObject data;put(data,L"type",L"soundcheck");put(data,L"phase",L"end");put(data,L"job",op->job);
    data.SetNamedValue(L"packets",JsonValue::CreateNumberValue(m.packets));
    data.SetNamedValue(L"samples",JsonValue::CreateNumberValue(d.samples));
    data.SetNamedValue(L"peak",JsonValue::CreateNumberValue(d.peak));
    data.SetNamedValue(L"clipped",JsonValue::CreateNumberValue(d.clipped));
    data.SetNamedValue(L"held_us",JsonValue::CreateNumberValue(static_cast<double>(us)));
    data.SetNamedValue(L"first_us",m.packets?JsonValue::CreateNumberValue(static_cast<double>(m.first_us)):JsonValue::CreateNullValue());
    data.SetNamedValue(L"last_us",m.packets?JsonValue::CreateNumberValue(static_cast<double>(m.last_us)):JsonValue::CreateNullValue());
    data.SetNamedValue(L"max_gap_us",m.packets>1?JsonValue::CreateNumberValue(static_cast<double>(m.max_gap_us)):JsonValue::CreateNullValue());
    data.SetNamedValue(L"released",JsonValue::CreateBooleanValue(true));
    if(op->cancelled||!op->active()){op->abort(L"试音已中止");return;}
    if(!op->checkDecision.finish()){op->abort(L"试音已取消");return;}
    if(!op->finished.exchange(true))op->send(data);
}

struct Teardown {
    mote_check::Cleanup cleanup;
    std::shared_ptr<StreamState> report;
    mote_check::Checkpoint checkpoint=mote_check::Checkpoint::Group;
    MSVoiceFormat format=MSFormatIdle;
};

inline void run(BluetoothLEDevice device,std::shared_ptr<Recording> op,GUID container,Teardown& end) {
    using namespace std::chrono;
    auto state=std::make_shared<StreamState>(op);
    GattCharacteristic control{nullptr},audio{nullptr},tx{nullptr};
    event_token ack{},frames{},accessToken{},linkToken{};
    bool controlHook=false,audioHook=false,accessHook=false,linkHook=false;
    auto subscribe=[&](const GattCharacteristic& c){
        try{return notify(c,true);}
        catch(...){end.cleanup.fail();throw;}
    };
    DeviceAccessInformation access{nullptr};
    auto setupDeadline=(op->batteryOnly||op->checking)?op->armedAt+seconds(30):Clock::now()+seconds(36);
    bool ok=false;
    auto same=[&](){
        GUID current{};
        return op->active() && !op->cancelled && device.ConnectionStatus()==BluetoothConnectionStatus::Connected
            && device.DeviceInformation().Pairing().IsPaired()
            && device.DeviceAccessInformation().CurrentStatus()==DeviceAccessStatus::Allowed
            && uniqueKeyboard(current) && IsEqualGUID(container,current);
    };
    auto check=[&](){
        try{
            if(Clock::now()>=setupDeadline || !same())throw std::runtime_error("cancelled");
        }catch(...){
            // Even inside optional battery discovery, a failed identity,
            // permission or focus check permanently retires this operation.
            op->revoke();
            throw;
        }
    };
    HidWatch watcher;
    try{
        if(!op->batteryOnly&&!op->checking&&!watcher.begin(op))throw std::runtime_error("device notifications");
        check();
        access=device.DeviceAccessInformation();
        accessToken=access.AccessChanged([op](const DeviceAccessInformation&, const DeviceAccessChangedEventArgs& args){
            try{if(args.Status()!=DeviceAccessStatus::Allowed)op->revoke();}
            catch(...){op->revoke();}
        });
        accessHook=true;
        linkToken=device.ConnectionStatusChanged([op](const BluetoothLEDevice& peer, const winrt::Windows::Foundation::IInspectable&){
            try{if(peer.ConnectionStatus()!=BluetoothConnectionStatus::Connected)op->revoke();}
            catch(...){op->revoke();}
        });
        linkHook=true;
        check();
        end.checkpoint=mote_check::Checkpoint::Profile;
        auto info=service(device,standard(0x180a),setupDeadline);
        auto field=[&](uint32_t id){
            check();auto item=channel(info,standard(id),setupDeadline);
            check();return read(item,setupDeadline);
        };
        auto model=field(0x2a24);
        auto pnp=field(0x2a50);
        auto vendor=field(0x2a29);
        if((model!="RC003"&&model!="RC003-MS") || (vendor!="MIOM" && vendor.find("Xiaomi")==std::string::npos)
          || !ms_rc003_pnp(reinterpret_cast<const uint8_t*>(pnp.data()),pnp.size()))throw std::runtime_error("profile");
        check();
        int level=-1;
        if(!op->checking){
            try{
                auto battery=service(device,standard(0x180f),setupDeadline);
                check();
                auto power=channel(battery,standard(0x2a19),setupDeadline);
                check();
                auto reply=bounded(power.ReadValueAsync(BluetoothCacheMode::Uncached),setupDeadline);
                if(reply.Status()==GattCommunicationStatus::Success&&reply.Value().Length()==1){
                    com_array<uint8_t> bytes;
                    CryptographicBuffer::CopyToByteArray(reply.Value(),bytes);
                    level=ms_battery_level(bytes.data(),bytes.size());
                }
            }catch(...){
                if(op->cancelled)throw;
                // An absent optional characteristic does not disable voice.
            }
        }
        check();
        if(op->batteryOnly){
            // No access to the voice service or notification controls.
            if(accessHook){access.AccessChanged(accessToken);accessHook=false;}
            if(linkHook){device.ConnectionStatusChanged(linkToken);linkHook=false;}
            check();
            op->finishBattery(level);
            return;
        }
        if(level>=0){
            JsonObject event;put(event,L"type",L"battery");put(event,L"job",op->job);
            event.SetNamedValue(L"value",JsonValue::CreateNumberValue(level));
            op->send(event);
        }
        end.checkpoint=mote_check::Checkpoint::Channels;
        check();auto voice=service(device,voiceId(1));
        check();tx=channel(voice,voiceId(2));check();audio=channel(voice,voiceId(3));check();control=channel(voice,voiceId(4));
        if(!same())throw std::runtime_error("disconnected");
        end.checkpoint=mote_check::Checkpoint::Control;
        ack=control.ValueChanged([state](const GattCharacteristic&,const GattValueChangedEventArgs& a){
            auto received=Clock::now();
            state->notification(true,a.CharacteristicValue(),received);
        });
        controlHook=true;
        if(!subscribe(control) || !same())throw std::runtime_error("subscribe");
        end.checkpoint=mote_check::Checkpoint::Format;
        const std::array<uint8_t,6> offer{10,1,0,0,3,3};
        auto packet=CryptographicBuffer::CreateFromByteArray(offer);
        GattCommunicationStatus sent;
        // Only admit responses that arrived after WinRT returned the
        // operation. A synchronous early reply is ambiguous. Always await
        // this one write outside the lock, including after cancellation.
        check();
        try{
            auto write=tx.WriteValueAsync(packet,GattWriteOption::WriteWithoutResponse);
            const auto issued=Clock::now();
            {
                std::lock_guard<std::mutex> lock(state->guard);
                state->queryAt=issued;
                if(state->valid()&&!ms_format_begin(&state->format,true))state->reject();
            }
            sent=bounded(write);
        }catch(...){end.cleanup.fail();throw;}
        if(sent!=GattCommunicationStatus::Success){
            end.format=MSFormatWrite;
            throw std::runtime_error("offer");
        }
        auto deadline=Clock::now()+seconds(10);
        while(op->active() && !op->cancelled &&
              device.ConnectionStatus()==BluetoothConnectionStatus::Connected) {
            bool enable=false;
            {
                std::lock_guard<std::mutex> lock(state->guard);
                if(!state->valid())break;
                auto now=Clock::now();
                if(state->stage==StreamState::Stage::Ending){
                    if(state->stopped-state->started>=seconds(op->checking?6:65))break;
                    if(now-state->stopped>=milliseconds(80)){ok=op->checking||state->decoder.peak>0;break;}
                }else if(state->stage==StreamState::Stage::Active){
                    if(now-state->started>=seconds(op->checking?6:65))break;
                }else if(now>=deadline){
                    if(state->stage==StreamState::Stage::Negotiating)ms_format_expire(&state->format);
                    break;
                }
                if(state->stage==StreamState::Stage::Offer) enable=true;
            }
            if(enable){
                if(!same()||Clock::now()>=deadline)break;
                end.checkpoint=mote_check::Checkpoint::Audio;
                frames=audio.ValueChanged([state](const GattCharacteristic&,const GattValueChangedEventArgs& a){
                    auto received=Clock::now();
                    state->notification(false,a.CharacteristicValue(),received);
                });
                audioHook=true;
                if(op->cancelled||!subscribe(audio)||!same())break;
                std::lock_guard<std::mutex> lock(state->guard);
                if(!state->valid()||!ms_format_accepted(state->format))break;
                state->stage=StreamState::Stage::Ready;
                deadline=(op->holdSeconds>45?op->armedAt:Clock::now())+seconds(op->holdSeconds);
                if(Clock::now()>=deadline)break;
                state->readyUntil=deadline;
                end.checkpoint=mote_check::Checkpoint::Wait;
                op->state(L"ready",L"按住遥控器语音键，说完松开");
            }
            std::unique_lock<std::mutex> waitLock(state->guard);
            if(state->stage==StreamState::Stage::Ready&&op->holdSeconds>45){
                state->wake.wait_for(waitLock,milliseconds(240),[&](){
                    return state->stage!=StreamState::Stage::Ready||op->cancelled.load();
                });
            }else{
                waitLock.unlock();
                std::this_thread::sleep_for(milliseconds(20));
            }
        }
    }catch(...){ok=false;}
    unsigned stream=0;
    {
        std::lock_guard<std::mutex> lock(state->guard);
        ok=ok && state->valid();
        stream=state->serial;
        if(end.format==MSFormatIdle&&ms_format_issue(state->format)){
            end.format=state->format;
            if((end.checkpoint==mote_check::Checkpoint::Control&&state->format==MSFormatEarly)||
               (end.checkpoint==mote_check::Checkpoint::Audio&&
                (state->format==MSFormatConflict||state->format==MSFormatEarly)))
                end.checkpoint=mote_check::Checkpoint::Format;
        }
        if(state->stage==StreamState::Stage::Active||state->stage==StreamState::Stage::Ending)
            end.checkpoint=mote_check::Checkpoint::Stream;
        state->stage=StreamState::Stage::Closed;
    }
    try {
        if(op->feedOnly&&(!ok||!same()||!op->sequence)){op->revoke();ok=false;}
        if(op->feedOnly && ok && op->sequence){
            JsonObject tail;put(tail,L"type",L"feedTail");put(tail,L"job",op->job);
            tail.SetNamedValue(L"sequence",JsonValue::CreateNumberValue(op->sequence));op->send(tail);
        }
    }catch(...){ok=false;}
    if(!ok)op->revoke();
    // Retire every callback and both subscriptions even if an earlier
    // operation fails. A timed-out enable could still arrive after disable.
    auto& cleanup=end.cleanup;
    cleanup.attempt([&](){if(controlHook)control.ValueChanged(ack);return true;});
    cleanup.attempt([&](){if(audioHook)audio.ValueChanged(frames);return true;});
    cleanup.channels([&](){
        if(!stream)return true;
        if(!tx||device.ConnectionStatus()!=BluetoothConnectionStatus::Connected)return false;
        const std::array<uint8_t,2> close{13,static_cast<uint8_t>(stream)};
        return bounded(tx.WriteValueAsync(CryptographicBuffer::CreateFromByteArray(close),
            GattWriteOption::WriteWithoutResponse))==GattCommunicationStatus::Success;
    },[&](){return !audioHook||notify(audio,false);},
      [&](){return !controlHook||notify(control,false);});
    cleanup.attempt([&](){if(accessHook)access.AccessChanged(accessToken);return true;});
    cleanup.attempt([&](){if(linkHook)device.ConnectionStatusChanged(linkToken);return true;});
    if(!cleanup.clean())op->revoke();
    try{
        if(ok && cleanup.clean() && same()){
            if(op->checking)end.report=state;
            else if(op->trackArrivals&&!stream&&state->stopped>=state->started){
                using namespace std::chrono;
                op->deliver(&state->meter,static_cast<uint64_t>(duration_cast<microseconds>(state->stopped-state->started).count()));
            }else op->deliver();
        }else if(!op->checking)op->abort(L"已取消或未确认遥控器的身份、权限和音频格式");
    }catch(...){
        if(!op->checking)op->abort(L"无法确认蓝牙收尾，未提交");
        else op->revoke();
    }
}

inline fire_and_forget start(std::shared_ptr<Recording> op){
    HidWatch watch;
    Teardown end;
    BluetoothLEDevice remote{nullptr};
    bool openingPending=false,entered=false,returned=false;
    try {
        GUID container{};
        if(!uniqueKeyboard(container))throw std::runtime_error("no unique keyboard");
        auto query=BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected);
        auto props=single_threaded_vector<hstring>({L"System.Devices.ContainerId",L"System.Devices.Aep.ContainerId"});
        // Keep the OS object alive until completion or cancellation. A
        // stopped battery job cannot re-enter voice or release a later job.
        apartment_context ui;
        if((op->batteryOnly||op->checking)&&!watch.begin(op))throw std::runtime_error("no watcher");
        auto until=op->armedAt+std::chrono::seconds(30);
        auto discovery=DeviceInformation::FindAllAsync(query,props,DeviceInformationKind::AssociationEndpoint);
        DeviceInformationCollection list{nullptr};
        if(op->batteryOnly||op->checking){
            co_await resume_background();
            list=bounded(discovery,until);
            co_await ui;
        }else list=co_await discovery;
        hstring selected;
        for(auto const& candidate:list){
            if(!candidate.Pairing().IsPaired())continue;
            bool hit=false,conflict=false;
            for(auto name:{L"System.Devices.ContainerId",L"System.Devices.Aep.ContainerId"}){
                auto v=candidate.Properties().TryLookup(name);
                if(!v)continue;
                auto property=v.try_as<IPropertyValue>();
                if(!property||property.Type()!=PropertyType::Guid){conflict=true;continue;}
                auto value=property.GetGuid();
                if(IsEqualGUID(static_cast<GUID const&>(value),container))hit=true;
                else conflict=true;
            }
            if(!hit)continue;
            if(conflict||!selected.empty()||candidate.Id().empty())throw std::runtime_error("ambiguous");
            selected=candidate.Id();
        }
        if(selected.empty()||!op->active()||op->cancelled)throw std::runtime_error("not found");
        end.checkpoint=mote_check::Checkpoint::Access;
        if(op->batteryOnly||op->checking){
            GUID current{};
            if(!uniqueKeyboard(current)||!IsEqualGUID(container,current)||
               Clock::now()>=op->armedAt+std::chrono::seconds(30)||
               DeviceAccessInformation::CreateFromId(selected).CurrentStatus()!=DeviceAccessStatus::Allowed)
                throw std::runtime_error("battery unavailable");
        }
        // FromIdAsync must be initiated on the UI thread.
        if(!op->active()||op->cancelled)throw std::runtime_error("cancelled");
        end.checkpoint=mote_check::Checkpoint::Open;
        openingPending=true;
        auto opening=BluetoothLEDevice::FromIdAsync(selected);
        if(op->batteryOnly||op->checking){
            co_await resume_background();
            remote=bounded(opening,until);
        }else{
            remote=co_await opening;
            co_await resume_background();
        }
        openingPending=false;
        if(!remote)throw std::runtime_error("not connected");
        if(!op->active()||op->cancelled||remote.DeviceId()!=selected||
           ((op->batteryOnly||op->checking)&&Clock::now()>=until))throw std::runtime_error("changed");
        entered=true;
        end.cleanup.starting();
        run(remote,op,container,end);
        returned=true;
    }catch(...){
        if(op->checking&&(openingPending||entered))end.cleanup.fail();
        op->revoke();
    }
    // No receipt or sound-check report until the OS calls have returned.
    // A successful write without response only confirms local handoff.
    end.cleanup.handles([&](){if(remote)remote.Close();return true;},[&](){return watch.close();});
    try{
        if(op->checking){
            if(!op->receipt||!op->receipt->complete(end.cleanup.released())||!op->receipt->reusable()){
                op->abort(L"无法确认试音停止，请退出轻遥");
            }else if(end.report&&returned){
                finishCheck(*end.report);
            }else op->abort(L"已取消或未确认遥控器状态",end.checkpoint,end.format);
        }else if(!returned)op->abort(L"未能核对同一台遥控器，未启动语音");
    }catch(...){
        op->revoke();op->erase();op->finished=true;
    }
}
}
