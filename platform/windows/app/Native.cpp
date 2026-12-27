// Win32 desktop operations. Only invoke from the owning UI thread.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#define UNICODE
#define _UNICODE
#include <windows.h>
#include <roapi.h>
#include <shellapi.h>
#include <commdlg.h>
#include <winrt/base.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Data.Json.h>
#include <array>
#include <fstream>
#include <filesystem>
#include <map>
#include <string>
#include <cstring>
#include <vector>
#include <atomic>
#include <memory>
extern "C" {
#include <hidsdi.h>
}
using namespace winrt;
using namespace winrt::Windows::Data::Json;
using namespace std::literals;
namespace fs=std::filesystem;
using PermitCheck=int32_t(*)();
using Emitter=void(*)(const uint8_t*,size_t);

namespace {
JsonObject error(const wchar_t* msg) {
    JsonObject out;
    out.SetNamedValue(L"error",JsonValue::CreateStringValue(msg));
    return out;
}
JsonObject done() {
    JsonObject out;
    out.SetNamedValue(L"ok",JsonValue::CreateBooleanValue(true));
    return out;
}
void put(JsonObject const& dest, const wchar_t* field, std::wstring_view text) {
    dest.SetNamedValue(field,JsonValue::CreateStringValue(text));
}
struct WindowRef {HWND window;DWORD pid;DWORD thread;ULONGLONG until;std::shared_ptr<std::atomic<bool>> life;};
std::map<std::wstring,WindowRef> windows;
HWINEVENTHOOK lifecycle=nullptr;
std::map<std::wstring,WindowRef> switchWindows;
HWINEVENTHOOK switchLifetime=nullptr;
std::wstring switchOwner;
void clearSwitch(){
    if(switchLifetime)UnhookWinEvent(switchLifetime);
    switchLifetime=nullptr;
    for(auto& pair:switchWindows)*pair.second.life=false;
    switchWindows.clear();
    switchOwner.clear();
}
void clearInventory(){
    if(lifecycle)UnhookWinEvent(lifecycle);
    lifecycle=nullptr;
    for(auto& pair:windows)*pair.second.life=false;
    windows.clear();
}
void CALLBACK destroyed(HWINEVENTHOOK watcher,DWORD,HWND hwnd,LONG object,LONG child,DWORD,DWORD){
    if((lifecycle!=watcher&&switchLifetime!=watcher)||object!=OBJID_WINDOW||child!=0)return;
    auto& table=switchLifetime==watcher?switchWindows:windows;
    for(auto it=table.begin();it!=table.end();){
        if(it->second.window==hwnd){*it->second.life=false;it=table.erase(it);}else ++it;
    }
}
unsigned long long serial=0;
static bool excluded(const wchar_t* path,const std::wstring& app,const JsonArray& blocked){
    for(auto const& item:blocked){
        std::wstring name(item.GetString());
        while(!name.empty()&&(name.back()==L'\\'||name.back()==L'/'))name.pop_back();
        if(name.empty())continue;
        const auto same=[&](LPCWSTR s){return CompareStringOrdinal(name.c_str(),-1,s,-1,TRUE)==CSTR_EQUAL;};
        auto filename=fs::path(name).filename().wstring();
        if(same(path)||same(app.c_str())||same(fs::path(path).filename().c_str())||
           CompareStringOrdinal(filename.c_str(),-1,fs::path(path).filename().c_str(),-1,TRUE)==CSTR_EQUAL)return true;
    }
    return false;
}
static bool ordinaryProcess(HANDLE process){
    HANDLE access=nullptr;
    if(!OpenProcessToken(process,TOKEN_QUERY,&access))return false;
    TOKEN_ELEVATION elevation{};DWORD used=0;
    const bool ordinary=GetTokenInformation(access,TokenElevation,&elevation,sizeof(elevation),&used)&&!elevation.TokenIsElevated;
    CloseHandle(access);
    return ordinary;
}
struct Scan{JsonArray items;JsonArray blocked;bool strict=false;bool failed=false;bool local=false;};
static BOOL CALLBACK enumerate(HWND hwnd,LPARAM opaque) {
    auto& scan=*reinterpret_cast<Scan*>(opaque);
    try {
        if (!IsWindowVisible(hwnd) || GetWindow(hwnd,GW_OWNER) ||
            (GetWindowLongPtrW(hwnd,GWL_EXSTYLE)&WS_EX_TOOLWINDOW)) return TRUE;
        DWORD pid=0;
        auto thread=GetWindowThreadProcessId(hwnd,&pid);
        if(!thread || !pid || pid==GetCurrentProcessId()) return TRUE;
        const bool minimized=IsIconic(hwnd)!=FALSE;
        if(scan.strict&&((minimized&&!scan.local)||!IsWindowEnabled(hwnd)||GetLastActivePopup(hwnd)!=hwnd||IsHungAppWindow(hwnd)))return TRUE;
        std::wstring app=L"应用";
        HANDLE process=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,FALSE,pid);
        if(process) {
            wchar_t full[2048]{};
            DWORD length=2048;
            const bool ok=(!scan.strict||ordinaryProcess(process))&&QueryFullProcessImageNameW(process,0,full,&length)!=FALSE;
            CloseHandle(process);
            if(ok){
                app=fs::path(full).stem().wstring();
                if(scan.strict&&excluded(full,app,scan.blocked))return TRUE;
            }else if(scan.strict)return TRUE;
        }else if(scan.strict)return TRUE;
        wchar_t title[256]{};
        const int count=GetWindowTextLengthW(hwnd);
        if(count<=0||count>=256||GetWindowTextW(hwnd,title,256)!=count)return TRUE;
        auto& table=scan.local?switchWindows:windows;
        std::wstring id=std::to_wstring(++serial);
        table.emplace(id,WindowRef{hwnd,pid,thread,GetTickCount64()+30000,std::make_shared<std::atomic<bool>>(true)});
        JsonObject row;
        put(row,L"id",id);put(row,L"app",app);put(row,L"bundle",app);
        put(row,L"title",title);
        row.SetNamedValue(L"exact",JsonValue::CreateBooleanValue(true));
        row.SetNamedValue(L"hidden",JsonValue::CreateBooleanValue(!scan.local&&minimized));
        if(scan.local)row.SetNamedValue(L"minimized",JsonValue::CreateBooleanValue(minimized));
        scan.items.Append(row);
        return table.size()<150;
    } catch(...) {scan.failed=true;return FALSE;}
}

