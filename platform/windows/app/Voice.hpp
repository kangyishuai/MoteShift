// Win32 recording and speech. A worker owns all waveIn buffers until reset.
#include <wincred.h>
#include <mmsystem.h>
#include <mmddk.h>
#include <sapi.h>
#include <atomic>
#include "../../SoundCheck.h"
#include "CheckRelease.hpp"
#include <thread>
#include <chrono>
#include <memory>
#include <algorithm>
#include <winrt/Windows.Security.Cryptography.h>
#include <winrt/Windows.Storage.Streams.h>

namespace {
JsonObject credential(const JsonObject& request) {
    const auto kind=request.GetNamedString(L"type");
    std::wstring slot(request.GetNamedString(L"slot"));
    if (slot.size()!=64 || slot.find_first_not_of(L"0123456789abcdef")!=std::wstring::npos)
        return error(L"凭据引用无效");
    slot=L"MoteShift/service/"+slot;
    if(kind==L"vaultGet"){
        PCREDENTIALW found=nullptr;
        if(!CredReadW(slot.c_str(),CRED_TYPE_GENERIC,0,&found)) {
            if(GetLastError()!=ERROR_NOT_FOUND) return error(L"无法读取凭据");
            JsonObject absent;absent.SetNamedValue(L"missing",JsonValue::CreateBooleanValue(true));return absent;
        }
        std::string text(reinterpret_cast<const char*>(found->CredentialBlob),found->CredentialBlobSize);
        CredFree(found);
        JsonObject out;
        put(out,L"value",to_hstring(text));
        SecureZeroMemory(text.data(),text.size());
        return out;
    }
    if(kind==L"vaultForget"){
        bool ok=CredDeleteW(slot.c_str(),CRED_TYPE_GENERIC,0)!=FALSE;
        return ok || GetLastError()==ERROR_NOT_FOUND ? done() : error(L"无法移除凭据");
    }
    if(kind!=L"vaultSet")return error(L"凭据操作不支持");
    auto text=to_string(request.GetNamedString(L"value"));
    if(text.empty() || text.size()>CRED_MAX_CREDENTIAL_BLOB_SIZE)return error(L"凭据长度错误");
    CREDENTIALW entry{};
    entry.Type=CRED_TYPE_GENERIC;
    entry.TargetName=slot.data();
    entry.CredentialBlob=reinterpret_cast<LPBYTE>(text.data());
    entry.CredentialBlobSize=static_cast<DWORD>(text.size());
    entry.Persist=CRED_PERSIST_LOCAL_MACHINE;
    const auto written=CredWriteW(&entry,0);
    SecureZeroMemory(text.data(),text.size());
    return written?done():error(L"未能写入凭据");
}

bool isFront() {
    DWORD pid=0;
    auto active=GetForegroundWindow();
    return active && GetWindowThreadProcessId(active,&pid)!=0 && pid==GetCurrentProcessId();
}

struct MoteWaveInput {UINT index; std::wstring path;};
std::map<std::wstring,MoteWaveInput> inputs;
std::wstring inputPath(UINT index){
    DWORD bytes=0;
    auto handle=reinterpret_cast<HWAVEIN>(static_cast<UINT_PTR>(index));
    if(waveInMessage(handle,DRV_QUERYDEVICEINTERFACESIZE,reinterpret_cast<DWORD_PTR>(&bytes),0)
       || bytes<sizeof(wchar_t) || bytes>65536)return {};
    std::vector<wchar_t> data(bytes/sizeof(wchar_t)+1);
    if(waveInMessage(handle,DRV_QUERYDEVICEINTERFACE,reinterpret_cast<DWORD_PTR>(data.data()),bytes))return {};
    return data.data();
}
JsonObject microphoneList(){
    inputs.clear();JsonArray list;
    for(UINT index=0;index<waveInGetNumDevs();++index){
        WAVEINCAPSW caps{};
        if(waveInGetDevCapsW(index,&caps,sizeof(caps)))continue;
        const auto path=inputPath(index);
        if(path.empty())continue;
        const auto key=std::to_wstring(++serial);
        inputs.emplace(key,MoteWaveInput{index,path});
        JsonObject item;put(item,L"id",key);put(item,L"name",caps.szPname);
        list.Append(item);
    }
    JsonObject result;result.SetNamedValue(L"items",list);return result;
}

JsonObject packetTimes(MSLevelMeter m,uint64_t held) {
    JsonObject result;
    result.SetNamedValue(L"packets",JsonValue::CreateNumberValue(m.packets));
    result.SetNamedValue(L"first_us",JsonValue::CreateNumberValue(static_cast<double>(m.first_us)));
    result.SetNamedValue(L"last_us",JsonValue::CreateNumberValue(static_cast<double>(m.last_us)));
    result.SetNamedValue(L"held_us",JsonValue::CreateNumberValue(static_cast<double>(held)));
    result.SetNamedValue(L"max_gap_us",m.packets>1?
        JsonValue::CreateNumberValue(static_cast<double>(m.max_gap_us)):JsonValue::CreateNullValue());
    return result;
}

struct Recording {
    HWND origin=GetForegroundWindow();
    MoteWaveInput endpoint{};
    bool active() const {return origin!=nullptr && origin==GetForegroundWindow() && isFront();}
    void erase() {
        if(!pcm.empty())SecureZeroMemory(pcm.data(),pcm.size());
        pcm.clear();
    }

