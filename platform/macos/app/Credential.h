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
    if(![action isEqual:@"vaultSet"])return fail(@"未知凭据操作");
    NSString *value=message[@"value"];
    if(![value isKindOfClass:NSString.class] || !value.length || value.length>4096)return fail(@"凭据长度无效");
    NSData *data=[value dataUsingEncoding:NSUTF8StringEncoding];
    NSDictionary *attributes=@{(__bridge id)kSecValueData:data};
    OSStatus status=SecItemUpdate((__bridge CFDictionaryRef)query,(__bridge CFDictionaryRef)attributes);
    if(status==errSecItemNotFound){
        [query addEntriesFromDictionary:attributes];
        query[(__bridge id)kSecAttrAccessible]=(__bridge id)kSecAttrAccessibleWhenUnlockedThisDeviceOnly;
        status=SecItemAdd((__bridge CFDictionaryRef)query,NULL);
    }
    return status==errSecSuccess?ok():fail(@"未能写入本机凭据存储");
}