JsonObject copyText(std::wstring text,PermitCheck check=nullptr) {
    if (text.empty() || text.size()>65536 || text.find(L'\0')!=std::wstring::npos)
        return error(L"文字内容为空或超长");
    size_t bytes=(text.size()+1)*sizeof(wchar_t);
    HGLOBAL h=GlobalAlloc(GMEM_MOVEABLE,bytes);
    if (!h)return error(L"内存不足");
    auto data=GlobalLock(h);
    if(!data){GlobalFree(h);return error(L"内存不足");}
    std::memcpy(data,text.c_str(),bytes);
    GlobalUnlock(h);
    HWND active=GetActiveWindow();
    if(!active || active!=GetForegroundWindow() || !OpenClipboard(active)) {GlobalFree(h);return error(L"剪贴板被占用");}
    if(check&&(GetForegroundWindow()!=active||!check())){CloseClipboard();GlobalFree(h);return error(L"复制已取消");}
    bool copied=EmptyClipboard() && SetClipboardData(CF_UNICODETEXT,h)!=nullptr;
    CloseClipboard();
    if(!copied){GlobalFree(h);return error(L"复制失败");}
    return done();
}

JsonObject saveDocument(JsonObject const& request,fs::path const& path,PermitCheck check){
    auto body=to_string(request.GetNamedString(L"text"));
    if(body.size()>524288)return error(L"导出内容过大");
    if(!check||!check())return error(L"导出已失效，请重新确认");
    auto tmp=path.wstring()+L".tmp."+std::to_wstring(GetCurrentProcessId());
    HANDLE file=CreateFileW(tmp.c_str(),GENERIC_WRITE,0,nullptr,CREATE_NEW,FILE_ATTRIBUTE_NORMAL,nullptr);
    if(file==INVALID_HANDLE_VALUE)return error(L"无法创建临时文件");
    DWORD n=0;
    bool saved=WriteFile(file,body.data(),static_cast<DWORD>(body.size()),&n,nullptr) && n==body.size() && FlushFileBuffers(file);
    CloseHandle(file);
    if(!saved || !check() || !MoveFileExW(tmp.c_str(),path.c_str(),MOVEFILE_REPLACE_EXISTING|MOVEFILE_WRITE_THROUGH)) {
        DeleteFileW(tmp.c_str());
        return error(L"无法保存，原文件未替换");
    }
    return done();
}

