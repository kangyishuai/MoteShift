// Target an already running application by its exact PID. Only fixed Apple
// events from the supported players' dictionaries are emitted. No AppleScript
// source, shell, user-selectable event identifiers or global media keys.
typedef NSAppleEventDescriptor *MSDescriptor;
typedef BOOL (^MSPlayerGuard)(void);
static NSMutableDictionary<NSString*,NSRunningApplication*> *playerApps;
static NSString *playerJob;
static NSDictionary *playerPin;

static MSDescriptor playerObject(OSType cls,OSType form,MSDescriptor key,MSDescriptor owner){
    if(!key)return nil;
    MSDescriptor record=[NSAppleEventDescriptor recordDescriptor];
    [record setDescriptor:[NSAppleEventDescriptor descriptorWithTypeCode:cls] forKeyword:keyAEDesiredClass];
    [record setDescriptor:[NSAppleEventDescriptor descriptorWithEnumCode:form] forKeyword:keyAEKeyForm];
    [record setDescriptor:key forKeyword:keyAEKeyData];
    [record setDescriptor:owner?:[NSAppleEventDescriptor nullDescriptor] forKeyword:keyAEContainer];
    return [record coerceToDescriptorType:typeObjectSpecifier];
}

static MSDescriptor playerProperty(OSType key,MSDescriptor owner){
    return playerObject(typeProperty,formPropertyID,[NSAppleEventDescriptor descriptorWithTypeCode:key],owner);
}

static BOOL playerValid(NSString *job,NSRunningApplication *app,NSTimeInterval until){
    __block BOOL valid=NO;
    dispatch_sync(dispatch_get_main_queue(),^{
        valid=[playerJob isEqual:job]&&practiceFocus()&&NSProcessInfo.processInfo.systemUptime<until&&
            !app.terminated&&[app isEqual:[NSRunningApplication runningApplicationWithProcessIdentifier:app.processIdentifier]];
    });
    return valid;
}

static MSDescriptor playerRequest(MSPlayerGuard valid,NSRunningApplication *app,OSType cls,OSType event,MSDescriptor direct,MSDescriptor data){
    MSDescriptor target=[NSAppleEventDescriptor descriptorWithProcessIdentifier:app.processIdentifier];
    MSDescriptor req=[NSAppleEventDescriptor appleEventWithEventClass:cls eventID:event targetDescriptor:target
        returnID:kAutoGenerateReturnID transactionID:kAnyTransactionID];
    if(direct)[req setParamDescriptor:direct forKeyword:keyDirectObject];
    if(data)[req setParamDescriptor:data forKeyword:keyAEData];
    NSError *error=nil;
    if(!valid())return nil;
    MSDescriptor reply=[req sendEventWithOptions:NSAppleEventSendWaitForReply|NSAppleEventSendNeverInteract timeout:1.2 error:&error];
    if(error||[reply paramDescriptorForKeyword:keyErrorNumber].int32Value)return nil;
    return reply;
}
static MSDescriptor playerGet(MSPlayerGuard valid,NSRunningApplication *app,MSDescriptor property){
    if(!property)return nil;
    return [playerRequest(valid,app,kAECoreSuite,kAEGetData,property,nil) paramDescriptorForKeyword:keyDirectObject];
}

