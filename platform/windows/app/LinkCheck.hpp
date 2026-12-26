// Attended Windows verification only. Local buttons, no input observation,
// clipboard, simulated key events or persistent configuration.
namespace mote_link_check {
constexpr wchar_t digits[]=L"0123456789ABCDEF";

struct Entry {
    bool card=false;
    std::array<wchar_t,5> text{};
    size_t size=0;
    bool ready() const noexcept {
        if(card)return size==4;
        if(!size||text[0]==L'0')return false;
        unsigned n=0;
        for(size_t i=0;i<size;i++)n=10*n+static_cast<unsigned>(text[i]-L'0');
        return n<=254;
    }
    bool full() const noexcept {return size>=(card?4u:3u);}
    void push(size_t index) noexcept {
        if(index>=(card?16u:10u)||full())return;
        text[size++]=digits[index];
    }
    void back() noexcept {if(size)text[--size]=0;}
};
static bool validCard(std::wstring_view line) noexcept {
    if(line.size()!=71)return false;
    for(size_t i=0;i<line.size();++i){
        const auto c=line[i];
        if(i%9==8 ? c!=L' ' : !((c>=L'0'&&c<=L'9')||(c>=L'A'&&c<=L'F')))return false;
    }
    return true;
}
static bool test() noexcept {
    Entry number;
    if(number.ready())return false;
    number.push(10);number.push(2);number.push(5);number.push(5);
    if(number.ready()||!number.full())return false;
    number.back();
    if(number.full())return false;
    number.push(4);
    if(!number.ready())return false;
    Entry code;code.card=true;
    code.push(0);code.push(10);code.push(15);
    if(code.ready())return false;
    code.push(5);code.push(6);
    if(!code.ready()||std::wstring_view(code.text.data())!=L"0AF5")return false;
    code.back();
    return !code.ready() && !validCard(L"invalid") &&
           validCard(L"01234567 89ABCDEF 01234567 89ABCDEF 01234567 89ABCDEF 01234567 89ABCDEF");
}

struct Form {
    Entry entry;
    HWND root{},value{},accept{},erase{},cancel{};
    std::array<HWND,16> keys{};
    HFONT normal{},mono{};
    ULONGLONG until=0;
    bool active=false,closed=false,accepted=false;
    ~Form(){
        if(root&&IsWindow(root))DestroyWindow(root);
        if(normal)DeleteObject(normal);
        if(mono)DeleteObject(mono);
        SecureZeroMemory(entry.text.data(),entry.text.size()*sizeof(wchar_t));
    }
    void refresh() const noexcept {
        SetWindowTextW(value,entry.size?entry.text.data():L"—");
        EnableWindow(accept,entry.ready());
        EnableWindow(erase,entry.size!=0);
        for(auto key:keys)if(key)EnableWindow(key,!entry.full());
    }
    bool present() const noexcept {
        return active&&!closed&&GetTickCount64()<until&&GetForegroundWindow()==root&&
               IsWindowVisible(root)&&!IsIconic(root);
    }
    void button(HWND target) noexcept {
        if(!present()||!target||!IsWindowEnabled(target))return;
        if(target==cancel){closed=true;return;}
        if(target==accept&&entry.ready()){accepted=true;return;}
        if(target==erase)entry.back();
        else for(size_t i=0;i<keys.size();i++)if(keys[i]==target){entry.push(i);break;}
        refresh();
    }
    static LRESULT CALLBACK handler(HWND w,UINT msg,WPARAM wp,LPARAM lp) noexcept {
        if(msg==WM_NCCREATE){
            auto* create=reinterpret_cast<CREATESTRUCTW*>(lp);
            SetWindowLongPtrW(w,GWLP_USERDATA,reinterpret_cast<LONG_PTR>(create->lpCreateParams));
        }
        auto* f=reinterpret_cast<Form*>(GetWindowLongPtrW(w,GWLP_USERDATA));
        if(!f)return DefWindowProcW(w,msg,wp,lp);
        if(msg==WM_ACTIVATE){
            if(LOWORD(wp)!=WA_INACTIVE)f->active=true;
            else if(f->active)f->closed=true;
        }
        if(msg==WM_CLOSE){f->closed=true;return 0;}
        if(msg==WM_NCDESTROY){
            f->closed=true;
            f->root=nullptr;
            SetWindowLongPtrW(w,GWLP_USERDATA,0);
        }
        if(msg==WM_COMMAND&&HIWORD(wp)==BN_CLICKED&&lp){
            f->button(reinterpret_cast<HWND>(lp));
            return 0;
        }
        return DefWindowProcW(w,msg,wp,lp);
    }

