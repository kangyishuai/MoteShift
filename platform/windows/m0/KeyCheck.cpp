// Foreground-only Windows x64 M0 diagnostic. No hook, injection, driver,
// background subscription, global remapping or persistent device identifier.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
extern "C" {
#include <hidsdi.h>
}
#include <array>
#include <cstdio>
#include <cwchar>
#include <string>
#include <vector>

namespace {
constexpr std::array<USHORT, 5> Keys{VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_RETURN};
constexpr std::array<const wchar_t*, 5> Labels{L"↑  上", L"↓  下", L"←  左", L"→  右", L"OK  确认"};
constexpr std::array<const char*, 5> Names{"up", "down", "left", "right", "ok"};
constexpr UINT_PTR Timeout = 1;
constexpr UINT_PTR Settle = 2;
constexpr int StartButton = 101;

struct Counter {
    unsigned down{}, up{}, repeat{}, orphan{};
    bool held{};

    void observe(bool pressed) {
        if (pressed && held) { ++repeat; return; }
        if (!pressed && !held) { ++orphan; return; }
        held = pressed;
        if (pressed) ++down;
        else ++up;
    }
};

struct Probe {
    HANDLE selected{};
    std::array<Counter, 5> raw{}, window{};
    bool settling{};

    void accept(HANDLE source, USHORT key, bool pressed) {
        if (!selected || selected != source) return;
        for (size_t i=0; i<Keys.size(); ++i)
            if (Keys[i] == key) raw[i].observe(pressed);
    }