bool jsonExtension(fs::path const& path){
    return CompareStringOrdinal(path.extension().c_str(),-1,L".json",-1,TRUE)==CSTR_EQUAL;
}
JsonObject readBackup(fs::path const& path) {
    if(!jsonExtension(path))return error(L"请选择普通 JSON 文件");
    std::string data(262145,'\0');
    HANDLE file=CreateFileW(path.c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,
        FILE_FLAG_OPEN_REPARSE_POINT|FILE_FLAG_SEQUENTIAL_SCAN,nullptr);
    if(file==INVALID_HANDLE_VALUE)return error(L"无法打开备份");
    BY_HANDLE_FILE_INFORMATION info{};
    DWORD bytes=0;
    bool read=GetFileType(file)==FILE_TYPE_DISK && GetFileInformationByHandle(file,&info)
        && (info.dwFileAttributes&(FILE_ATTRIBUTE_REPARSE_POINT|FILE_ATTRIBUTE_DIRECTORY))==0
        && info.nFileSizeHigh==0 && info.nFileSizeLow>0 && info.nFileSizeLow<=262144
        && ReadFile(file,data.data(),static_cast<DWORD>(data.size()),&bytes,nullptr)
        && bytes==info.nFileSizeLow;
    CloseHandle(file);
    if(!read)return error(L"请选择不超过 256 KiB 的普通 JSON 文件");
    if(!MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,data.data(),static_cast<int>(bytes),nullptr,0))
        return error(L"无法读取 UTF-8 文件");
    data.resize(bytes);
    JsonObject response;
    put(response,L"text",to_hstring(data));
    return response;
}

// Never accept a user-selected path in the hidden diagnostic test.
JsonObject reportTest(JsonObject const& request,PermitCheck check){
    const std::wstring serial(request.GetNamedString(L"serial"));
    if(serial.empty()||serial.size()>20||serial.find_first_not_of(L"0123456789")!=std::wstring::npos)return error(L"临时标识无效");
    const auto root=fs::temp_directory_path()/(L"moteshift-report-"+serial);
    if(!fs::create_directory(root))return error(L"无法准备临时摘要");
    const auto file=root/L"sample.JSON";
    if(request.GetNamedString(L"name",L"")==L"limit"){
        std::string body=R"({"schema":1})";
        body.resize(262144,'\t');
        {
            std::ofstream full(file,std::ios::binary);
            full.write(body.data(),static_cast<std::streamsize>(body.size()));
        }
        auto reply=readBackup(file);
        std::error_code failure;
        fs::remove(file,failure);
        if(failure||!fs::remove(root,failure)||failure)return error(L"无法清理容量样例");
        return reply;
    }
    {
        std::ofstream existing(file,std::ios::binary);
        existing<<"{}";
    }
    JsonObject input;
    put(input,L"name",request.GetNamedString(L"name",L"")==L"backup" ? L"backup":L"report");
    put(input,L"text",LR"({"schema":2,"test":"合成样例"})");
    const auto response=saveDocument(input,file,check);
    const bool saved=response.GetNamedBoolean(L"ok",false);
    const hstring expected=saved?input.GetNamedString(L"text"):hstring(L"{}");
    bool verified=readBackup(file).GetNamedString(L"text",L"")==expected;
    if(input.GetNamedString(L"name")==L"backup"){
        {
            std::ofstream large(file,std::ios::binary);
            large<<std::string(262145,'x');
        }
        verified=verified&&fs::file_size(file)==262145&&readBackup(file).HasKey(L"error");
    }
    std::error_code problem;
    fs::remove(file,problem);
    if(problem||!fs::remove(root,problem)||problem||!verified)return error(L"摘要自测未通过");
    JsonObject reply;
    reply.SetNamedValue(L"saved",JsonValue::CreateBooleanValue(saved));
    reply.SetNamedValue(L"verified",JsonValue::CreateBooleanValue(true));
    return reply;
}