    bool build(const std::wstring& header,const std::wstring& a,const std::wstring& b){
        WNDCLASSW wc{};
        wc.lpfnWndProc=handler;
        wc.hInstance=GetModuleHandleW(nullptr);
        wc.lpszClassName=L"MoteShift.LocalVerification.Entry";
        wc.hCursor=LoadCursorW(nullptr,IDC_ARROW);
        wc.hbrBackground=GetSysColorBrush(COLOR_BTNFACE);
        if(!RegisterClassW(&wc)&&GetLastError()!=ERROR_CLASS_ALREADY_EXISTS)return false;
        constexpr DWORD style=WS_CAPTION|WS_SYSMENU|WS_CLIPCHILDREN;
        RECT work{},rect{0,0,864,404};
        if(!SystemParametersInfoW(SPI_GETWORKAREA,0,&work,0)||!AdjustWindowRect(&rect,style,FALSE))return false;
        auto width=rect.right-rect.left,height=rect.bottom-rect.top;
        if(width>work.right-work.left||height>work.bottom-work.top)return false;
        root=CreateWindowExW(0,wc.lpszClassName,L"轻遥  ·  双机合成核对  B",style,
                (work.left+work.right-width)/2,(work.top+work.bottom-height)/2,width,height,
                nullptr,nullptr,wc.hInstance,this);
        if(!root||reinterpret_cast<Form*>(GetWindowLongPtrW(root,GWLP_USERDATA))!=this)return false;
        normal=CreateFontW(-19,0,0,0,FW_NORMAL,0,0,0,DEFAULT_CHARSET,0,0,0,0,L"Microsoft YaHei UI");
        const auto dc=GetDC(root);
        if(!normal||!dc){
            if(dc)ReleaseDC(root,dc);
            return false;
        }
        // Do not allow an operator to confirm a truncated public card, even
        // when the selected monospace font is unavailable and GDI substitutes.
        for(int pixels:{20,18,16,14}){
            mono=CreateFontW(-pixels,0,0,0,FW_MEDIUM,0,0,0,DEFAULT_CHARSET,0,0,0,0,L"Consolas");
            if(!mono)continue;
            const auto prior=SelectObject(dc,mono);
            SIZE one{},two{};
            const bool fits=prior&&prior!=HGDI_ERROR&&
                GetTextExtentPoint32W(dc,a.c_str(),static_cast<int>(a.size()),&one)&&
                GetTextExtentPoint32W(dc,b.c_str(),static_cast<int>(b.size()),&two)&&
                one.cx<=804&&two.cx<=804&&one.cy<=30&&two.cy<=30;
            if(prior&&prior!=HGDI_ERROR)SelectObject(dc,prior);
            if(!entry.card||fits)break;
            DeleteObject(mono);mono=nullptr;
        }
        ReleaseDC(root,dc);
        if(!mono)return false;
        auto item=[&](bool button,const wchar_t* label,int x,int y,int w,int h,HFONT font){
            const DWORD flags=button?WS_TABSTOP|BS_PUSHBUTTON:SS_LEFT|SS_NOPREFIX;
            HWND child=CreateWindowExW(0,button?L"BUTTON":L"STATIC",label,
                         WS_CHILD|WS_VISIBLE|flags,x,y,w,h,root,nullptr,wc.hInstance,nullptr);
            if(child)SendMessageW(child,WM_SETFONT,reinterpret_cast<WPARAM>(font),FALSE);
            return child;
        };
        if(!item(false,header.c_str(),24,18,814,32,normal)||
           !item(false,a.c_str(),24,59,816,32,entry.card?mono:normal)||
           !item(false,b.c_str(),24,92,816,32,entry.card?mono:normal)||
           !item(false,L"本次输入",24,138,116,32,normal))return false;
        value=item(false,L"",145,138,210,32,mono);
        erase=item(true,L"退一位",690,128,148,42,normal);
        const unsigned columns=entry.card?8:5;
        const int step=entry.card?102:164;
        for(unsigned i=0;i<columns*2;i++){
            const wchar_t key[]={digits[i],0};
            keys[i]=item(true,key,24+step*static_cast<int>(i%columns),
                184+63*static_cast<int>(i/columns),step-7,55,mono);
            if(!keys[i])return false;
        }
        cancel=item(true,L"停止",24,331,134,48,normal);
        accept=item(true,entry.card?L"两端一致，确认本轮":L"仅交换公开身份",592,331,246,48,normal);
        if(!value||!erase||!cancel||!accept)return false;
        refresh();
        ShowWindow(root,SW_SHOW);
        UpdateWindow(root);
        return true;
    }
    bool wait() noexcept {
        MSG m{};
        while(!closed&&!accepted&&GetTickCount64()<until){
            const auto status=MsgWaitForMultipleObjectsEx(0,nullptr,100,QS_ALLINPUT,MWMO_INPUTAVAILABLE);
            if(status==WAIT_FAILED)return false;
            if(!PeekMessageW(&m,nullptr,0,0,PM_REMOVE))continue;
            if(m.message==WM_QUIT){PostQuitMessage(static_cast<int>(m.wParam));return false;}
            if(m.message==WM_KEYDOWN&&m.wParam==VK_ESCAPE)return false;
            if(!IsDialogMessageW(root,&m)){TranslateMessage(&m);DispatchMessageW(&m);}
        }
        return accepted&&entry.ready()&&present();
    }
};

static JsonObject prompt(JsonObject const& request){
    constexpr auto stop=L"现场确认已停止";
    wchar_t file[MAX_PATH]{};
    const auto size=GetModuleFileNameW(nullptr,file,MAX_PATH);
    if(!size||size>=MAX_PATH||fs::path(file).filename()!=L"m0-link-check.exe")return error(stop);
    DWORD session=0;
    if(!ordinaryProcess(GetCurrentProcess())||!ProcessIdToSessionId(GetCurrentProcessId(),&session)||!session)
        return error(stop);
    const auto ms=request.GetNamedNumber(L"remaining");
    if(!(ms>0&&ms<=170000))return error(stop);
    Form form;
    form.until=GetTickCount64()+static_cast<ULONGLONG>(ms);
    form.entry.card=request.GetNamedBoolean(L"card");
    std::wstring header,a,b;
    if(form.entry.card){
        a=request.GetNamedString(L"a").c_str();
        b=request.GetNamedString(L"b").c_str();
        if(!validCard(a)||!validCard(b)||a==b)return error(stop);
        a=L"A  "+a;b=L"B  "+b;
        header=L"先比对两屏的完整指纹。两行都一致且 A 已就绪，再点选 A 行最后 4 位。";
    }else{
        auto num=request.GetNamedNumber(L"number");
        if(!(num>=1&&num<=254&&num==static_cast<unsigned>(num)))return error(stop);
        header=L"本机 B 的号码为 "+std::to_wstring(static_cast<unsigned>(num))+L"。等 A 显示等待连接，再点选 A 的号码。";
        a=L"本次只核对两边各一份假草稿和 67 包合成标记，不采集或播放声音。";
        b=L"切出窗口或按 Esc 会停止。遇到权限提示请停止，不更改设置。";
    }
    if(!form.build(header,a,b)||!form.wait())return error(stop);
    JsonObject reply;
    put(reply,L"entry",form.entry.text.data());
    return reply;
}
} // namespace mote_link_check
