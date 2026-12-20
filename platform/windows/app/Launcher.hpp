// No shell commands, file associations for executables or inherited handles.
// Only a local user-selected executable and a canonical reviewed HTTPS URL.
namespace launchers {
struct ApplicationFile{
    HANDLE handle=INVALID_HANDLE_VALUE;
    std::wstring stamp;
    ~ApplicationFile(){if(handle!=INVALID_HANDLE_VALUE)CloseHandle(handle);}
    ApplicationFile()=default;
    ApplicationFile(const ApplicationFile&)=delete;
    ApplicationFile& operator=(const ApplicationFile&)=delete;
    bool inspect(const std::wstring& path){
        fs::path file(path);
        if(path.size()<7||path[1]!=L':'||path[2]!=L'\\'||path.find(L':',2)!=std::wstring::npos
            || !file.is_absolute()||file.lexically_normal()!=file || _wcsicmp(file.extension().c_str(),L".exe")!=0
            || GetDriveTypeW(file.root_path().c_str())!=DRIVE_FIXED)return false;
        for(auto p=file;p!=p.root_path();p=p.parent_path()){
            DWORD flags=GetFileAttributesW(p.c_str());
            if(flags==INVALID_FILE_ATTRIBUTES||(flags&FILE_ATTRIBUTE_REPARSE_POINT))return false;
        }
        handle=CreateFileW(file.c_str(),FILE_READ_ATTRIBUTES,FILE_SHARE_READ,nullptr,OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,nullptr);
        if(handle==INVALID_HANDLE_VALUE)return false;
        BY_HANDLE_FILE_INFORMATION info{};
        if(!GetFileInformationByHandle(handle,&info)||(info.dwFileAttributes&(FILE_ATTRIBUTE_DIRECTORY|FILE_ATTRIBUTE_REPARSE_POINT)))return false;
        for(DWORD part:{info.dwVolumeSerialNumber,info.nFileIndexHigh,info.nFileIndexLow,info.nFileSizeHigh,
                        info.nFileSizeLow,info.ftLastWriteTime.dwHighDateTime,info.ftLastWriteTime.dwLowDateTime}){
            stamp+=std::to_wstring(part)+L"-";
        }
        return true;
    }
};
// The caller owns an inspected ApplicationFile until CreateProcessW returns.
inline JsonObject startFile(const std::wstring& path,PermitCheck check=nullptr,HWND origin=nullptr){
    STARTUPINFOW startup{};startup.cb=sizeof(startup);
    PROCESS_INFORMATION process{};
    const std::wstring arguments=L"\""+path+L"\"";
    std::vector<wchar_t> line(arguments.begin(),arguments.end());line.push_back(0);
    const auto directory=fs::path(path).parent_path();
    if(!isFront()||(origin&&GetForegroundWindow()!=origin)||(check&&!check()))return error(L"打开请求已失效");
    if(!CreateProcessW(path.c_str(),line.data(),nullptr,nullptr,FALSE,0,nullptr,directory.c_str(),&startup,&process))
        return error(L"程序未能启动，不会尝试提权");
    CloseHandle(process.hThread);CloseHandle(process.hProcess);return done();
}
inline JsonObject run(const JsonObject& r){
    if(!isFront())return error(L"请回到轻遥前台");
    const auto type=r.GetNamedString(L"type");
    if(type==L"chooseApp"){
        std::array<wchar_t,32768> path{};
        OPENFILENAMEW dlg{};dlg.lStructSize=sizeof(dlg);dlg.hwndOwner=GetActiveWindow();
        dlg.lpstrFilter=L"应用程序\0*.exe\0\0";
        dlg.lpstrFile=path.data();dlg.nMaxFile=static_cast<DWORD>(path.size());
        dlg.Flags=OFN_NOCHANGEDIR|OFN_DONTADDTORECENT|OFN_PATHMUSTEXIST|OFN_NODEREFERENCELINKS|OFN_FILEMUSTEXIST;
        JsonObject result;
        if(!GetOpenFileNameW(&dlg)){
            result.SetNamedValue(L"cancelled",JsonValue::CreateBooleanValue(true));return result;
        }
        ApplicationFile app;
        if(!app.inspect(path.data()))return error(L"请选择本机应用程序");
        put(result,L"path",path.data());put(result,L"stamp",app.stamp);return result;
    }
    if(type==L"openLocalApp"){
        const std::wstring path(r.GetNamedString(L"path"));
        ApplicationFile file;
        if(!file.inspect(path)||file.stamp!=std::wstring(r.GetNamedString(L"stamp"))||!isFront())
            return error(L"程序发生变化，请重新登记");
        return startFile(path);
    }
    if(type==L"openSite"){
        const std::wstring uri(r.GetNamedString(L"url"));
        if(!uri.starts_with(L"https://")||uri.find_first_of(L"\"\\ \t\r\n?#")!=std::wstring::npos||!isFront())
            return error(L"地址无效");
        return reinterpret_cast<INT_PTR>(ShellExecuteW(nullptr,L"open",uri.c_str(),nullptr,nullptr,SW_NORMAL))>32?
            done():error(L"无法启动浏览器");
    }
    return error(L"未知操作");
}
}