JsonObject fileDialog(JsonObject const& request,bool save,PermitCheck check) {
    std::array<wchar_t,32768> name{};
    if(save) wcscpy_s(name.data(),name.size(),request.GetNamedString(L"name",L"")==L"report" ?
                                    L"MoteShift-Diagnostics.json":L"MoteShift-Settings.json");
    OPENFILENAMEW dialog{};
    dialog.lStructSize=sizeof(dialog);dialog.hwndOwner=GetActiveWindow();
    dialog.lpstrFilter=L"JSON\0*.json\0\0";
    dialog.lpstrFile=name.data();dialog.nMaxFile=static_cast<DWORD>(name.size());dialog.lpstrDefExt=L"json";
    dialog.Flags=OFN_NOCHANGEDIR|OFN_DONTADDTORECENT|OFN_PATHMUSTEXIST|OFN_NODEREFERENCELINKS|
        (save ? OFN_OVERWRITEPROMPT : OFN_FILEMUSTEXIST);
    if(!(save?GetSaveFileNameW(&dialog):GetOpenFileNameW(&dialog))) {
        if(CommDlgExtendedError()!=0)return error(L"系统未能打开文件选择窗口");
        JsonObject cancelled;
        cancelled.SetNamedValue(L"cancelled",JsonValue::CreateBooleanValue(true));
        return cancelled;
    }
    fs::path path(name.data());
    if(!jsonExtension(path) || fs::is_symlink(path))return error(L"请使用普通 JSON 文件");
    if(save)return saveDocument(request,path,check);
    return readBackup(path);
}

const std::map<std::wstring,std::vector<std::wstring>> appPaths={
    {L"codex",{L"Programs\\Codex\\Codex.exe",L"OpenAI\\Codex\\Codex.exe"}},
    {L"claude",{L"AnthropicClaude\\Claude.exe",L"Programs\\Claude\\Claude.exe"}},
    {L"opencode",{L"Programs\\OpenCode\\OpenCode.exe",L"OpenCode\\OpenCode.exe"}},
    {L"antigravity",{L"Programs\\Antigravity\\Antigravity.exe"}},
    {L"dsh",{L"Programs\\DeepSeek Harness\\DeepSeek Harness.exe"}}
};
std::wstring executable(std::wstring const& id) {
    auto paths=appPaths.find(id);
    if(paths==appPaths.end())return {};
    for (auto key:{L"LOCALAPPDATA",L"ProgramFiles"}) {
        wchar_t dir[2048]{};
        auto len=GetEnvironmentVariableW(key,dir,2048);
        if(!len||len>=2048)continue;
        for(auto const& relative:paths->second){
            auto path=fs::path(dir)/relative;
            if(fs::is_regular_file(path))return path.wstring();
        }
    }
    return {};
}
JsonObject devices() {
    UINT count=0;unsigned matches=0;bool known=true;
    if(GetRawInputDeviceList(nullptr,&count,sizeof(RAWINPUTDEVICELIST))!=0 || count>4096)
        return error(L"无法读取设备列表");
    std::vector<RAWINPUTDEVICELIST> list(count);
    UINT got=GetRawInputDeviceList(list.data(),&count,sizeof(RAWINPUTDEVICELIST));
    if(got==UINT(-1)||got>list.size())return error(L"设备列表已变化");
    for(UINT i=0;i<got;i++){
        if(list[i].dwType!=RIM_TYPEKEYBOARD)continue;
        UINT chars=0;
        auto device=list[i].hDevice;
        if(!device||GetRawInputDeviceInfoW(device,RIDI_DEVICENAME,nullptr,&chars)!=0 || !chars || chars>32768) {
            known=false;continue;
        }
        std::vector<wchar_t> name(static_cast<size_t>(chars)+1);
        if(GetRawInputDeviceInfoW(device,RIDI_DEVICENAME,name.data(),&chars)==UINT(-1)){known=false;continue;}
        auto h=CreateFileW(name.data(),0,FILE_SHARE_READ|FILE_SHARE_WRITE,nullptr,OPEN_EXISTING,0,nullptr);
        if(h==INVALID_HANDLE_VALUE){known=false;continue;}
        HIDD_ATTRIBUTES attrs{};attrs.Size=sizeof(attrs);
        bool read=HidD_GetAttributes(h,&attrs)!=FALSE;
        CloseHandle(h);
        if(!read) known=false;
        if(read && attrs.VendorID==0x2717 && attrs.ProductID==0x32b8) ++matches;
    }
    JsonObject out;
    out.SetNamedValue(L"count",JsonValue::CreateNumberValue(matches));
    out.SetNamedValue(L"inventory_complete",JsonValue::CreateBooleanValue(known));
    out.SetNamedValue(L"matched",JsonValue::CreateBooleanValue(known && matches==1));
    out.SetNamedValue(L"isolation",JsonValue::CreateBooleanValue(false));
    put(out,L"os",L"Windows");
    return out;
}

}

