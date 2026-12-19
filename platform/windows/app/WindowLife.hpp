// A per-instance subclass mark is lost on native destruction. A recycled
// HWND with another mark cannot satisfy a check using the previous token.
#include <commctrl.h>
namespace ms_window_life {
// GetWindowSubclass itself requires a v6 common-controls manifest. Keep
// the mark on this thread and remove it on WM_NCDESTROY instead.
static std::map<HWND,UINT_PTR> active;
static bool matches(HWND w,UINT_PTR token){
    auto existing=active.find(w);
    return existing!=active.end()&&existing->second==token;
}
static LRESULT CALLBACK observe(HWND w,UINT message,WPARAM p,LPARAM l,UINT_PTR token,DWORD_PTR){
    if(message==WM_NCDESTROY){
        if(matches(w,token))active.erase(w);
        RemoveWindowSubclass(w,observe,token);
    }
    return DefSubclassProc(w,message,p,l);
}
static JsonObject check(const JsonObject& r){
    const auto name=r.GetNamedString(L"op");
    const auto handle=reinterpret_cast<HWND>(std::stoull(std::wstring(r.GetNamedString(L"owner"))));
    const auto token=static_cast<UINT_PTR>(std::stoull(std::wstring(r.GetNamedString(L"token")),nullptr,16));
    DWORD pid=0;
    const bool owned=token&&handle&&GetWindowThreadProcessId(handle,&pid)==GetCurrentThreadId()&&
        pid==GetCurrentProcessId()&&GetAncestor(handle,GA_ROOT)==handle;
    if(name==L"end"){
        if(matches(handle,token)){
            active.erase(handle);
            if(owned)RemoveWindowSubclass(handle,observe,token);
        }
        return done();
    }
    if(name==L"begin"){
        if(!owned||active.size()>=8||IsWindowVisible(handle)||!SetWindowSubclass(handle,observe,token,token))return error(L"无法标记窗口实例");
        active[handle]=token;
    }else if(name!=L"check")return error(L"未知窗口操作");
    const bool live=owned&&matches(handle,token);
    JsonObject result;result.SetNamedValue(L"live",JsonValue::CreateBooleanValue(live));
    return result;
}
}