static NSDictionary *playerRead(MSPlayerGuard valid,NSRunningApplication *app){
    BOOL music=[app.bundleIdentifier isEqual:@"com.apple.Music"];
    MSDescriptor document=nil;id identity=nil;
    if(music){
        MSDescriptor current=playerProperty('pTrk',nil);
        if(!current)return nil;
        NSString *track=playerGet(valid,app,playerProperty('pPIS',current)).stringValue;
        if(!track.length)return nil;
        identity=track;
    }else{
        MSDescriptor first=playerObject('cwin',formAbsolutePosition,[NSAppleEventDescriptor descriptorWithInt32:1],nil);
        if(!first)return nil;
        MSDescriptor windowID=playerGet(valid,app,playerProperty('ID  ',first));
        if(!windowID||windowID.int32Value<=0)return nil;
        MSDescriptor window=playerObject('cwin',formUniqueID,windowID,nil);
        if(!window)return nil;
        document=playerProperty('docu',window);
        if(!document)return nil;
        NSURL *movie=playerGet(valid,app,playerProperty('file',document)).fileURLValue;
        // Exclude unsaved recordings and live capture windows.
        if(!movie.isFileURL)return nil;
        identity=@[@(windowID.int32Value),movie];
    }
    MSDescriptor status=playerGet(valid,app,playerProperty(music?'pPlS':'play',document));
    if(!music)status=[status coerceToDescriptorType:typeBoolean];
    if(!status)return nil;
    BOOL playing=music?status.enumCodeValue=='kPSP':status.booleanValue;
    if(music&&status.enumCodeValue!='kPSP'&&status.enumCodeValue!='kPSp'&&status.enumCodeValue!='kPSS')return nil;
    MSDescriptor pos=playerGet(valid,app,playerProperty(music?'pPos':'time',document));
    MSDescriptor vol=playerGet(valid,app,playerProperty(music?'pVol':'volu',document));
    MSDescriptor duration=playerGet(valid,app,playerProperty(music?'pDur':'durn',music?playerProperty('pTrk',nil):document));
    pos=[pos coerceToDescriptorType:typeIEEE64BitFloatingPoint];
    vol=[vol coerceToDescriptorType:(music?typeSInt32:typeIEEE64BitFloatingPoint)];
    duration=[duration coerceToDescriptorType:typeIEEE64BitFloatingPoint];
    NSMutableDictionary *output=[@{@"playing":msFlag(playing)} mutableCopy];
    NSMutableArray *actions=[NSMutableArray arrayWithObject:playing?@"pause":@"play"];
    if(pos&&duration&&isfinite(pos.doubleValue)&&isfinite(duration.doubleValue)&&
        pos.doubleValue>=0&&duration.doubleValue>0&&duration.doubleValue>=pos.doubleValue){
        output[@"position"]=@(pos.doubleValue);
        output[@"duration"]=@(duration.doubleValue);
        [actions addObjectsFromArray:@[@"backward",@"forward"]];
    }
    double volume=music?vol.int32Value:vol.doubleValue*100.0;
    if(vol&&isfinite(volume)&&volume>=0&&volume<=100){
        output[@"volume"]=@(lround(volume));[actions addObjectsFromArray:@[@"lower",@"raise"]];
    }
    output[@"allowed"]=actions;
    return @{@"identity":identity,@"document":document?:NSNull.null,@"facts":output};
}

static BOOL playerEffect(MSPlayerGuard valid,NSRunningApplication *app,NSDictionary *snapshot,NSString *action){
    NSDictionary *facts=snapshot[@"facts"];
    if(![facts[@"allowed"] containsObject:action])return NO;
    BOOL music=[app.bundleIdentifier isEqual:@"com.apple.Music"];
    MSDescriptor doc=music?nil:snapshot[@"document"];
    if(music){
        MSDescriptor track=playerProperty('pTrk',nil);
        if(!track||![playerGet(valid,app,playerProperty('pPIS',track)).stringValue isEqual:snapshot[@"identity"]])return NO;
    }else{
        NSURL *movie=playerGet(valid,app,playerProperty('file',doc)).fileURLValue;
        if(!movie.isFileURL||![movie isEqual:[snapshot[@"identity"] lastObject]])return NO;
    }
    if([action isEqual:@"play"]||[action isEqual:@"pause"]){
        BOOL start=[action isEqual:@"play"];
        return playerRequest(valid,app,music?'hook':'MVWR',music?(start?'Play':'Paus'):(start?'play':'paus'),doc,nil)!=nil;
    }
    BOOL seek=[action isEqual:@"backward"]||[action isEqual:@"forward"];
    BOOL up=[action isEqual:@"forward"]||[action isEqual:@"raise"];
    double change=up?1.0:-1.0;
    double n=seek?[facts[@"position"] doubleValue]+change*10.0:[facts[@"volume"] doubleValue]+change*5.0;
    n=MAX(0,MIN(n,seek?[facts[@"duration"] doubleValue]:100));
    MSDescriptor value=(!seek&&music)?[NSAppleEventDescriptor descriptorWithInt32:(int32_t)n]:
        [NSAppleEventDescriptor descriptorWithDouble:(!seek?n/100.0:n)];
    MSDescriptor field=playerProperty(seek?(music?'pPos':'time'):(music?'pVol':'volu'),doc);
    return field&&playerRequest(valid,app,kAECoreSuite,kAESetData,field,value)!=nil;
}