#include "Voice.hpp"
#include "Launcher.hpp"
#include "Players.hpp"
#include "WindowShare.hpp"
#include "Pointer.hpp"
#include "WindowLife.hpp"
#include "Compact.hpp"
#include "Practice.hpp"
#include "Switcher.hpp"
#include "LinkCheck.hpp"

namespace {
JsonObject dispatch(JsonObject const& request,Emitter callback,PermitCheck check) {
    auto kind=request.GetNamedString(L"type");
    if(kind==L"linkEntryTest")return mote_link_check::test()?done():error(L"现场输入检查失败");
    if(kind==L"linkEntry")return mote_link_check::prompt(request);
    if(kind==L"startupNotice"||kind==L"startupNoticePreview"){
        const auto issue=request.GetNamedString(L"issue");
        const bool single=issue==L"single";
        if(request.Size()!=2||(!single&&issue!=L"occupied"&&issue!=L"unavailable"))return error(L"启动提示无效");
        const wchar_t *message=single?L"常驻菜单或工作区未能就绪。可以只在本次用单进程打开，关窗后占用可能较高。若会话保护不可用，请手动锁定。启动偏好不会改变。本次用单进程打开吗？":issue==L"occupied"?
            L"工作区正被占用。请切回已有窗口，或从系统托盘选择「打开轻遥」。在「设置 → 通用」核对当前版本。\n\n如需换版本，请先保存草稿，再选「设置 → 通用 → 退出轻遥」，然后打开需要的那一份。":
            L"无法打开本机工作区。请保留原文件，检查当前账户对工作区的读写权限。不要删除数据或锁文件。";
        if((single||kind==L"startupNotice")&&!check())return error(L"启动提示已失效");
        if(kind==L"startupNoticePreview"){
            JsonObject preview;put(preview,L"message",message);return preview;
        }
        if(single){
            const auto choice=MessageBoxW(nullptr,message,L"轻遥未能常驻",MB_YESNO|MB_DEFBUTTON2|MB_ICONINFORMATION);
            JsonObject reply;
            reply.SetNamedValue(L"single",JsonValue::CreateBooleanValue(choice==IDYES));
            return reply;
        }
        return MessageBoxW(nullptr,message,L"这份轻遥未能打开",MB_OK|MB_ICONINFORMATION)?
            done():error(L"无法显示启动提示");
    }
    if(kind==L"ordinaryCheckHost"){
        DWORD session=0;
        const bool allowed=ProcessIdToSessionId(GetCurrentProcessId(),&session)&&session!=0&&
                           ordinaryProcess(GetCurrentProcess());
        JsonObject reply;
        reply.SetNamedValue(L"ordinary",JsonValue::CreateBooleanValue(allowed));
        return reply;
    }
    if(kind==L"pickUpdate"){
        std::array<wchar_t,32768> name{};
        OPENFILENAMEW dialog{};
        dialog.lStructSize=sizeof(dialog);dialog.hwndOwner=GetActiveWindow();
        dialog.lpstrFilter=L"轻遥安装包\0*.msix;*.msi;*.exe\0\0";
        dialog.lpstrFile=name.data();dialog.nMaxFile=static_cast<DWORD>(name.size());
        dialog.lpstrTitle=L"只核对文件内容，不运行安装包";
        dialog.Flags=OFN_NOCHANGEDIR|OFN_DONTADDTORECENT|OFN_PATHMUSTEXIST|OFN_NODEREFERENCELINKS|OFN_FILEMUSTEXIST;
        JsonObject picked;
        if(!GetOpenFileNameW(&dialog)){
            if(CommDlgExtendedError()!=0)return error(L"无法选择安装包");
            picked.SetNamedValue(L"cancelled",JsonValue::CreateBooleanValue(true));
            return picked;
        }
        const fs::path path(name.data());
        const auto disk=GetDriveTypeW(path.root_path().c_str());
        if(disk!=DRIVE_FIXED&&disk!=DRIVE_REMOVABLE)return error(L"只核对本机文件");
        put(picked,L"path",path.native());
        return picked;
    }
    if(kind==L"speakerProfile"){
        const auto id=request.GetNamedString(L"uid",L"");
        if(id.empty()||id.size()>2048)return error(L"播放设备无效");
        winrt::com_ptr<IMMDeviceEnumerator> enumerator;
        winrt::com_ptr<IMMDevice> device;
        if(FAILED(CoCreateInstance(__uuidof(MMDeviceEnumerator),nullptr,CLSCTX_INPROC_SERVER,
                __uuidof(IMMDeviceEnumerator),enumerator.put_void()))||
            FAILED(enumerator->GetDevice(id.c_str(),device.put())))return error(L"播放设备离线");
        auto endpoint=device.try_as<IMMEndpoint>();
        DWORD state=0;
        EDataFlow flow=eAll;
        if(!endpoint||FAILED(device->GetState(&state))||state!=DEVICE_STATE_ACTIVE||
            FAILED(endpoint->GetDataFlow(&flow))||flow!=eRender)return error(L"播放设备已变化");
        JsonObject profile;profile.SetNamedValue(L"activeRender",JsonValue::CreateBooleanValue(true));
        return profile;
    }
    if(kind==L"soundcheckTest"){
        if(!ms_meter_test()||!ms_remote_audio_test()||!ms_format_test()||!mote_check::releaseTest())
            return error(L"试音检查失败");
        auto report=done();
        report.SetNamedValue(L"arrivals",packetTimes(ms_packet_fixture(),100000));
        return report;
    }
    if(kind==L"batteryTest")return ms_battery_test()?done():error(L"电量自测失败");
    if(kind==L"reportTest")return reportTest(request,check);
    if(kind==L"guardTest"){
        const auto first=check();const auto again=check();
        JsonObject out;out.SetNamedValue(L"accepted",JsonValue::CreateBooleanValue(first!=0));
        out.SetNamedValue(L"again",JsonValue::CreateBooleanValue(again!=0));return out;
    }
    if(kind==L"windowLife")return ms_window_life::check(request);
    if(kind==L"measureHost")return ms_compact::measureHost();
    if(kind==L"compactBuild"||kind==L"compactPaint"||kind==L"compactState"||kind==L"compactEnd")
        return ms_compact::run(request,callback);
    if(kind==L"watchPower")return ms_compact::watchPower(request.GetNamedBoolean(L"on",false),request.GetNamedBoolean(L"inventory",false),callback);
    if(kind==L"chooseApp"||kind==L"openLocalApp"||kind==L"openSite")return launchers::run(request);
    if(kind==L"playerList"||kind==L"playerCommand"||kind==L"playerStop")return ms_players::handle(request,callback);
    if(kind==L"pointer")return ms_point::action(request,callback);
    if(kind==L"practiceSlot")return mote_practice::slot();
    if(kind==L"practiceIdentityTest")return mote_practice::registrationTest()?done():error(L"验键登记自测未通过");
    if(kind==L"practiceStart")return mote_practice::start(std::wstring(request.GetNamedString(L"epoch")),callback);
    if(kind==L"practiceStop")return mote_practice::finishObservation(request.GetNamedString(L"epoch",L""));
    if(kind==L"ping") return signalTest()?done():error(L"解码检查失败");
    if(kind==L"vaultGet"||kind==L"vaultSet"||kind==L"vaultForget")return credential(request);
    if(kind==L"foreground"||kind==L"inputs"||kind==L"inputs_clear"||kind==L"speech_stop"||kind==L"voice_start"||kind==L"voice_finish"||kind==L"voice_cancel"||kind==L"battery_start"||kind==L"battery_stop"||kind==L"soundcheck_start"||kind==L"soundcheck_stop"||kind==L"soundcheck_idle"||kind==L"speak")
        return voiceAction(request,callback);
    if(kind==L"invalidate"){clearInventory();return done();}
    if(kind==L"keyContext"||kind==L"keyStamp"){
        const bool stampOnly=kind==L"keyStamp";
        DWORD pid=0;JsonObject current;
        auto window=GetForegroundWindow();
        if(!window||!GetWindowThreadProcessId(window,&pid)||!pid||pid==GetCurrentProcessId())return current;
        auto process=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,FALSE,pid);
        if(!process)return current;
        wchar_t path[32768]{};DWORD size=32768;
        const bool valid=stampOnly||QueryFullProcessImageNameW(process,0,path,&size)!=0;
        FILETIME created{},closed{},kernel{},user{};
        auto timed=GetProcessTimes(process,&created,&closed,&kernel,&user);
        CloseHandle(process);
        DWORD latest=0;
        if(!valid||!size||GetForegroundWindow()!=window||!GetWindowThreadProcessId(window,&latest)||latest!=pid)return current;
        if(!stampOnly){put(current,L"name",fs::path(path).stem().wstring());put(current,L"identity",path);}
        if(timed)put(current,L"instance",std::to_wstring(pid)+L":"+std::to_wstring(created.dwHighDateTime)+
            L":"+std::to_wstring(created.dwLowDateTime)+L":"+std::to_wstring(reinterpret_cast<UINT_PTR>(window)));
        return current;
    }
    if(kind==L"device")return devices();
    if(kind==L"peerPin"||kind==L"peerFocus")return ms_share::apply(request,check);
    if(kind==L"windows"||kind==L"peerWindows") {
        clearInventory();
        lifecycle=SetWinEventHook(EVENT_OBJECT_DESTROY,EVENT_OBJECT_DESTROY,nullptr,destroyed,
                                  0,0,WINEVENT_OUTOFCONTEXT|WINEVENT_SKIPOWNPROCESS);
        if(!lifecycle)return error(L"无法核对窗口生命周期");
        Scan scan;
        scan.strict=request.HasKey(L"private");
        if(scan.strict)scan.blocked=request.GetNamedArray(L"private");
        EnumWindows(enumerate,reinterpret_cast<LPARAM>(&scan));
        if(scan.failed){clearInventory();return error(L"窗口清单不完整");}
        const auto& items=scan.items;
        if(kind==L"peerWindows")for(auto& item:windows)item.second.until=GetTickCount64()+90000;
        JsonObject out;out.SetNamedValue(L"items",items);return out;
    }
    if(kind==L"switchGuardTest"){
        unsigned mask=0;
        for(unsigned n=0;n<4;n++)if(check&&check())mask|=1u<<n;
        JsonObject reply;
        reply.SetNamedValue(L"mask",JsonValue::CreateNumberValue(mask));
        return reply;
    }
    if(kind==L"switchPrivacyTest"){
        for(auto rule:{L"Editor",L"Editor.EXE",L"C:\\Apps\\Editor.exe\\",L"C:/Apps/Editor.exe",L"Another.exe"}){
            JsonArray rules;rules.Append(JsonValue::CreateStringValue(rule));
            if(excluded(L"C:\\Apps\\Editor.exe",L"Editor",rules)==(std::wstring_view(rule)==L"Another.exe"))
                return error(L"隐私清单自测失败");
        }
        return done();
    }
    if(kind==L"switchWindows")return ms_switch::list(request);
    if(kind==L"switchFocus")return ms_switch::activate(request,check);
    if(kind==L"switchForget"){
        if(switchOwner==std::wstring(request.GetNamedString(L"owner",L"")))clearSwitch();
        return done();
    }
    if(kind==L"targetCopy"&&check)return copyText(std::wstring(request.GetNamedString(L"text")),check);
    if(kind==L"copy")return copyText(std::wstring(request.GetNamedString(L"text")));
    if(kind==L"export" || kind==L"import")return fileDialog(request,kind==L"export",check);
    if(kind==L"appIdentity"||kind==L"openReviewedApp"){
        const auto origin=GetForegroundWindow();
        if(!isFront()||!request.HasKey(L"private"))return error(L"请先核对前台和私密清单");
        const auto path=executable(std::wstring(request.GetNamedString(L"app")));
        launchers::ApplicationFile file;
        if(path.empty()||!file.inspect(path)||excluded(path.c_str(),fs::path(path).stem().wstring(),request.GetNamedArray(L"private"))||
           !isFront()||origin!=GetForegroundWindow())return error(L"无法核对这个应用，或已列入私密清单");
        if(kind==L"appIdentity"){
            JsonObject info;put(info,L"path",path);put(info,L"stamp",file.stamp);return info;
        }
        if(!check||request.GetNamedBoolean(L"link",true)||request.HasKey(L"reference")||
           path!=std::wstring(request.GetNamedString(L"path"))||file.stamp!=std::wstring(request.GetNamedString(L"stamp")))
            return error(L"应用或用途已变化，请重新核对");
        auto out=launchers::startFile(path,check,origin);
        if(!out.HasKey(L"error")){
            out.SetNamedValue(L"requested",JsonValue::CreateBooleanValue(true));
            out.SetNamedValue(L"linked",JsonValue::CreateBooleanValue(false));
        }
        return out;
    }
    if(kind==L"help"){
        auto key=request.GetNamedString(L"key");
        if(key!=L"microphone" && key!=L"bluetooth" && key!=L"pairing") return error(L"没有对应的 Windows 设置页");
        auto target=key==L"microphone"?L"ms-settings:privacy-microphone":L"ms-settings:bluetooth";
        return reinterpret_cast<INT_PTR>(ShellExecuteW(nullptr,L"open",target,nullptr,nullptr,SW_NORMAL))>32?
            done():error(L"请手动打开系统设置");
    }
    return error(L"当前平台未提供这项功能");
}
}

