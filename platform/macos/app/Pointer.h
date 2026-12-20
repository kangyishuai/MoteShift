// Target-bound pointer and window movement. No synthetic button down/up,
// drag lock or input injection. Invoke only a rechecked accessibility control.
static NSString *pointWindow;
static id pointElement;
static NSString *pointTitle;
static CGPoint checkedPoint;
static NSTimeInterval pointUntil;
static NSTimeInterval pointProofUntil;

static void clearPoint(void){
    pointWindow=nil;pointElement=nil;pointTitle=nil;pointUntil=0;pointProofUntil=0;
}
static BOOL physicalButtonDown(void){
    for(int i=0;i<5;i++)if(CGEventSourceButtonState(kCGEventSourceStateCombinedSessionState,(CGMouseButton)i))return YES;
    return NO;
}
static BOOL mousePoint(CGPoint *point){
    CGEventRef event=CGEventCreate(NULL);
    if(!event)return NO;
    *point=CGEventGetLocation(event);CFRelease(event);
    return isfinite(point->x)&&isfinite(point->y);
}
static BOOL pointRect(AXUIElementRef item,CGRect *out){
    id position=attribute(item,kAXPositionAttribute),size=attribute(item,kAXSizeAttribute);
    if(!position||!size||CFGetTypeID((__bridge CFTypeRef)position)!=AXValueGetTypeID()
       ||CFGetTypeID((__bridge CFTypeRef)size)!=AXValueGetTypeID())return NO;
    return AXValueGetValue((__bridge AXValueRef)position,kAXValueCGPointType,&out->origin)
        && AXValueGetValue((__bridge AXValueRef)size,kAXValueCGSizeType,&out->size)
        && isfinite(out->origin.x)&&isfinite(out->origin.y)&&isfinite(out->size.width)&&isfinite(out->size.height)
        && out->size.width>=12&&out->size.height>=12;
}
static BOOL pointGuard(AXUIElementRef window,NSRunningApplication *app){
    pid_t pid=0;
    return pointWindow && NSProcessInfo.processInfo.systemUptime<pointUntil&&practiceFocus()&&AXIsProcessTrusted()
        &&!physicalButtonDown()&&!app.hidden&&!app.terminated&&[app isEqual:[NSRunningApplication runningApplicationWithProcessIdentifier:app.processIdentifier]]
        &&AXUIElementGetPid(window,&pid)==kAXErrorSuccess&&pid==app.processIdentifier;
}
static id atPoint(CGPoint p,AXUIElementRef window,pid_t expected){
    AXUIElementRef root=AXUIElementCreateSystemWide(),found=NULL;
    if(!root)return nil;
    AXError result=AXUIElementCopyElementAtPosition(root,(float)p.x,(float)p.y,&found);
    CFRelease(root);
    if(result!=kAXErrorSuccess||!found)return nil;
    id item=CFBridgingRelease(found);
    pid_t pid=0;AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)item,0.05);
    if(AXUIElementGetPid((__bridge AXUIElementRef)item,&pid)!=kAXErrorSuccess||pid!=expected)return nil;
    id owned=attribute((__bridge AXUIElementRef)item,kAXWindowAttribute);
    if(!owned||!CFEqual(window,(__bridge CFTypeRef)owned))return nil;
    return item;
}

static BOOL pointStillOver(CGPoint p,AXUIElementRef window,NSRunningApplication *app,id item){
    CGPoint now;
    if(!pointGuard(window,app)||!mousePoint(&now)||!CGPointEqualToPoint(p,now))return NO;
    id live=atPoint(now,window,app.processIdentifier);
    return live&&CFEqual((__bridge CFTypeRef)live,(__bridge CFTypeRef)item)
        &&pointGuard(window,app)&&mousePoint(&now)&&CGPointEqualToPoint(p,now);
}

static NSString *pressLabel(id item){
    AXUIElementRef node=(__bridge AXUIElementRef)item;
    id role=attribute(node,kAXRoleAttribute);
    if(![role isEqual:@"AXButton"]&&![role isEqual:@"AXCheckBox"]&&![role isEqual:@"AXRadioButton"])return nil;
    if(![attribute(node,kAXEnabledAttribute) boolValue])return nil;
    id title=attribute(node,kAXTitleAttribute);
    return [title isKindOfClass:NSString.class]&&[title length]>0&&[title length]<=100?title:nil;
}