    bool complete() const {
        for (const auto& c: raw)
            if (c.up == 0 || c.held) return false;
        return true;
    }
};

Probe probe;
HWND button{};
std::wstring message = L"只在这个窗口计数，不独占设备。请用鼠标开始。";

// Query the HID collection's attributes, not its display name. The opaque
// path is used only during enumeration, never emitted or stored.
enum class Match {Unknown, Other, Remote};
Match candidate(HANDLE source) {
    UINT chars=0;
    if (GetRawInputDeviceInfoW(source,RIDI_DEVICENAME,nullptr,&chars)!=0 ||
        chars==0 || chars>32768) return Match::Unknown;
    std::vector<wchar_t> path(static_cast<size_t>(chars)+1);
    if (GetRawInputDeviceInfoW(source,RIDI_DEVICENAME,path.data(),&chars)==UINT(-1)) return Match::Unknown;
    HANDLE device=CreateFileW(path.data(),0,FILE_SHARE_READ|FILE_SHARE_WRITE,nullptr,OPEN_EXISTING,0,nullptr);
    if (device==INVALID_HANDLE_VALUE) return Match::Unknown;
    HIDD_ATTRIBUTES attrs{};
    attrs.Size=sizeof(attrs);
    const bool ok=HidD_GetAttributes(device,&attrs)!=FALSE;
    CloseHandle(device);
    if (!ok) return Match::Unknown;
    return attrs.VendorID==0x2717 && attrs.ProductID==0x32b8 ? Match::Remote : Match::Other;
}

struct Candidates {
    HANDLE first{};
    unsigned count{};
    bool enumerated{};
};

Candidates inventory() {
    UINT count=0;
    if (GetRawInputDeviceList(nullptr,&count,sizeof(RAWINPUTDEVICELIST))!=0 || count>4096)
        return {};
    std::vector<RAWINPUTDEVICELIST> devices(count);
    const UINT got=GetRawInputDeviceList(devices.data(),&count,sizeof(RAWINPUTDEVICELIST));
    if (got==UINT(-1) || got>devices.size()) return {};
    Candidates result{nullptr,0,true};
    for (UINT i=0;i<got;i++) {
        if (devices[i].dwType!=RIM_TYPEKEYBOARD) continue;
        const auto match=devices[i].hDevice ? candidate(devices[i].hDevice) : Match::Unknown;
        if (match==Match::Unknown) result.enumerated=false;
        if (match!=Match::Remote) continue;
        result.first=devices[i].hDevice;
        ++result.count;
    }
    return result;
}

void finish(HWND w,const wchar_t* why) {
    if (!probe.selected) return;
    probe.selected=nullptr;
    KillTimer(w,Timeout);
    KillTimer(w,Settle);
    RAWINPUTDEVICE remove{1,6,RIDEV_REMOVE,nullptr};
    const bool removed=RegisterRawInputDevices(&remove,1,sizeof(remove))!=FALSE;
    for (size_t i=0;i<Keys.size();++i) {
        const auto& a=probe.raw[i];
        const auto& b=probe.window[i];
        std::printf("%s raw=%u/%u repeat=%u orphan=%u window=%u/%u repeat=%u orphan=%u\n",
                    Names[i],a.down,a.up,a.repeat,a.orphan,b.down,b.up,b.repeat,b.orphan);
    }
    if (!removed) { DestroyWindow(w); return; }
    message=why;
    SetWindowTextW(button,L"重新验键");
    InvalidateRect(w,nullptr,TRUE);
}

void begin(HWND w) {
    if (GetForegroundWindow()!=w) return;
    const auto found=inventory();
    if (!found.enumerated || found.count!=1) {
        message=L"未确认唯一键盘集合。保持关闭，检查连接和设备信息。";
    } else {
        RAWINPUTDEVICE keyboard{1,6,RIDEV_DEVNOTIFY,w};
        if (!RegisterRawInputDevices(&keyboard,1,sizeof(keyboard))) {
            message=L"无法注册前台 Raw Input。已停止。";
        } else {
            probe=Probe{};
            probe.selected=found.first;
            SetFocus(w);
            SetWindowTextW(button,L"停止");
            message=L"仅用遥控器依次轻按 ↑、↓、←、→、OK。切窗即停。";
            if (!SetTimer(w,Timeout,180000,nullptr)) finish(w,L"计时不可用，已停止。");
        }
    }
    InvalidateRect(w,nullptr,TRUE);
}

void rawKey(HWND w,LPARAM parameter) {
    if (!probe.selected || GetForegroundWindow()!=w) return;
    const auto input=reinterpret_cast<HRAWINPUT>(parameter);
    RAWINPUTHEADER header{};
    UINT bytes=sizeof(header);
    if (GetRawInputData(input,RID_HEADER,&header,&bytes,sizeof(header))!=sizeof(header) ||
        header.dwType!=RIM_TYPEKEYBOARD || header.hDevice!=probe.selected) return;
    RAWINPUT payload{};
    bytes=sizeof(payload);
    const UINT copied=GetRawInputData(input,RID_INPUT,&payload,&bytes,sizeof(header));
    if (copied==UINT(-1) || copied<sizeof(header)+sizeof(RAWKEYBOARD)
        || payload.header.dwType!=RIM_TYPEKEYBOARD) return;
    const auto& k=payload.data.keyboard;
    probe.accept(payload.header.hDevice,k.VKey,(k.Flags & RI_KEY_BREAK)==0);
    if (probe.settling) {KillTimer(w,Settle);probe.settling=false;}
    if (probe.complete()) {
        probe.settling=true;
        if (!SetTimer(w,Settle,600,nullptr)) finish(w,L"计时不可用，已停止。");
    }
    InvalidateRect(w,nullptr,TRUE);
}

void paint(HWND w) {
    PAINTSTRUCT ps{};
    HDC dc=BeginPaint(w,&ps);
    const auto old=SelectObject(dc,GetStockObject(DEFAULT_GUI_FONT));
    SetBkMode(dc,TRANSPARENT);
    SetTextColor(dc,GetSysColor(COLOR_WINDOWTEXT));
    RECT box{24,22,576,64};
    DrawTextW(dc,message.c_str(),-1,&box,DT_LEFT|DT_WORDBREAK);
    const wchar_t* title=L"按键                遥控器按下 / 松开            窗口按下 / 松开";
    TextOutW(dc,25,75,title,lstrlenW(title));
    for (size_t i=0;i<Keys.size();++i) {
        const int y=110+static_cast<int>(i)*31;
        TextOutW(dc,25,y,Labels[i],lstrlenW(Labels[i]));
        wchar_t line[80]{};
        swprintf_s(line,L"%u / %u",probe.raw[i].down,probe.raw[i].up);
        TextOutW(dc,166,y,line,lstrlenW(line));
        swprintf_s(line,L"%u / %u",probe.window[i].down,probe.window[i].up);
        TextOutW(dc,340,y,line,lstrlenW(line));
    }
    SelectObject(dc,old);
    EndPaint(w,&ps);
}

LRESULT CALLBACK route(HWND w, UINT msg, WPARAM wp, LPARAM lp) {
    switch (msg) {
    case WM_CREATE:
        button=CreateWindowW(L"BUTTON",L"开始验键",WS_VISIBLE|WS_CHILD|BS_PUSHBUTTON,
                             24,280,140,36,w,reinterpret_cast<HMENU>(static_cast<INT_PTR>(StartButton)),
                             GetModuleHandleW(nullptr),nullptr);
        return button ? 0 : -1;
    case WM_COMMAND:
        if (LOWORD(wp)==StartButton && HIWORD(wp)==BN_CLICKED) {
            if (probe.selected) finish(w,L"已停止。");
            else begin(w);
        }
        return 0;
    case WM_ACTIVATE:
        if (LOWORD(wp)==WA_INACTIVE) finish(w,L"窗口失焦，已停止。");
        break;
    case WM_INPUT:
        if (GET_RAWINPUT_CODE_WPARAM(wp)==RIM_INPUT) rawKey(w,lp);
        break; // DefWindowProc must clean up foreground input.
    case WM_INPUT_DEVICE_CHANGE:
        if (probe.selected) {
            const auto list=inventory();
            if (!list.enumerated || list.count!=1 || list.first!=probe.selected ||
                (wp==GIDC_REMOVAL && reinterpret_cast<HANDLE>(lp)==probe.selected))
                finish(w,L"设备集合已变化，重新核对后再测。");
        }
        return 0;
    case WM_KEYDOWN:
    case WM_KEYUP:
        if (probe.selected && GetForegroundWindow()==w) {
            for (size_t i=0;i<Keys.size();++i)
                if (Keys[i]==wp) probe.window[i].observe(msg==WM_KEYDOWN);
            InvalidateRect(w,nullptr,TRUE);
        }
        return 0;
    case WM_CHAR: return 0;
    case WM_TIMER:
        if (wp==Timeout) finish(w,L"超时，已停止。");
        if (wp==Settle && probe.settling && probe.complete() && GetForegroundWindow()==w) finish(w,L"本轮已停止。请分别核对两列计数。");
        return 0;
    case WM_PAINT: paint(w); return 0;
    case WM_CLOSE: finish(w,L"已关闭。"); DestroyWindow(w); return 0;
    case WM_DESTROY: PostQuitMessage(0); return 0;
    }
    return DefWindowProcW(w,msg,wp,lp);
}
} // namespace