extern "C" int32_t ms_window_owner() noexcept {
    HANDLE in=GetStdHandle(STD_INPUT_HANDLE),out=GetStdHandle(STD_OUTPUT_HANDLE);
    if(GetFileType(in)!=FILE_TYPE_PIPE||GetFileType(out)!=FILE_TYPE_PIPE)return 0;
    // Both endpoints of each anonymous pipe are created by the coordinator
    // before the child inherits stdin/stdout. Check both channels independently.
    const auto creator=[](HANDLE pipe)->ULONG{
        ULONG server=0,client=0;
        if(GetNamedPipeServerProcessId(pipe,&server)&&server&&server!=GetCurrentProcessId())return server;
        if(GetNamedPipeClientProcessId(pipe,&client)&&client&&client!=GetCurrentProcessId())return client;
        return 0;
    };
    const ULONG owner=creator(in);
    if(!owner||owner!=creator(out))return 0;
    HANDLE proc=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,FALSE,owner);
    if(!proc)return 0;
    wchar_t a[32768]{},b[32768]{};
    DWORD m=32768,n=32768;
    const bool match=QueryFullProcessImageNameW(proc,0,a,&m)&&QueryFullProcessImageNameW(GetCurrentProcess(),0,b,&n)&&
        m==n&&CompareStringOrdinal(a,static_cast<int>(m),b,static_cast<int>(n),FALSE)==CSTR_EQUAL;
    CloseHandle(proc);
    return match?1:0;
}

extern "C" size_t ms_dispatch(const uint8_t* input,size_t length,uint8_t* output,size_t capacity,Emitter callback,PermitCheck check) noexcept {
    try {
        if(!input||!length||length>4194304||!output)return 0;
        static const bool ready=[] {
            HRESULT hr=RoInitialize(RO_INIT_SINGLETHREADED);
            return SUCCEEDED(hr) || hr==RPC_E_CHANGED_MODE;
        }();
        if(!ready) return 0;
        auto text=to_hstring(std::string_view(reinterpret_cast<const char*>(input),length));
        auto reply=to_string(dispatch(JsonObject::Parse(text),callback,check).Stringify());
        if(reply.size()>capacity)return 0;
        std::memcpy(output,reply.data(),reply.size());
        return reply.size();
    } catch(...) {return 0;}
}
