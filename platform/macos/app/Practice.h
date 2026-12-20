// Dedicated foreground-only observation. Self-contained candidate map.
// These values are never mapped to system commands or emitted as characters.
static IOHIDDeviceRef practiceDevice;
static uint64_t practiceService;
static BOOL practiceUnreleased;
static NSTimeInterval practiceBegan;
static NSString *practiceEpoch;
static uintptr_t practiceCycle;
static NSTimer *practiceTimer;

static NSString *practiceName(uint32_t page,uint32_t use){
    if(page==7){
        switch(use){
            case 0x52:return @"up";case 0x51:return @"down";case 0x50:return @"left";
            case 0x4f:return @"right";case 0x28:return @"ok";case 0x29:return @"back";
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
static BOOL practiceFocus(void){
    return NSApp.active && NSApp.keyWindow && NSApp.mainWindow==NSApp.keyWindow;
}
static BOOL practiceIdentity(IOHIDDeviceRef device,uint64_t *out){
    NSString *product=(__bridge NSString*)IOHIDDeviceGetProperty(device,CFSTR("Product"));
    io_service_t service=IOHIDDeviceGetService(device);
    return service && [product isKindOfClass:NSString.class] && [product containsString:@"小米"]
        && [product containsString:@"遥控器"] && IORegistryEntryGetRegistryEntryID(service,out)==KERN_SUCCESS && *out;
}
static BOOL practiceEnd(NSString *reason){
    [practiceTimer invalidate];practiceTimer=nil;
    IOHIDDeviceRef device=practiceDevice;
    NSString *epoch=practiceEpoch;
    practiceEpoch=nil;practiceDevice=NULL;practiceService=0;
    if(!device)return !practiceUnreleased;
    IOHIDDeviceUnscheduleFromRunLoop(device,CFRunLoopGetMain(),kCFRunLoopCommonModes);
    IOHIDDeviceRegisterInputValueCallback(device,NULL,NULL);
    IOHIDDeviceRegisterRemovalCallback(device,NULL,NULL);
    IOReturn result=IOHIDDeviceClose(device,kIOHIDOptionsTypeNone);
    CFRelease(device);
    if(result!=kIOReturnSuccess)practiceUnreleased=YES;
    if(reason||result!=kIOReturnSuccess)
        emitEvent(@{@"type":@"practiceEnd",@"epoch":epoch,@"reason":result==kIOReturnSuccess?reason:@"未确认已停止，请退出轻遥"});
    return !practiceUnreleased;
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
    NSString *key=practiceName(IOHIDElementGetUsagePage(element),IOHIDElementGetUsage(element));
    if(!key)return;
    const NSTimeInterval elapsed=NSProcessInfo.processInfo.systemUptime-practiceBegan;
    if(elapsed>=60||elapsed<0){practiceEnd(@"观察结束");return;}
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
    practiceEpoch=[epoch copy];practiceCycle++;
    practiceBegan=NSProcessInfo.processInfo.systemUptime;
    NSMutableArray *allowed=[NSMutableArray array];
    for(uint32_t pg=7;pg<=12;pg+=5)
        for(uint32_t u=0;u<=0x224;u++)
            if(practiceName(pg,u))[allowed addObject:@{@"UsagePage":@(pg),@"Usage":@(u)}];
    IOHIDDeviceSetInputValueMatchingMultiple(device,(__bridge CFArrayRef)allowed);
    IOHIDDeviceRegisterInputValueCallback(device,practiceValue,(void*)practiceCycle);
    IOHIDDeviceRegisterRemovalCallback(device,practiceLost,(void*)practiceCycle);
    IOHIDDeviceScheduleWithRunLoop(device,CFRunLoopGetMain(),kCFRunLoopCommonModes);
    NSTimeInterval until=NSProcessInfo.processInfo.systemUptime+60;
    practiceTimer=[NSTimer timerWithTimeInterval:0.75 repeats:YES block:^(NSTimer *timer){
        if(timer!=practiceTimer||!practiceDevice)return;
        if(!canRead()){practiceEnd(@"读键权限已变化，观察已停止");return;}
        if(!practiceFocus()){practiceEnd(@"已离开前台，观察已停止");return;}
        if(NSProcessInfo.processInfo.systemUptime>=until){practiceEnd(@"一分钟已到，观察已停止");return;}
        NSSet *list=remotes();uint64_t live=0;
        if(list.count!=1||!practiceIdentity((__bridge IOHIDDeviceRef)list.anyObject,&live)||live!=practiceService)
            practiceEnd(@"设备发生变化");
    }];
    [[NSRunLoop mainRunLoop] addTimer:practiceTimer forMode:NSRunLoopCommonModes];
    return ok();
}