int wmain(int argc, wchar_t** argv) {
    if (argc!=2) return 2;
    if (std::wcscmp(argv[1],L"--self-test")==0) {
        Probe test;
        int remote{}, keyboard{};
        test.selected=&remote;
        test.accept(&keyboard,VK_RETURN,true);
        test.accept(&remote,VK_RETURN,false);
        test.accept(&remote,VK_RETURN,true);
        test.accept(&remote,VK_RETURN,true);
        test.accept(&remote,VK_RETURN,false);
        const auto& c=test.raw[4];
        if (c.down!=1 || c.up!=1 || c.repeat!=1 || c.orphan!=1 || test.complete()) return 1;
        std::puts("OK: synthetic Windows Raw Input counters only");
        return 0;
    }
    if (std::wcscmp(argv[1],L"--inventory")==0) {
        auto list=inventory();
        std::printf("enumerated=%d candidate_collections=%u\n",int(list.enumerated),list.count);
        return list.enumerated ? 0 : 1;
    }
    if (std::wcscmp(argv[1],L"--window")!=0) return 2;
    WNDCLASSW wc{};
    wc.hInstance=GetModuleHandleW(nullptr);
    wc.hCursor=LoadCursorW(nullptr,IDC_ARROW);
    wc.hbrBackground=GetSysColorBrush(COLOR_WINDOW);
    wc.lpszClassName=L"MoteShiftKeyCheck";
    wc.lpfnWndProc=route;
    if (!RegisterClassW(&wc)) return 1;
    HWND w=CreateWindowW(wc.lpszClassName,L"轻遥 · Windows M0 只读验键",
                          WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
                          CW_USEDEFAULT,CW_USEDEFAULT,610,395,nullptr,nullptr,wc.hInstance,nullptr);
    if (!w) return 1;
    MSG msg{};
    BOOL more=0;
    while ((more=GetMessageW(&msg,nullptr,0,0))>0) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    return more<0 ? 1 : 0;
}
