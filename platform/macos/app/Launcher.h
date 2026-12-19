// A user gesture can select an installed application, not a command line.
static NSDictionary *launchIdentity(NSURL *url){
    if(!url || !url.isFileURL || [url.pathExtension caseInsensitiveCompare:@"app"]!=NSOrderedSame)
        return fail(@"请选择本机应用");
    NSURL *local=url.URLByResolvingSymlinksInPath;
    NSNumber *onDisk=nil;
    if(![local getResourceValue:&onDisk forKey:NSURLVolumeIsLocalKey error:nil]||!onDisk.boolValue)
        return fail(@"仅允许本地卷上的应用");
    NSBundle *bundle=[NSBundle bundleWithURL:local];
    NSString *identity=bundle.bundleIdentifier;
    NSString *path=bundle.executableURL.URLByResolvingSymlinksInPath.path;
    if(!identity.length||!path.length||![path hasPrefix:[local.path stringByAppendingString:@"/Contents/MacOS/"]]||
       ![NSFileManager.defaultManager isExecutableFileAtPath:path])return fail(@"无法核对应用包");
    NSDictionary *attr=[NSFileManager.defaultManager attributesOfItemAtPath:path error:nil];
    if(![attr[NSFileType] isEqual:NSFileTypeRegular]||!attr[NSFileSystemFileNumber]||!attr[NSFileModificationDate])
        return fail(@"应用文件不可用");
    NSString *stamp=[NSString stringWithFormat:@"%@-%@-%@-%.9f",identity,attr[NSFileSystemFileNumber],attr[NSFileSize],
        [attr[NSFileModificationDate] timeIntervalSince1970]];
    return @{@"path":local.path,@"stamp":stamp};
}

static NSDictionary *launchAction(NSDictionary *request){
    NSString *kind=request[@"type"];
    if(!practiceFocus())return fail(@"请回到轻遥前台");
    if([kind isEqual:@"chooseApp"]){
        NSOpenPanel *picker=[NSOpenPanel openPanel];
        picker.title=@"选择允许打开的本机应用";
        picker.allowedContentTypes=@[UTTypeApplicationBundle];
        picker.directoryURL=[NSURL fileURLWithPath:@"/Applications" isDirectory:YES];
        picker.canChooseDirectories=NO;
        picker.allowsMultipleSelection=NO;
        picker.resolvesAliases=NO;
        if([picker runModal]!=NSModalResponseOK)return @{@"cancelled":@YES};
        return launchIdentity(picker.URL);
    }
    if([kind isEqual:@"openLocalApp"]){
        NSString *path=request[@"path"], *stamp=request[@"stamp"];
        if(![path isKindOfClass:NSString.class]||!path.isAbsolutePath||![stamp isKindOfClass:NSString.class])
            return fail(@"应用未核对");
        NSURL *url=[NSURL fileURLWithPath:path isDirectory:YES];
        NSDictionary *live=launchIdentity(url);
        if(![live[@"stamp"] isEqual:stamp]||![live[@"path"] isEqual:path]||!practiceFocus())
            return fail(@"本机应用发生变化，请重新选择");
        NSString *receipt=request[@"receipt"];
        if(![receipt isKindOfClass:NSString.class]||receipt.length!=32)return fail(@"启动请求无效");
        [NSWorkspace.sharedWorkspace openApplicationAtURL:url configuration:[NSWorkspaceOpenConfiguration configuration]
            completionHandler:^(NSRunningApplication *app,NSError *error){
                emitEvent(@{@"type":@"applicationResult",@"receipt":receipt,@"ok":msFlag(!error && app!=nil)});
            }];
        return ok();
    }
    if([kind isEqual:@"openSite"]){
        NSString *raw=request[@"url"];
        if(![raw isKindOfClass:NSString.class]||![raw hasPrefix:@"https://"])return fail(@"网页地址无效");
        NSURL *url=[NSURL URLWithString:raw];
        if(!url.host.length||url.user||url.password||url.query||url.fragment||url.port||!practiceFocus())
            return fail(@"请核对网页地址");
        return [NSWorkspace.sharedWorkspace openURL:url]?ok():fail(@"无法请求浏览器打开");
    }
    return fail(@"不受支持的目标");
}
