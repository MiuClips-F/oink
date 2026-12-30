// Oink-owned AirPods conversation-detection helper.
//
// Protocol (line-oriented JSON, matching the helper contract used by Status
// Trio so Oink's backend can parse either implementation):
//   oink-airpods-helper --self-test        -> {"protocol":1}
//   oink-airpods-helper read <device-uid>  -> {"protocol":1}
//                                              {"conversationSupported":true|false,...}
//   oink-airpods-helper ca-on|ca-off <uid>
//
// `AVOutputContext sharedSystemAudioContext` checks a private entitlement.
// The tiny companion dylib interposes only that entitlement query; this helper
// re-execs itself with DYLD_INSERT_LIBRARIES, exactly like the observed helper
// protocol, and safely checks respondsToSelector before every private call.
#import <Foundation/Foundation.h>
#import <CoreAudio/CoreAudio.h>
#import <AudioToolbox/AudioToolbox.h>
#import <objc/message.h>
#import <dlfcn.h>
#import <signal.h>
#import <unistd.h>
#import <stdio.h>
#import <string.h>
#import <mach-o/dyld.h>

static void oink_timeout(int signal_number) {
    (void)signal_number;
    _exit(6);
}

static id send_id(id object, SEL selector) {
    return ((id (*)(id, SEL))objc_msgSend)(object, selector);
}

static BOOL send_bool(id object, SEL selector) {
    return ((BOOL (*)(id, SEL))objc_msgSend)(object, selector);
}

static BOOL responds(id object, SEL selector) {
    return object != nil && ((BOOL (*)(id, SEL, SEL))objc_msgSend)(object, @selector(respondsToSelector:), selector);
}

static NSString *default_output_uid(void) {
    AudioObjectPropertyAddress address = {
        kAudioHardwarePropertyDefaultOutputDevice,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    AudioDeviceID device = kAudioObjectUnknown;
    UInt32 size = sizeof(device);
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &address, 0, NULL, &size, &device) != noErr ||
        device == kAudioObjectUnknown) {
        return nil;
    }
    address.mSelector = kAudioDevicePropertyDeviceUID;
    CFStringRef uid = NULL;
    size = sizeof(uid);
    if (AudioObjectGetPropertyData(device, &address, 0, NULL, &size, &uid) != noErr || uid == NULL) {
        return nil;
    }
    NSString *result = [(__bridge NSString *)uid copy];
    CFRelease(uid);
    return result;
}

// Resolve the AVOutputContext endpoint for a CoreAudio device UID. The
// observed helper requires the context to expose both outputDevice and
// associatedAudioDeviceID, and requires the default output UID, the context's
// associated ID, and the endpoint's deviceID to agree before returning it.
static id resolve_endpoint(id context, NSString *device_uid) {
    if (context == nil || device_uid.length == 0 || device_uid.length > 512) return nil;
    if (!responds(context, @selector(outputDevice)) || !responds(context, @selector(associatedAudioDeviceID))) return nil;
    NSString *default_uid = default_output_uid();
    if (default_uid == nil || ![default_uid isEqualToString:device_uid]) return nil;
    id output_device = send_id(context, @selector(outputDevice));
    if (output_device == nil || !responds(output_device, @selector(deviceID))) return nil;
    id associated = send_id(context, @selector(associatedAudioDeviceID));
    if (![associated isKindOfClass:[NSString class]] || ![(NSString *)associated isEqualToString:device_uid]) return nil;
    id endpoint_id = send_id(output_device, @selector(deviceID));
    if (![endpoint_id isKindOfClass:[NSString class]] || [(NSString *)endpoint_id length] == 0) return nil;
    return output_device;
}

static int reexec_with_interposer(char **argv) {
    char executable[PATH_MAX];
    uint32_t size = sizeof(executable);
    if (_NSGetExecutablePath(executable, &size) != 0) return 7;
    NSString *resolved = [[NSString stringWithUTF8String:executable] stringByResolvingSymlinksInPath];
    NSString *library = [[resolved stringByDeletingLastPathComponent] stringByAppendingPathComponent:@"liboink-airpods-context.dylib"];
    if (![[NSFileManager defaultManager] fileExistsAtPath:library]) return 7;
    setenv("DYLD_INSERT_LIBRARIES", [library fileSystemRepresentation], 1);
    setenv("OINK_AIRPODS_CONTEXT_READY", "1", 1);
    execv([resolved fileSystemRepresentation], argv);
    perror("execv");
    return 7;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc == 2 && strcmp(argv[1], "--self-test") == 0) {
            puts("{\"protocol\":1}");
            return 0;
        }
        if (argc != 3) return 2;
        NSString *action = [NSString stringWithUTF8String:argv[1]];
        NSString *device_uid = [NSString stringWithUTF8String:argv[2]];
        if (![action isKindOfClass:[NSString class]] || ![device_uid isKindOfClass:[NSString class]]) return 2;
        if (![action isEqualToString:@"read"] && ![action isEqualToString:@"ca-on"] && ![action isEqualToString:@"ca-off"]) return 2;
        if (device_uid.length == 0 || device_uid.length > 512) return 2;

        if (getenv("OINK_AIRPODS_CONTEXT_READY") == NULL) {
            return reexec_with_interposer(argv);
        }
        signal(SIGALRM, oink_timeout);
        alarm(4);

        void *avfoundation = dlopen("/System/Library/Frameworks/AVFoundation.framework/AVFoundation", RTLD_LAZY);
        if (avfoundation == NULL) return 3;
        Class context_class = NSClassFromString(@"AVOutputContext");
        if (context_class == Nil) return 3;
        SEL shared_selector = NSSelectorFromString(@"sharedSystemAudioContext");
        if (!responds((id)context_class, shared_selector)) return 3;
        id context = send_id((id)context_class, shared_selector);
        id endpoint = resolve_endpoint(context, device_uid);
        if (endpoint == nil) return 4;
        id endpoint_id = send_id(endpoint, @selector(deviceID));
        if (![endpoint_id isKindOfClass:[NSString class]] || [(NSString *)endpoint_id length] == 0) return 4;

        puts("{\"protocol\":1}");
        SEL supports_selector = NSSelectorFromString(@"supportsConversationDetection");
        SEL read_selector = NSSelectorFromString(@"isConversationDetectionEnabled");
        SEL write_selector = NSSelectorFromString(@"setConversationDetectionEnabled:error:");
        if (!responds(endpoint, supports_selector) || !responds(endpoint, read_selector)) {
            puts("{\"conversationSupported\":false}");
            return 0;
        }
        if (!send_bool(endpoint, supports_selector)) {
            puts("{\"conversationSupported\":false}");
            return 0;
        }
        if ([action isEqualToString:@"ca-on"] || [action isEqualToString:@"ca-off"]) {
            if (!responds(endpoint, write_selector)) return 5;
            BOOL wanted = [action isEqualToString:@"ca-on"];
            NSError *error = nil;
            BOOL changed = ((BOOL (*)(id, SEL, BOOL, NSError **))objc_msgSend)(endpoint, write_selector, wanted, &error);
            if (!changed) {
                fprintf(stderr, "conversation detection change failed: %s\n", error ? [[error localizedDescription] UTF8String] : "unknown error");
                return 5;
            }
        }
        BOOL enabled = send_bool(endpoint, read_selector);
        printf("{\"conversationSupported\":true,\"conversation\":%s}\n", enabled ? "true" : "false");
        return 0;
    }
}