    bool feedOnly=false,batteryOnly=false,checking=false,trackArrivals=false;
    MSCheckDecision checkDecision;
    std::shared_ptr<mote_check::Receipt> receipt;
    int holdSeconds=45;
    std::chrono::steady_clock::time_point armedAt=std::chrono::steady_clock::now();
    uint32_t sequence=0;
    Emitter emit;
    std::wstring job;
    std::atomic<bool> cancelled{false},finished{false};
    std::atomic<ULONGLONG> finishAt{0};
    std::vector<uint8_t> pcm;
    Recording(Emitter callback,std::wstring token):emit(callback),job(std::move(token)){}
    void send(const JsonObject& event) const {
        auto value=to_string(event.Stringify());
        emit(reinterpret_cast<const uint8_t*>(value.data()),value.size());
    }
    void state(std::wstring_view phase,std::wstring_view label,int level=0,
               mote_check::Checkpoint point=mote_check::Checkpoint::None,
               MSVoiceFormat format=MSFormatIdle) const {
        JsonObject event;
        put(event,L"type",checking?L"soundcheck":L"capture");put(event,L"phase",phase);put(event,L"job",job);
        if(!checking)put(event,L"label",label);
        if(checking&&phase==L"cancelled"&&receipt&&receipt->reusable()){
            const auto step=mote_check::name(point);
            if(const auto *issue=mote_check::formatIssue(point,format))
                put(event,L"checkpoint",to_hstring(std::string_view(issue)));
            else if(!step.empty())put(event,L"checkpoint",step);
        }
        event.SetNamedValue(L"level",JsonValue::CreateNumberValue(level));
        send(event);
    }
    void revoke() noexcept{
        if(checking&&!checkDecision.stop())return;
        if(cancelled.exchange(true)||!feedOnly)return;
        // May run on a PnP callback thread without a COM apartment. The
        // Rust job is hex only. Never touch the PCM vector on this path.
        try{
            std::string raw="{\"type\":\"feedAbort\",\"job\":\"";
            raw+=winrt::to_string(std::wstring_view(job));
            raw+="\"}";
            emit(reinterpret_cast<const uint8_t*>(raw.data()),raw.size());
        }catch(...){}
    }
    void finishBattery(int value) {
        if(!batteryOnly||finished.exchange(true))return;
        JsonObject event;put(event,L"type",L"battery_result");put(event,L"job",job);
        if(value>=0&&value<=100&&!cancelled&&active())event.SetNamedValue(L"value",JsonValue::CreateNumberValue(value));
        send(event);
    }
    void abort(std::wstring_view reason,mote_check::Checkpoint point=mote_check::Checkpoint::None,
               MSVoiceFormat format=MSFormatIdle){
        revoke();erase();
        if(batteryOnly){finishBattery(-1);return;}
        if(!finished.exchange(true))state(L"cancelled",reason,0,point,format);
    }
    void emitBlock(){
        if(!feedOnly)return;
        if(pcm.size()!=480 || cancelled||!active()){revoke();erase();return;}
        using winrt::Windows::Security::Cryptography::CryptographicBuffer;
        auto bytes=CryptographicBuffer::CreateFromByteArray(array_view<const uint8_t>(pcm));
        JsonObject event;
        put(event,L"type",L"audioPart");put(event,L"job",job);
        event.SetNamedValue(L"sequence",JsonValue::CreateNumberValue(sequence++));
        put(event,L"data",CryptographicBuffer::EncodeToBase64String(bytes));
        erase();if(!cancelled&&active())send(event);else revoke();
    }
    void deliver(const MSLevelMeter *arrivals=nullptr,uint64_t held=0){
        if(checking){abort(L"试音不交付音频");return;}
        if(feedOnly){
            if(cancelled||!active()||!sequence){abort(L"转接已取消");return;}
            JsonObject event;put(event,L"type",L"feedFinish");put(event,L"job",job);
            event.SetNamedValue(L"sequence",JsonValue::CreateNumberValue(sequence));
            if(!cancelled&&!finished.exchange(true))send(event);
            return;
        }
        if(cancelled || pcm.empty() || !active()) {abort(L"收音已取消或没有有效音频");return;}
        using winrt::Windows::Security::Cryptography::CryptographicBuffer;
        auto bytes=CryptographicBuffer::CreateFromByteArray(array_view<const uint8_t>(pcm));
        JsonObject event;
        put(event,L"type",L"pcm");put(event,L"job",job);
        if(trackArrivals&&arrivals&&arrivals->packets*480u==pcm.size())
            event.SetNamedValue(L"arrivals",packetTimes(*arrivals,held));
        put(event,L"data",CryptographicBuffer::EncodeToBase64String(bytes));
        erase();
        if(!cancelled && !finished.exchange(true))send(event);
    }
    ~Recording(){if(!pcm.empty())SecureZeroMemory(pcm.data(),pcm.size());}
};

std::shared_ptr<Recording> capture;
// A later battery read must not turn an earlier lost release into success.
// Keep only the latest job id and atomic status, never samples or a device.
std::shared_ptr<mote_check::Receipt> lastCheck;
bool captureBusy(){
    return (capture&&!capture->finished) || (lastCheck&&!lastCheck->reusable());
}
com_ptr<ISpVoice> speaker;
void computerCapture(std::shared_ptr<Recording> op){
    using namespace std::chrono;
    HWAVEIN device=nullptr;
    HANDLE pulse=nullptr;
    struct Buffers {
        std::array<std::array<int16_t,1600>,4> blocks{};
        std::array<WAVEHDR,4> headers{};
    };
    auto storage=std::make_unique<Buffers>();
    auto& blocks=storage->blocks;
    auto& headers=storage->headers;
    bool success=false;
    try {
        init_apartment(apartment_type::multi_threaded);
        WAVEFORMATEX format{WAVE_FORMAT_PCM,1,16000,32000,2,16,0};
        pulse=CreateEventW(nullptr,FALSE,FALSE,nullptr);
        if(!pulse || !op->active() || op->cancelled || inputPath(op->endpoint.index)!=op->endpoint.path || waveInOpen(&device,op->endpoint.index,&format,
                reinterpret_cast<DWORD_PTR>(pulse),0,CALLBACK_EVENT)!=MMSYSERR_NOERROR)
            throw std::runtime_error("open");
        for(size_t i=0;i<headers.size();++i) {
            auto& header=headers[i];
            header.lpData=reinterpret_cast<LPSTR>(blocks[i].data());
            header.dwBufferLength=static_cast<DWORD>(blocks[i].size()*sizeof(int16_t));
            if(waveInPrepareHeader(device,&header,sizeof(header)) || waveInAddBuffer(device,&header,sizeof(header)))
                throw std::runtime_error("buffer");
        }
        if(op->cancelled||!op->active()||inputPath(op->endpoint.index)!=op->endpoint.path||waveInStart(device))throw std::runtime_error("start");
        const auto start=GetTickCount64();
        auto lastPacket=start;
        size_t next=0;
        while(!op->cancelled && op->active()){
            const auto now=GetTickCount64();
            const auto finish=op->finishAt.load();
            const bool ending=finish!=0;
            // Admission is measured at the explicit finish request. Time
            // spent stopping the driver has a separate drain budget.
            if(ending){
                if(finish<start||finish-start>=90000||(finish>=lastPacket&&finish-lastPacket>=3000))
                    throw std::runtime_error("late finish");
                if(waveInStop(device)||waveInReset(device)||GetTickCount64()-finish>=8000)
                    throw std::runtime_error("stop");
            }else{
                if(now-start>=90000||now-lastPacket>=3000)throw std::runtime_error("lost");
                if(WaitForSingleObject(pulse,40)==WAIT_FAILED)throw std::runtime_error("wait");
                if(op->finishAt.load())continue;
                if(GetTickCount64()-lastPacket>=3000)throw std::runtime_error("lost");
            }
            for(size_t i=0;i<headers.size();++i){
                auto& h=headers[next];
                if(!(h.dwFlags&WHDR_DONE))break;
                if(op->cancelled||!op->active()||h.dwBytesRecorded>h.dwBufferLength || h.dwBytesRecorded%2 ||
                   op->pcm.size()>2880000)throw std::runtime_error("cancel");
                const size_t accepted=std::min<size_t>(h.dwBytesRecorded,2880000-op->pcm.size());
                if(accepted!=h.dwBytesRecorded&&!ending&&!op->finishAt.load())throw std::runtime_error("too long");
                if(accepted){
                    lastPacket=GetTickCount64();
                    auto bytes=reinterpret_cast<uint8_t*>(h.lpData);
                    op->pcm.insert(op->pcm.end(),bytes,bytes+accepted);
                    int peak=0;
                    for(size_t j=0;j<accepted/2;++j)peak=std::max(peak,std::abs(int(blocks[next][j])));
                    op->state(L"listening",L"正在听 · 再按一次 OK 完成",std::min(100,peak/110));
                }
                if(!ending && waveInAddBuffer(device,&h,sizeof(h)))throw std::runtime_error("late");
                next=(next+1)%headers.size();
            }
            if(ending){success=true;break;}
        }
    } catch(...) {success=false;}
    if(device){
        if(waveInReset(device)!=MMSYSERR_NOERROR) success=false;
        for(auto& h:headers){
            if((h.dwFlags&WHDR_PREPARED) && waveInUnprepareHeader(device,&h,sizeof(h))!=MMSYSERR_NOERROR)
                success=false;
        }
        if(waveInClose(device)!=MMSYSERR_NOERROR){
            // Never free a buffer a device may still own. Prevent another
            // capture in this process until the driver returns everything.
            op->cancelled=true;
            op->erase();
            try{op->state(L"cancelled",L"设备未确认关闭，请退出轻遥并检查系统录音状态");}catch(...){}
            for(int retry=0;retry<10;retry++){
                std::this_thread::sleep_for(milliseconds(100));
                waveInReset(device);
                for(auto& h:headers)
                    if(h.dwFlags&WHDR_PREPARED)waveInUnprepareHeader(device,&h,sizeof(h));
                if(waveInClose(device)==MMSYSERR_NOERROR){device=nullptr;break;}
            }
            if(device){(void)storage.release();return;}
            success=false;
        }
    }
    if(pulse)CloseHandle(pulse);
    SecureZeroMemory(blocks.data(),sizeof(blocks));
    try {
        if(success && !op->cancelled && op->finishAt.load()!=0 && GetTickCount64()-op->finishAt.load()<8000 &&
            inputPath(op->endpoint.index)==op->endpoint.path)op->deliver();else op->abort(L"电脑麦克风不可用、已超时或失焦");
    } catch(...) {op->erase();op->finished=true;}
}

} // namespace
#include "Bluetooth.hpp"
namespace {
static bool stopReading(){
    if(!speaker)return true;
    return speaker->Speak(nullptr,SPF_PURGEBEFORESPEAK,nullptr)==S_OK &&
        speaker->WaitUntilDone(100)==S_OK;
}

JsonObject voiceAction(const JsonObject& request,Emitter callback) {
    auto kind=request.GetNamedString(L"type");
    if(kind==L"inputs")return microphoneList();
    if(kind==L"inputs_clear"){inputs.clear();return done();}
    if(kind==L"foreground"){JsonObject out;out.SetNamedValue(L"active",JsonValue::CreateBooleanValue(isFront()));return out;}
    if(kind==L"speech_stop"){
        return stopReading()?done():error(L"未确认停读");
    }
    if(kind==L"soundcheck_idle"||kind==L"soundcheck_stop"){
        const auto job=request.GetNamedString(L"job",L"");
        if(!lastCheck||!lastCheck->owns(job))return error(L"试音轮次不符");
        const bool stop=kind==L"soundcheck_stop";
        const bool own=capture&&capture->checking&&capture->receipt==lastCheck;
        if(stop&&own)capture->revoke();
        auto status=lastCheck->status();
        if(status==mote_check::Release::Unknown)return error(L"未确认停止，请退出轻遥");
        const bool pending=status==mote_check::Release::Pending||(own&&!capture->finished);
        auto response=done();
        put(response,L"job",job);
        response.SetNamedValue(stop?L"pending":L"idle",JsonValue::CreateBooleanValue(stop?pending:!pending));
        return response;
    }
    if(kind==L"battery_stop"){
        if(capture&&capture->batteryOnly&&capture->job==request.GetNamedString(L"job",L"").c_str()){
            // This read has no audio inputs or notification subscriptions.
            // Retire its UI slot now. The worker owns any in-flight OS call.
            capture->revoke();
            capture->finished=true;
        }
        return done();
    }
    if(kind==L"voice_cancel"){
        if(capture && (!request.HasKey(L"job") || capture->job==request.GetNamedString(L"job").c_str())) capture->revoke();
        return stopReading()?done():error(L"未确认停读");
    }
    if(kind==L"voice_finish"){
        if(!capture||capture->batteryOnly||capture->checking||capture->finished||capture->cancelled||capture->job!=request.GetNamedString(L"job",L"").c_str())
            return error(L"本次电脑麦克风已结束");
        ULONGLONG empty=0;
        if(!capture->finishAt.compare_exchange_strong(empty,GetTickCount64()))return error(L"正在收尾");
        return done();
    }
    if(kind==L"speak") {
        if(captureBusy())return error(L"请先确认上一段已停止");
        if(!speaker && FAILED(CoCreateInstance(CLSID_SpVoice,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(speaker.put()))))
            return error(L"系统语音不可用");
        auto text=request.GetNamedString(L"text");
        if(text.empty() || text.size()>4096)return error(L"文字为空或过长");
        return SUCCEEDED(speaker->Speak(text.c_str(),SPF_ASYNC|SPF_IS_NOT_XML|SPF_PURGEBEFORESPEAK,nullptr))
            ?done():error(L"朗读失败");
    }
    if(kind==L"soundcheck_start"){
        if(!isFront() || captureBusy() || (speaker&&speaker->WaitUntilDone(0)!=S_OK)){
            JsonObject refused;
            put(refused,L"job",request.GetNamedString(L"job"));
            refused.SetNamedValue(L"started",JsonValue::CreateBooleanValue(false));
            return refused;
        }
        auto test=std::make_shared<Recording>(callback,std::wstring(request.GetNamedString(L"job")));
        test->checking=true;
        test->receipt=std::make_shared<mote_check::Receipt>(test->job);
        lastCheck=test->receipt;
        capture=test;
        try{mote_ble::start(test);}
        catch(...){
            test->revoke();test->receipt->complete(false);test->finished=true;
            return error(L"无法确认试音已停止");
        }
        return done();
    }
    if(!isFront() || captureBusy())return error(L"请回到轻遥并等待上一段停止");
    if(kind==L"battery_start"){
        if(speaker&&speaker->WaitUntilDone(0)!=S_OK)return error(L"请先结束朗读");
        auto power=std::make_shared<Recording>(callback,std::wstring(request.GetNamedString(L"job")));
        power->batteryOnly=true;
        capture=power;
        mote_ble::start(power);
        return done();
    }
    if(!stopReading())return error(L"请确认系统已停读");
    auto op=std::make_shared<Recording>(callback,std::wstring(request.GetNamedString(L"job")));
    if(request.GetNamedString(L"source")==L"computer"){
        auto selected=inputs.find(std::wstring(request.GetNamedString(L"input")));
        if(selected==inputs.end())return error(L"请重新核对输入设备");
        op->endpoint=selected->second;
        inputs.clear();
        capture=op;
        std::thread(computerCapture,op).detach();
        return done();
    }
    if(request.GetNamedString(L"source")==L"remote"){
        capture=op;
        op->feedOnly=request.GetNamedBoolean(L"feed",false);
        op->trackArrivals=!op->feedOnly&&!request.HasKey(L"wait")&&request.GetNamedBoolean(L"trackArrivals",false);
        const double hold=request.GetNamedNumber(L"wait",45);
        if(!op->feedOnly&&(hold==900||hold==3600||hold==90000))op->holdSeconds=static_cast<int>(hold);
        mote_ble::start(op);
        return done();
    }
    return error(L"未知音源");
}
}
