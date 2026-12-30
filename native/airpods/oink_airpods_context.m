// Oink-owned entitlement interposer for AVOutputContext's system-wide audio
// context. This is an independent, minimal implementation: it only answers
// YES to com.apple.avfoundation.allow-system-wide-context and forwards every
// other entitlement query to the original Security function.
#import <CoreFoundation/CoreFoundation.h>
#import <Security/Security.h>

static CFTypeRef oink_SecTaskCopyValueForEntitlement(SecTaskRef task, CFStringRef entitlement, CFErrorRef *error) {
    if (entitlement != NULL &&
        CFStringCompare(entitlement, CFSTR("com.apple.avfoundation.allow-system-wide-context"), 0) == kCFCompareEqualTo) {
        return CFRetain(kCFBooleanTrue);
    }
    return SecTaskCopyValueForEntitlement(task, entitlement, error);
}

__attribute__((used)) static struct {
    const void *replacement;
    const void *replacee;
} oink_airpods_interposers[] __attribute__((section("__DATA,__interpose"))) = {
    { (const void *)&oink_SecTaskCopyValueForEntitlement, (const void *)&SecTaskCopyValueForEntitlement },
};
