// A per-instance subclass mark is lost on native destruction. A recycled
// HWND with another mark cannot satisfy a check using the previous token.
#include <commctrl.h>
namespace ms_window_life {
static LRESULT CALLBACK observe(HWND w,UINT message,WPARAM p,LPARAM l,UINT_PTR token,DWORD_PTR){
    if(message==WM_NCDESTROY)RemoveWindowSubclass(w,observe,token);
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
        if(owned)RemoveWindowSubclass(handle,observe,token);
        return done();
    }
    if(name==L"begin"){
        if(!owned||IsWindowVisible(handle)||!SetWindowSubclass(handle,observe,token,token))return error(L"无法标记窗口实例");
    }else if(name!=L"check")return error(L"未知窗口操作");
    DWORD_PTR reference=0;
    const bool live=owned&&GetWindowSubclass(handle,observe,token,&reference)&&reference==token;
    JsonObject result;result.SetNamedValue(L"live",JsonValue::CreateBooleanValue(live));
    return result;
}
}
