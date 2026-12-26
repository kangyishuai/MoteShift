// A new peer must never replace a record created since the last read.
// Other saved services still use their ordinary update-or-create path.
static OSStatus writeStoredItem(NSString *action, OSStatus (^update)(void), OSStatus (^add)(void)) {
    if([action isEqual:@"vaultAdd"])return add();
    if(![action isEqual:@"vaultSet"])return errSecParam;
    OSStatus status=update();
    return status==errSecItemNotFound?add():status;
}
static BOOL credentialWriteTest(void) {
    __block unsigned updates=0,adds=0;
    OSStatus (^update)(void)=^OSStatus{updates++;return errSecItemNotFound;};
    OSStatus (^add)(void)=^OSStatus{adds++;return errSecDuplicateItem;};
    if(writeStoredItem(@"vaultAdd",update,add)!=errSecDuplicateItem||updates||adds!=1)return NO;
    if(writeStoredItem(@"other",update,add)!=errSecParam||updates||adds!=1)return NO;
    if(writeStoredItem(@"vaultSet",update,add)!=errSecDuplicateItem||updates!=1||adds!=2)return NO;
    OSStatus (^accepted)(void)=^OSStatus{updates++;return errSecSuccess;};
    return writeStoredItem(@"vaultSet",accepted,add)==errSecSuccess&&updates==2&&adds==2;
}

// Resolve only scoped opaque IDs supplied by the Rust service registry.
static NSDictionary *credential(NSDictionary *message) {
    NSString *slot=message[@"slot"], *action=message[@"type"];
    if(![slot isKindOfClass:NSString.class] || slot.length!=64 ||
       [slot rangeOfCharacterFromSet:[[NSCharacterSet characterSetWithCharactersInString:@"0123456789abcdef"]
           invertedSet]].location!=NSNotFound)return fail(@"无效凭据引用");
    NSMutableDictionary *query=[@{(__bridge id)kSecClass:(__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService:@"io.github.kangyishuai.MoteShift.service",
        (__bridge id)kSecAttrAccount:slot,(__bridge id)kSecAttrSynchronizable:@NO} mutableCopy];
    if([action isEqual:@"vaultGet"]){
        query[(__bridge id)kSecReturnData]=@YES;
        query[(__bridge id)kSecMatchLimit]=(__bridge id)kSecMatchLimitOne;
        CFTypeRef result=NULL;
        OSStatus status=SecItemCopyMatching((__bridge CFDictionaryRef)query,&result);
        if(status==errSecItemNotFound)return @{@"missing":@YES};
        if(status!=errSecSuccess)return fail(@"凭据存储不可用");
        NSData *data=CFBridgingRelease(result);
        NSString *value=[[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
        return value?@{@"value":value}:fail(@"凭据不可读");
    }
    if([action isEqual:@"vaultForget"]){
        OSStatus status=SecItemDelete((__bridge CFDictionaryRef)query);
        return status==errSecSuccess || status==errSecItemNotFound ? ok() : fail(@"未能清除凭据");
    }
    if(![action isEqual:@"vaultSet"]&&![action isEqual:@"vaultAdd"])return fail(@"未知凭据操作");
    NSString *value=message[@"value"];
    if(![value isKindOfClass:NSString.class] || !value.length || value.length>4096)return fail(@"凭据长度无效");
    NSData *data=[value dataUsingEncoding:NSUTF8StringEncoding];
    NSDictionary *attributes=@{(__bridge id)kSecValueData:data};
    OSStatus status=writeStoredItem(action,^OSStatus{
        return SecItemUpdate((__bridge CFDictionaryRef)query,(__bridge CFDictionaryRef)attributes);
    },^OSStatus{
        [query addEntriesFromDictionary:attributes];
        query[(__bridge id)kSecAttrAccessible]=(__bridge id)kSecAttrAccessibleWhenUnlockedThisDeviceOnly;
        return SecItemAdd((__bridge CFDictionaryRef)query,NULL);
    });
    return status==errSecSuccess?ok():fail(@"未能写入本机凭据存储");
}
