// Oink-owned bridge to macOS PowerUI's "Charge to Full Now" request.
//
// The framework and class are loaded at runtime; the binary links only public
// Foundation and Objective-C runtime.  The helper exposes a closed verb set so
// the Tauri backend never passes arbitrary selectors or arguments.

#import <Foundation/Foundation.h>
#import <objc/message.h>
#import <objc/runtime.h>
#import <dlfcn.h>
#import <stdio.h>

static const char *kFramework =
    "/System/Library/PrivateFrameworks/PowerUI.framework/PowerUI";

static void print_json(NSDictionary *object) {
    NSData *data = [NSJSONSerialization dataWithJSONObject:object options:0 error:nil];
    if (data) {
        fwrite(data.bytes, 1, data.length, stdout);
        fputc('\n', stdout);
    }
}

static id make_client(void) {
    void *handle = dlopen(kFramework, RTLD_NOW | RTLD_LOCAL);
    if (!handle) {
        return nil;
    }
    Class cls = NSClassFromString(@"PowerUISmartChargeClient");
    if (!cls) {
        return nil;
    }
    id client = ((id (*)(id, SEL))objc_msgSend)((id)cls, sel_registerName("alloc"));
    if (!client) {
        return nil;
    }
    return ((id (*)(id, SEL, id))objc_msgSend)(
        client, sel_registerName("initWithClientName:"), @"Oink");
}

static int self_test(void) {
    @autoreleasepool {
        void *handle = dlopen(kFramework, RTLD_NOW | RTLD_LOCAL);
        Class cls = handle ? NSClassFromString(@"PowerUISmartChargeClient") : Nil;
        if (!cls) {
            print_json(@{@"ok": @NO, @"error": @"PowerUI is unavailable"});
            return 2;
        }
        id client = make_client();
        if (!client) {
            print_json(@{@"ok": @NO, @"error": @"PowerUI client is unavailable"});
            return 3;
        }
        BOOL supported = ((BOOL (*)(id, SEL))objc_msgSend)(
            client, sel_registerName("isMCLSupported"));
        BOOL responds = ((BOOL (*)(id, SEL, SEL))objc_msgSend)(
            client, sel_registerName("respondsToSelector:"),
            sel_registerName("temporarilyEnableCharging:"));
        print_json(@{
            @"protocol": @1,
            @"mcl_supported": @(supported),
            @"charge_to_full_supported": @(responds),
        });
        return responds ? 0 : 4;
    }
}

static int charge_to_full(void) {
    @autoreleasepool {
        id client = make_client();
        if (!client) {
            print_json(@{@"ok": @NO, @"error": @"PowerUI client is unavailable"});
            return 3;
        }
        BOOL (^responds)(const char *) = ^BOOL(const char *name) {
            return ((BOOL (*)(id, SEL, SEL))objc_msgSend)(
                client, sel_registerName("respondsToSelector:"), sel_registerName(name));
        };
        if (!responds("temporarilyEnableCharging:")) {
            print_json(@{@"ok": @NO, @"error": @"Charge to Full Now is unavailable"});
            return 4;
        }
        @try {
            NSError *error = nil;
            unsigned char limit = 0;
            BOOL haveLimit = NO;
            // A manual 80/85/90/95% charge limit is represented by MCL. First
            // lift its target to 100%, then ask PowerUI to override the paused
            // optimized-charging session so charging can actually resume.
            if (responds("getMCLLimitWithError:") &&
                responds("temporarilyOverrideMCLTargetSoC:error:")) {
                NSError *limitError = nil;
                limit = ((unsigned char (*)(id, SEL, NSError **))objc_msgSend)(
                    client, sel_registerName("getMCLLimitWithError:"), &limitError);
                haveLimit = limitError == nil;
                if (haveLimit && limit < 100) {
                    BOOL overridden = ((BOOL (*)(id, SEL, unsigned char, NSError **))objc_msgSend)(
                        client, sel_registerName("temporarilyOverrideMCLTargetSoC:error:"),
                        (unsigned char)100, &error);
                    if (!overridden || error) {
                        print_json(@{
                            @"ok": @NO,
                            @"error": error.localizedDescription ?: @"PowerUI rejected the charge limit override",
                        });
                        return 1;
                    }
                }
            }
            BOOL ok = ((BOOL (*)(id, SEL, NSError **))objc_msgSend)(
                client, sel_registerName("temporarilyEnableCharging:"), &error);
            if (ok && !error) {
                print_json(@{@"ok": @YES});
                return 0;
            }
            // PowerUI reports error 2 when the override is already active.
            // Treat a repeated click as success only when the target is 100%
            // and MCL is disabled, not when the request was actually refused.
            if (haveLimit && limit == 100 && responds("isMCLCurrentlyEnabled:")) {
                NSError *enabledError = nil;
                unsigned long long enabled =
                    ((unsigned long long (*)(id, SEL, NSError **))objc_msgSend)(
                        client, sel_registerName("isMCLCurrentlyEnabled:"), &enabledError);
                if (!enabledError && enabled == 0) {
                    print_json(@{@"ok": @YES});
                    return 0;
                }
            }
            print_json(@{
                @"ok": @NO,
                @"error": error.localizedDescription ?: @"PowerUI rejected the request",
            });
            return 1;
        } @catch (NSException *exception) {
            print_json(@{
                @"ok": @NO,
                @"error": exception.reason ?: @"PowerUI raised an exception",
            });
            return 5;
        }
    }
}

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        if (argc == 2 && strcmp(argv[1], "--self-test") == 0) {
            return self_test();
        }
        if (argc == 2 && strcmp(argv[1], "charge-to-full") == 0) {
            return charge_to_full();
        }
        print_json(@{@"ok": @NO, @"error": @"unknown oink-powerui-helper verb"});
        return 64;
    }
}