static BOOL pointScroll(id item,AXUIElementRef window,NSRunningApplication *app,CGPoint p,BOOL down){
    id current=item;
    for(int i=0;current&&i<9;i++){
        if(CFGetTypeID((__bridge CFTypeRef)current)!=AXUIElementGetTypeID())break;
        AXUIElementRef node=(__bridge AXUIElementRef)current;
        AXUIElementSetMessagingTimeout(node,0.05);
        id bar=attribute(node,kAXVerticalScrollBarAttribute);
        if(bar&&CFGetTypeID((__bridge CFTypeRef)bar)==AXUIElementGetTypeID()){
            AXUIElementRef control=(__bridge AXUIElementRef)bar;
            AXUIElementSetMessagingTimeout(control,0.08);
            id owner=attribute(control,kAXWindowAttribute);
            CGPoint now;
            if(!owner||!CFEqual((__bridge CFTypeRef)owner,window)||!mousePoint(&now)||
               !CGPointEqualToPoint(now,p)||!pointStillOver(p,window,app,item))return NO;
            return AXUIElementPerformAction(control,down?kAXIncrementAction:kAXDecrementAction)==kAXErrorSuccess;
        }
        if(CFEqual(node,window))break;
        current=attribute(node,kAXParentAttribute);
    }
    return NO;
}

