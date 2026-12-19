// Local-only target reference. No raw OS identifiers or window metadata are
// sent to the network endpoint. Never unhide an app or restore a minimized view.
static BOOL ordinaryChildren(AXUIElementRef element){
    id children=attribute(element,kAXChildrenAttribute);
    if(![children isKindOfClass:NSArray.class]||[children count]>64)return NO;
    for(id child in children){
        if(CFGetTypeID((__bridge CFTypeRef)child)!=AXUIElementGetTypeID())return NO;
        AXUIElementRef view=(__bridge AXUIElementRef)child;
        AXUIElementSetMessagingTimeout(view,0.012);
        id role=attribute(view,kAXRoleAttribute);
        if(!role||[role isEqual:(__bridge NSString*)kAXSheetRole])return NO;
    }
    return YES;
}
static NSDictionary *sharedWindow(NSDictionary *r,PermitCheck check) {
    const BOOL activate=[r[@"type"] isEqual:@"peerFocus"];
    const CFTimeInterval begun=NSProcessInfo.processInfo.systemUptime;
    NSDictionary *ref=targets[r[@"id"]];
    NSRunningApplication *app=ref[@"app"];
    id handle=ref[@"handle"];
    NSWindow *origin=NSApp.keyWindow;
    if(!NSApp.active||!origin||origin!=NSApp.mainWindow||!AXIsProcessTrusted()||!app||
       app.hidden||app.terminated||handle==NSNull.null||!handle||
       ![app.bundleIdentifier isEqual:r[@"bundle"]]||![app.localizedName isEqual:r[@"app"]]||
       ![app isEqual:[NSRunningApplication runningApplicationWithProcessIdentifier:app.processIdentifier]])
        return fail(@"应用或权限已经变化");
    if(privateWindow(app,r[@"private"]))return fail(@"私密应用不能共享");
    AXUIElementRef element=(__bridge AXUIElementRef)handle;
    pid_t pid=0;
    if(AXUIElementGetPid(element,&pid)!=kAXErrorSuccess||pid!=app.processIdentifier||
        ![attribute(element,kAXRoleAttribute) isEqual:(__bridge NSString*)kAXWindowRole]||
        ![attribute(element,kAXSubroleAttribute) isEqual:(__bridge NSString*)kAXStandardWindowSubrole]||
        ![attribute(element,kAXMinimizedAttribute) isEqual:@NO]||
        [attribute(element,kAXModalAttribute) boolValue]||
        !ordinaryChildren(element)||
        ![attribute(element,kAXTitleAttribute) isEqual:r[@"title"]])
        return fail(@"需要原来的普通窗口");
    if(!NSApp.active||origin!=NSApp.keyWindow||app.hidden||app.terminated||
       NSProcessInfo.processInfo.systemUptime-begun>0.22)return fail(@"切换请求已过期");
    if(!activate)return ok();
    // There is no application-level fallback. A request for A must never
    // activate whichever other window of that application happens to be main.
    if(!AXIsProcessTrusted()||!check||!check())return fail(@"一次许可已撤销");
    return AXUIElementPerformAction(element,kAXRaiseAction)==kAXErrorSuccess
        ?ok():fail(@"窗口没有接受置顶请求");
}
