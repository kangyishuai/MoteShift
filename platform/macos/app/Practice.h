// Dedicated foreground-only observation. Self-contained candidate map.
// These values are never mapped to system commands or emitted as characters.
static IOHIDDeviceRef practiceDevice;
static uint64_t practiceService;
static BOOL practiceUnreleased;
static NSTimeInterval practiceBegan;
static NSString *practiceEpoch;
static NSMutableDictionary<NSString*,NSNumber*> *practiceSources;
// A native interruption may be waiting on the host queue when Stop wins.
// Only a clean timer expiry may still vouch for that retired observation.
static NSString *practiceExpired;
static uintptr_t practiceCycle;
static NSTimer *practiceTimer;

static NSString *practiceName(uint32_t page,uint32_t use){
    if(page==7){
        switch(use){
            case 0x52:return @"up";case 0x51:return @"down";case 0x50:return @"left";
            case 0x4f:return @"right";case 0x28:return @"ok";case 0x29:return @"back";
            // RC003 candidate observed between two reference presses.
            // This is a read-only counter, never an Escape or Back command.
            case 0xf1:return @"back";
            case 0x4a:return @"home";case 0x65:return @"menu";case 0x3e:return @"voice";
            case 0x35:return @"tv";case 0x80:return @"volumeUp";case 0x81:return @"volumeDown";
        }
    }
    if(page==0x0c){
        switch(use){
            case 0xe9:return @"volumeUp";case 0xea:return @"volumeDown";
            case 0x224:return @"back";case 0x223:return @"home";case 0x40:return @"menu";
        }
    }
    return nil;
}
static BOOL practiceField(uint32_t page,uint32_t use,IOHIDElementType type,uint32_t bits,CFIndex low,CFIndex high){
    if(page!=7||use!=0xf1)return YES;
    return type==kIOHIDElementTypeInput_Button&&bits==1&&low==0&&high==1;
}
// A logical position may have multiple candidate usages. Pin one for
// this observation so edges from two aliases never form a complete press.
static BOOL practiceUsage(NSMutableDictionary<NSString*,NSNumber*> *sources,uint32_t page,uint32_t use){
    NSString *key=practiceName(page,use);
    if(!sources||!key)return NO;
    uint64_t identity=((uint64_t)page<<32)|use;
    NSNumber *prior=sources[key];
    if(prior)return prior.unsignedLongLongValue==identity;
    sources[key]=@(identity);
    return YES;
}
static BOOL practiceFocus(void){
    return NSApp.active && NSApp.keyWindow && NSApp.mainWindow==NSApp.keyWindow;
}
static BOOL practiceIdentity(IOHIDDeviceRef device,uint64_t *out){
    NSString *product=(__bridge NSString*)IOHIDDeviceGetProperty(device,CFSTR("Product"));
    io_service_t service=IOHIDDeviceGetService(device);
    return service && [product isKindOfClass:NSString.class] && [product containsString:@"小米"]
        && [product containsString:@"遥控器"] && IORegistryEntryGetRegistryEntryID(service,out)==KERN_SUCCESS && *out;
}
static BOOL practiceConfirmed(NSUInteger count,BOOL identified,uint64_t expected,uint64_t current){
    return count==1 && identified && expected!=0 && expected==current;
}
static BOOL practiceSame(uint64_t expected){
    if(!expected||!practiceFocus()||!canRead())return NO;
    NSSet *list=remotes();
    uint64_t live=0;
    BOOL identified=list.count==1 && practiceIdentity((__bridge IOHIDDeviceRef)list.anyObject,&live);
    return practiceConfirmed(list.count,identified,expected,live);
}
static BOOL practiceClose(NSString *reason,BOOL timedOut){
    [practiceTimer invalidate];practiceTimer=nil;
    IOHIDDeviceRef device=practiceDevice;
    NSString *epoch=practiceEpoch;
    practiceEpoch=nil;practiceSources=nil;practiceDevice=NULL;practiceService=0;
    if(!device)return !practiceUnreleased;
    IOHIDDeviceUnscheduleFromRunLoop(device,CFRunLoopGetMain(),kCFRunLoopCommonModes);
    IOHIDDeviceRegisterInputValueCallback(device,NULL,NULL);
    IOHIDDeviceRegisterRemovalCallback(device,NULL,NULL);
    IOReturn result=IOHIDDeviceClose(device,kIOHIDOptionsTypeNone);
    CFRelease(device);
    if(result!=kIOReturnSuccess)practiceUnreleased=YES;
    practiceExpired=timedOut&&!practiceUnreleased?epoch:nil;
    if(reason||result!=kIOReturnSuccess)
        emitEvent(@{@"type":@"practiceEnd",@"epoch":epoch,@"reason":result==kIOReturnSuccess?reason:@"未确认已停止，请退出轻遥"});
    return !practiceUnreleased;
}
static BOOL practiceEnd(NSString *reason){return practiceClose(reason,NO);}
static NSDictionary *practiceFinish(NSString *epoch){
    BOOL active=practiceDevice!=NULL;
    uint64_t original=practiceService;
    NSString *candidate=active?practiceEpoch:practiceExpired;
    BOOL released=practiceEnd(nil);
    practiceExpired=nil;
    if(!released)return fail(@"未确认释放，请退出轻遥");
    BOOL valid=[epoch isKindOfClass:NSString.class] && [candidate isEqualToString:epoch] &&
        (active?practiceSame(original):practiceFocus()&&canRead());
    return @{@"ok":@YES,@"reviewable":msFlag(valid)};
}
static void practiceLost(void *ctx,IOReturn code,void *sender){
    (void)code;
    if((uintptr_t)ctx==practiceCycle && sender==practiceDevice)practiceEnd(@"连接已断开");
}
static void practiceValue(void *ctx,IOReturn code,void *sender,IOHIDValueRef value){
    if(!practiceDevice || (uintptr_t)ctx!=practiceCycle || sender!=practiceDevice)return;
    if(!canRead()){practiceEnd(@"读键权限已变化，观察已停止");return;}
    if(!practiceFocus()){practiceEnd(@"已离开前台，观察已停止");return;}
    if(code!=kIOReturnSuccess){practiceEnd(@"未能读取按键，观察已停止");return;}
    IOHIDElementRef element=IOHIDValueGetElement(value);
    if(IOHIDElementGetDevice(element)!=practiceDevice)return;
    const uint32_t page=IOHIDElementGetUsagePage(element),use=IOHIDElementGetUsage(element);
    NSString *key=practiceName(page,use);
    if(!key||!practiceField(page,use,IOHIDElementGetType(element),IOHIDElementGetReportSize(element),
                            IOHIDElementGetLogicalMin(element),IOHIDElementGetLogicalMax(element)))return;
    const NSTimeInterval elapsed=NSProcessInfo.processInfo.systemUptime-practiceBegan;
    if(elapsed<0){practiceEnd(@"计时异常，观察已停止");return;}
    if(elapsed>=60){
        BOOL same=practiceSame(practiceService);
        practiceClose(same?@"一分钟已到，观察已停止":@"设备发生变化",same);return;
    }
    if(!practiceUsage(practiceSources,page,use)){
        practiceEnd(@"同一位置出现不同按键报告，已停止核对");return;
    }
    emitEvent(@{@"ms":@((uint64_t)(elapsed*1000)),@"type":@"practiceInput",@"epoch":practiceEpoch,@"key":key,@"down":msFlag(IOHIDValueGetIntegerValue(value)!=0)});
}
static NSDictionary *practiceStart(NSString *epoch){
    if(practiceUnreleased || practiceDevice || !practiceFocus() || !canRead() || ![epoch isKindOfClass:NSString.class] || !epoch.length)
        return fail(@"请检查输入监控与前台状态");
    NSSet *candidates=remotes();
    if(candidates.count!=1)return fail(@"请仅连接一只 RC003");
    IOHIDDeviceRef device=(__bridge IOHIDDeviceRef)candidates.anyObject;
    uint64_t serial=0;
    if(!practiceIdentity(device,&serial) || IOHIDDeviceOpen(device,kIOHIDOptionsTypeNone)!=kIOReturnSuccess)
        return fail(@"无法核对只读设备");
    practiceService=serial;
    practiceDevice=(IOHIDDeviceRef)CFRetain(device);
    practiceExpired=nil;
    practiceEpoch=[epoch copy];practiceCycle++;
    practiceSources=[NSMutableDictionary dictionary];
    practiceBegan=NSProcessInfo.processInfo.systemUptime;
    NSMutableArray *allowed=[NSMutableArray array];
    for(uint32_t pg=7;pg<=12;pg+=5)
        for(uint32_t u=0;u<=0x224;u++)
            if(practiceName(pg,u))[allowed addObject:@{@"UsagePage":@(pg),@"Usage":@(u)}];
    IOHIDDeviceSetInputValueMatchingMultiple(device,(__bridge CFArrayRef)allowed);
    IOHIDDeviceRegisterInputValueCallback(device,practiceValue,(void*)practiceCycle);
    IOHIDDeviceRegisterRemovalCallback(device,practiceLost,(void*)practiceCycle);
    IOHIDDeviceScheduleWithRunLoop(device,CFRunLoopGetMain(),kCFRunLoopCommonModes);
    NSTimeInterval until=practiceBegan+60;
    practiceTimer=[NSTimer timerWithTimeInterval:0.75 repeats:YES block:^(NSTimer *timer){
        if(timer!=practiceTimer||!practiceDevice)return;
        if(!canRead()){practiceEnd(@"读键权限已变化，观察已停止");return;}
        if(!practiceFocus()){practiceEnd(@"已离开前台，观察已停止");return;}
        if(!practiceSame(practiceService)){practiceEnd(@"设备发生变化");return;}
        if(NSProcessInfo.processInfo.systemUptime>=until)practiceClose(@"一分钟已到，观察已停止",YES);
    }];
    [[NSRunLoop mainRunLoop] addTimer:practiceTimer forMode:NSRunLoopCommonModes];
    return ok();
}