static NSDictionary *pointerAction(NSDictionary *r){
    NSString *op=r[@"action"],*target=r[@"id"];
    if([op isEqual:@"stop"]){clearPoint();return ok();}
    if([op isEqual:@"select"]){
        clearPoint();
        pointWindow=[target copy];pointUntil=NSProcessInfo.processInfo.systemUptime+90;
    }
    id proofItem=pointElement;
    NSString *proofTitle=pointTitle;
    pointElement=nil;pointTitle=nil;
    if(!pointWindow||![pointWindow isEqual:target])return fail(@"请重新选择窗口");
    NSDictionary *ref=targets[pointWindow];
    NSRunningApplication *app=ref[@"app"];
    id handle=ref[@"handle"];
    if(!handle||handle==NSNull.null||!app)return fail(@"需要可核对的窗口");
    if(![app.localizedName isEqual:r[@"app"]]||
       ![app.bundleIdentifier isEqual:r[@"bundle"]]||privateWindow(app,r[@"private"])||
       ![attribute((__bridge AXUIElementRef)handle,kAXTitleAttribute) isEqual:r[@"title"]]){
        clearPoint();return fail(@"窗口标题或授权已变化");
    }
    AXUIElementRef window=(__bridge AXUIElementRef)handle;
    CGRect rect;CGPoint point;
    if(!pointGuard(window,app)||!pointRect(window,&rect)||!mousePoint(&point)||
        [attribute(window,kAXMinimizedAttribute) boolValue])return fail(@"无法核对目标窗口");
    NSString *label=nil;
    BOOL verified=NO;
    if(![op isEqual:@"press"]){pointElement=nil;pointTitle=nil;}
    NSInteger dx=[r[@"dx"] integerValue],dy=[r[@"dy"] integerValue];
    if(dx < -96 || dx>96 || dy < -96 || dy>96 || (dx&&dy))return fail(@"步长无效");
    if(([op isEqual:@"move"]||[op isEqual:@"window"])&&!dx&&!dy)return fail(@"请明确移动方向");
    if([op isEqual:@"scroll"]&&(!dy||dx))return fail(@"请明确滚动方向");
    if([op isEqual:@"move"]){
        if(!CGRectContainsPoint(rect,point))point=CGPointMake(CGRectGetMidX(rect),CGRectGetMidY(rect));
        point.x=MAX(CGRectGetMinX(rect)+2,MIN(CGRectGetMaxX(rect)-2,point.x+dx));
        point.y=MAX(CGRectGetMinY(rect)+2,MIN(CGRectGetMaxY(rect)-2,point.y+dy));
        uint32_t n=0;CGDirectDisplayID display=0;
        if(CGGetDisplaysWithPoint(point,1,&display,&n)!=kCGErrorSuccess||n!=1||
            !atPoint(point,window,app.processIdentifier)||!pointGuard(window,app)
            ||CGWarpMouseCursorPosition(point)!=kCGErrorSuccess)return fail(@"指针不能移动到此处");
        CGPoint now;
        if(!mousePoint(&now)||fabs(now.x-point.x)>1||fabs(now.y-point.y)>1||
           !atPoint(now,window,app.processIdentifier))return fail(@"移动位置未确认");
        point=now;verified=YES;
    }else if([op isEqual:@"window"]){
        if([attribute(window,CFSTR("AXFullScreen")) boolValue])return fail(@"请先退出全屏");
        CGPoint goal=CGPointMake(rect.origin.x+dx,rect.origin.y+dy);
        CGRect grip=CGRectMake(goal.x+12,goal.y+2,MIN(rect.size.width/2,64),18);
        CGDirectDisplayID displays[32];uint32_t n=0;BOOL visible=NO;
        if(CGGetActiveDisplayList(32,displays,&n)==kCGErrorSuccess)
            for(uint32_t i=0;i<n;i++)if(CGRectContainsRect(CGDisplayBounds(displays[i]),grip)){visible=YES;break;}
        if(!visible||!pointGuard(window,app))return fail(@"窗口不能移出屏幕");
        AXValueRef dest=AXValueCreate(kAXValueCGPointType,&goal);
        if(!dest)return fail(@"坐标无效");
        AXError result=AXUIElementSetAttributeValue(window,kAXPositionAttribute,dest);CFRelease(dest);
        if(result!=kAXErrorSuccess)return fail(@"应用不支持移动窗口");
        if(!pointRect(window,&rect)||fabs(rect.origin.x-goal.x)>1||fabs(rect.origin.y-goal.y)>1)
            return fail(@"未收到窗口移动回执");
        point=rect.origin;verified=YES;
    }else if([op isEqual:@"probe"]||[op isEqual:@"press"]||[op isEqual:@"scroll"]){
        const BOOL checking=[op isEqual:@"probe"];
        if(!CGRectContainsPoint(rect,point))return checking?@{@"ok":@NO,@"targetValid":@YES}:fail(@"请先移动指针");
        id item=atPoint(point,window,app.processIdentifier);
        if(!item)return checking&&pointGuard(window,app)?@{@"ok":@NO,@"targetValid":@YES}:fail(@"指针下方的对象不属于所选窗口");
        if([op isEqual:@"scroll"]){
            if(!pointScroll(item,window,app,point,dy>0))return fail(@"目标没有可控滚动条");
        }else{
            label=pressLabel(item);
            if(!label.length)return checking&&pointGuard(window,app)?@{@"ok":@NO,@"targetValid":@YES}:fail(@"未找到带名称的可点击控件");
            if([op isEqual:@"probe"]){
                pointElement=item;pointTitle=label;checkedPoint=point;
                pointProofUntil=NSProcessInfo.processInfo.systemUptime+8;
            }else{
                BOOL matched=proofItem && [proofTitle isEqual:label] && CFEqual((__bridge CFTypeRef)item,(__bridge CFTypeRef)proofItem)
                  && CGPointEqualToPoint(point,checkedPoint)&&NSProcessInfo.processInfo.systemUptime<pointProofUntil;
                pointElement=nil;pointTitle=nil;
                if(!matched||!pointStillOver(point,window,app,item)||NSProcessInfo.processInfo.systemUptime>=pointProofUntil||AXUIElementPerformAction((__bridge AXUIElementRef)item,kAXPressAction)!=kAXErrorSuccess)
                    return fail(@"目标已变或没有收到点击回执");
                label=nil;
            }
        }
    }else if(![op isEqual:@"select"])return fail(@"未知指针动作");
    return @{@"ok":@YES,@"verified":msFlag(verified),@"label":label?:@"",@"x":@(lround(point.x)),@"y":@(lround(point.y))};
}