static NSDictionary *playerAction(NSDictionary *request){
    NSString *kind=request[@"type"];
    if([kind isEqual:@"playerStop"]){
        playerJob=nil;playerApps=nil;playerPin=nil;return ok();
    }
    NSString *job=request[@"job"];
    if(!practiceFocus()||![job isKindOfClass:NSString.class]||!job.length)return fail(@"请在前台选择播放器");
    if([kind isEqual:@"playerList"]){
        playerPin=nil;playerJob=nil;playerApps=[NSMutableDictionary dictionary];
        NSMutableArray *items=[NSMutableArray array];
        for(NSString *bundle in @[@"com.apple.Music",@"com.apple.QuickTimePlayerX"]){
            NSArray *list=[NSRunningApplication runningApplicationsWithBundleIdentifier:bundle];
            if(list.count!=1)continue;
            NSRunningApplication *app=list.firstObject;
            NSString *ref=NSUUID.UUID.UUIDString;
            playerApps[ref]=app;
            [items addObject:@{@"id":ref,@"name":app.localizedName?:bundle}];
        }
        emitEvent(@{@"type":@"player",@"job":job,@"ok":@YES,@"items":items});
        return ok();
    }
    NSString *ref=request[@"id"], *action=request[@"action"];
    NSRunningApplication *app=playerApps[ref];
    BOOL query=[action isEqual:@"inspect"];
    if(!app||app.terminated||playerJob||(!query&&![playerPin[@"id"] isEqual:ref]))return fail(@"请重新选择播放器");
    NSDictionary *old=playerPin;
    playerJob=job;
    NSTimeInterval until=NSProcessInfo.processInfo.systemUptime+(query?30:6);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0),^{
        @autoreleasepool {
            __block NSDictionary *newState=nil;
            __block BOOL issued=NO;
            MSPlayerGuard maySend=^BOOL{return playerValid(job,app,until);};
            @try{
                if(query&&maySend()){
                    MSDescriptor target=[NSAppleEventDescriptor descriptorWithProcessIdentifier:app.processIdentifier];
                    OSStatus permission=target.aeDesc && maySend()?
                        AEDeterminePermissionToAutomateTarget(target.aeDesc,typeWildCard,typeWildCard,true):errAEEventNotPermitted;
                    if(permission==noErr && playerValid(job,app,until))newState=playerRead(maySend,app);
                }else if(!query && maySend()){
                    NSDictionary *before=playerRead(maySend,app);
                    if(before&&[before[@"identity"] isEqual:old[@"identity"]]&&playerValid(job,app,until)){
                        issued=YES;
                        BOOL accepted=playerEffect(maySend,app,before,action);
                        if(accepted&&maySend()){
                            NSDictionary *after=playerRead(maySend,app);
                            if([after[@"identity"] isEqual:before[@"identity"]])newState=after;
                        }
                    }
                }
            }@catch(NSException *exception){(void)exception;newState=nil;}
            dispatch_async(dispatch_get_main_queue(),^{
                if(![playerJob isEqual:job])return;
                playerJob=nil;
                BOOL valid=newState && practiceFocus() && !app.terminated && NSProcessInfo.processInfo.systemUptime<until;
                playerPin=valid?@{@"id":ref,@"identity":newState[@"identity"]}:nil;
                emitEvent(@{@"type":@"player",@"job":job,@"ok":msFlag(valid),@"issued":msFlag(issued),
                    @"facts":valid?newState[@"facts"]:@{}});
            });
        }
    });
    return ok();
}
