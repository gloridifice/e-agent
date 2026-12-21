#import <Foundation/Foundation.h>
#import <Network/Network.h>

bool e_prefers_chinese(void) {
    return [NSLocale.preferredLanguages.firstObject hasPrefix:@"zh"];
}

typedef void (*Hint)(void *, const char *, const char *, const char *, const char *);

@interface EDiscovery : NSObject
@property(nonatomic, strong) nw_browser_t browser;
@property(nonatomic) void *context;
@end
@implementation EDiscovery
@end

static NSString *field(nw_txt_record_t txt, const char *key) {
    __block NSString *value = nil;
    if (txt) nw_txt_record_access_key(txt, key, ^bool(__unused const char *k, nw_txt_record_find_key_t kind, const uint8_t *bytes, size_t length) {
        if (kind == nw_txt_record_find_key_non_empty_value && length <= 128 && !memchr(bytes, 0, length)) {
            value = [[NSString alloc] initWithBytes:bytes length:length encoding:NSUTF8StringEncoding];
        }
        return true;
    });
    return value;
}

void *e_discover(void *context, Hint hint) {
    nw_browse_descriptor_t desc = nw_browse_descriptor_create_bonjour_service("_e-agent._udp", "local.");
    nw_browse_descriptor_set_include_txt_record(desc, true);
    EDiscovery *owner = [EDiscovery new];
    owner.context = context;
    owner.browser = nw_browser_create(desc, nil);
    __weak EDiscovery *weakOwner = owner;
    nw_browser_set_queue(owner.browser, dispatch_get_main_queue());
    nw_browser_set_browse_results_changed_handler(owner.browser, ^(nw_browse_result_t old, nw_browse_result_t next, __unused bool complete) {
        void *target = weakOwner.context;
        if (!target || (!old && !next)) return;
        nw_endpoint_t endpoint = nw_browse_result_copy_endpoint(next ?: old);
        nw_txt_record_t txt = next ? nw_browse_result_copy_txt_record_object(next) : nil;
        hint(target, nw_endpoint_get_bonjour_service_name(endpoint), field(txt, "id").UTF8String,
             field(txt, "name").UTF8String, field(txt, "addr").UTF8String);
    });
    nw_browser_start(owner.browser);
    return (__bridge_retained void *)owner;
}

void e_stop_discovery(void *handle) {
    EDiscovery *owner = (__bridge_transfer EDiscovery *)handle;
    owner.context = NULL;
    nw_browser_cancel(owner.browser);
}
