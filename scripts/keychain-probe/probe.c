// Keychain ACL probe for headless verification (see scripts/keychain-acl-verify.sh).
// Subcommands: create <service> <account> <secret>
//              read   <service> <account>
//              inspect <service> <account>   (ACL listing only; never prompts)
//              delete <service> <account>
// Every invocation prints "build-stamp: <stamp>" first, so builds with
// different stamps are byte-distinct. Dummy secrets only; never use with
// real credentials or the real app's service name.
#include <Security/Security.h>
#include <CoreFoundation/CoreFoundation.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>

#ifndef BUILD_STAMP
#define BUILD_STAMP "dev"
#endif
static const char kBuildStamp[] = BUILD_STAMP;
// Keep the stamp referenced so it survives into the binary even if unused.
__attribute__((used)) static const char *const kBuildStampPtr = kBuildStamp;

static void printStamp(void) { printf("build-stamp: %s\n", BUILD_STAMP); fflush(stdout); }

static void printStatus(const char *what, OSStatus st) {
    CFStringRef msg = SecCopyErrorMessageString(st, NULL);
    char buf[256] = "";
    if (msg) { CFStringGetCString(msg, buf, sizeof buf, kCFStringEncodingUTF8); CFRelease(msg); }
    fprintf(stderr, "%s failed: OSStatus=%d %s\n", what, (int)st, buf);
}

static void printPrintableData(const char *label, CFDataRef d) {
    CFIndex len = CFDataGetLength(d);
    const unsigned char *bytes = CFDataGetBytePtr(d);
    CFIndex n = len;
    while (n > 0 && (bytes[n-1] == 0)) n--;
    int printable = n > 0;
    for (CFIndex i = 0; i < n; i++) if (bytes[i] < 0x20 || bytes[i] > 0x7e) printable = 0;
    if (!printable) return;
    printf("%s %.*s\n", label, (int)n, (const char *)bytes);
}

static void printHexData(const char *label, CFDataRef d) {
    CFIndex len = CFDataGetLength(d);
    const unsigned char *p = CFDataGetBytePtr(d);
    printf("%s len=%ld hex=", label, (long)len);
    CFIndex n = len < 32 ? len : 32;
    for (CFIndex i = 0; i < n; i++) printf("%02X", p[i]);
    if (len > n) printf("...");
    printf("\n");
}

// Extract and print the designated requirement / CDHash of a SecCode entry.
static void inspectSecCode(SecCodeRef code, int ai, int ei) {
    SecRequirementRef req = NULL;
    OSStatus st = SecCodeCopyDesignatedRequirement((SecStaticCodeRef)code, kSecCSDefaultFlags, &req);
    if (st == errSecSuccess && req) {
        CFStringRef s = NULL;
        if (SecRequirementCopyString(req, kSecCSDefaultFlags, &s) == errSecSuccess && s) {
            char buf[4096] = "";
            CFStringGetCString(s, buf, sizeof buf, kCFStringEncodingUTF8);
            printf("ACL_APP[%d][%d] KIND=designated-requirement VALUE=%s\n", ai, ei, buf);
            CFRelease(s);
        }
        CFRelease(req);
    } else {
        printf("ACL_APP[%d][%d] KIND=sec-code-designated-requirement unavailable status=%d\n", ai, ei, (int)st);
    }
    CFDictionaryRef info = NULL;
    if (SecCodeCopySigningInformation((SecStaticCodeRef)code, kSecCSDefaultFlags, &info) == errSecSuccess && info) {
        CFStringRef ident = CFDictionaryGetValue(info, kSecCodeInfoIdentifier);
        if (ident && CFGetTypeID(ident) == CFStringGetTypeID()) {
            char buf[1024] = "";
            CFStringGetCString(ident, buf, sizeof buf, kCFStringEncodingUTF8);
            printf("ACL_APP[%d][%d] KIND=identifier VALUE=%s\n", ai, ei, buf);
        }
        CFArrayRef hashes = CFDictionaryGetValue(info, kSecCodeInfoCdHashes);
        if (hashes && CFGetTypeID(hashes) == CFArrayGetTypeID()) {
            for (CFIndex h = 0; h < CFArrayGetCount(hashes); h++) {
                CFTypeRef hv = CFArrayGetValueAtIndex(hashes, h);
                char label[64]; snprintf(label, sizeof label, "ACL_APP[%d][%d] KIND=cdhash VALUE=", ai, ei);
                if (hv && CFGetTypeID(hv) == CFDataGetTypeID()) printHexData(label, (CFDataRef)hv);
            }
        }
        CFRelease(info);
    }
}

static int cmdCreate(const char *service, const char *account, const char *secret) {
    CFStringRef svc = CFStringCreateWithCString(NULL, service, kCFStringEncodingUTF8);
    CFStringRef acct = CFStringCreateWithCString(NULL, account, kCFStringEncodingUTF8);
    CFDataRef data = CFDataCreate(NULL, (const UInt8 *)secret, (CFIndex)strlen(secret));
    const void *keys[] = {kSecClass, kSecAttrService, kSecAttrAccount, kSecValueData, kSecAttrAccessible};
    const void *vals[] = {kSecClassGenericPassword, svc, acct, data, kSecAttrAccessibleWhenUnlocked};
    CFDictionaryRef q = CFDictionaryCreate(NULL, keys, vals, 5, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    OSStatus st = SecItemAdd(q, NULL);
    CFRelease(q); CFRelease(svc); CFRelease(acct); CFRelease(data);
    if (st != errSecSuccess) { printStatus("SecItemAdd(create)", st); return 1; }
    printf("created service=%s account=%s\n", service, account);
    return 0;
}

static CFDictionaryRef baseQuery(const char *service, const char *account) {
    CFStringRef svc = CFStringCreateWithCString(NULL, service, kCFStringEncodingUTF8);
    CFStringRef acct = CFStringCreateWithCString(NULL, account, kCFStringEncodingUTF8);
    const void *keys[] = {kSecClass, kSecAttrService, kSecAttrAccount};
    const void *vals[] = {kSecClassGenericPassword, svc, acct};
    CFDictionaryRef q = CFDictionaryCreate(NULL, keys, vals, 3, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    CFRelease(svc); CFRelease(acct);
    return q;
}

static int cmdRead(const char *service, const char *account) {
    CFMutableDictionaryRef q = CFDictionaryCreateMutableCopy(NULL, 0, baseQuery(service, account));
    CFDictionarySetValue(q, kSecReturnData, kCFBooleanTrue);
    CFDictionarySetValue(q, kSecMatchLimit, kSecMatchLimitOne);
    CFTypeRef result = NULL;
    OSStatus st = SecItemCopyMatching(q, &result);
    CFRelease(q);
    if (st != errSecSuccess) { printStatus("SecItemCopyMatching(read)", st); return 1; }
    if (result && CFGetTypeID(result) == CFDataGetTypeID()) {
        CFIndex len = CFDataGetLength((CFDataRef)result);
        fwrite(CFDataGetBytePtr((CFDataRef)result), 1, (size_t)len, stdout);
        printf("\n");
    } else {
        printf("(non-data result)\n");
    }
    if (result) CFRelease(result);
    return 0;
}

static int cmdDelete(const char *service, const char *account) {
    CFDictionaryRef q = baseQuery(service, account);
    OSStatus st = SecItemDelete(q);
    CFRelease(q);
    if (st != errSecSuccess && st != errSecItemNotFound) { printStatus("SecItemDelete", st); return 1; }
    printf("deleted service=%s account=%s status=%d\n", service, account, (int)st);
    return 0;
}

static int cmdInspect(const char *service, const char *account) {
    CFMutableDictionaryRef q = CFDictionaryCreateMutableCopy(NULL, 0, baseQuery(service, account));
    CFDictionarySetValue(q, kSecReturnAttributes, kCFBooleanTrue);
    CFDictionarySetValue(q, kSecMatchLimit, kSecMatchLimitOne);
    CFTypeRef result = NULL;
    OSStatus st = SecItemCopyMatching(q, &result);
    CFRelease(q);
    if (st != errSecSuccess) { printStatus("SecItemCopyMatching(inspect)", st); return 1; }
    if (!result || CFGetTypeID(result) != CFDictionaryGetTypeID()) { printf("inspect: unexpected result type\n"); return 1; }
    CFDictionaryRef item = (CFDictionaryRef)result;
    {   // Diagnosis: list every returned attribute key and value type.
        const void *kbuf[64]; const void *vbuf[64];
        CFIndex nkeys = CFDictionaryGetCount(item);
        CFDictionaryGetKeysAndValues(item, kbuf, vbuf);
        printf("attributes-count: %ld\n", (long)nkeys);
        for (CFIndex i = 0; i < nkeys && i < 64; i++) {
            char kb[512] = "", vb[256] = "";
            if (kbuf[i] && CFGetTypeID(kbuf[i]) == CFStringGetTypeID())
                CFStringGetCString((CFStringRef)kbuf[i], kb, sizeof kb, kCFStringEncodingUTF8);
            if (vbuf[i]) {
                CFStringRef td = CFCopyTypeIDDescription(CFGetTypeID(vbuf[i]));
                if (td) { CFStringGetCString(td, vb, sizeof vb, kCFStringEncodingUTF8); CFRelease(td); }
            }
            printf("attr[%ld] key=%s type=%s\n", (long)i, kb, vb);
        }
    }
    SecAccessRef access = (SecAccessRef)CFDictionaryGetValue(item, kSecAttrAccess);
    int ownedAccess = 0;
    if (!access) {
        // Fallback: fetch the item reference and ask it for its access object.
        CFMutableDictionaryRef q2 = CFDictionaryCreateMutableCopy(NULL, 0, baseQuery(service, account));
        CFDictionarySetValue(q2, kSecReturnRef, kCFBooleanTrue);
        CFDictionarySetValue(q2, kSecMatchLimit, kSecMatchLimitOne);
        CFTypeRef refResult = NULL;
        OSStatus st2 = SecItemCopyMatching(q2, &refResult);
        CFRelease(q2);
        if (st2 == errSecSuccess && refResult) {
            OSStatus st3 = SecKeychainItemCopyAccess((SecKeychainItemRef)refResult, &access);
            if (st3 == errSecSuccess && access) ownedAccess = 1;
            else printStatus("SecKeychainItemCopyAccess", st3);
            CFRelease(refResult);
        } else {
            printStatus("SecItemCopyMatching(inspect-ref)", st2);
        }
    }
    if (!access) { printf("inspect: no access object obtained\n"); CFRelease(result); return 1; }
    // Include memos so each ACL entry is attributed clearly.
    CFStringRef descStr = NULL;
    // SecAccessCopyDescription is not a public API on all SDKs; use ACL descriptions below.
    (void)descStr;
    CFArrayRef acls = NULL;
    st = SecAccessCopyACLList(access, &acls);
    if (st != errSecSuccess || !acls) { printStatus("SecAccessCopyACLList", st); CFRelease(result); return 1; }
    printf("acl-count: %ld\n", (long)CFArrayGetCount(acls));
    for (CFIndex a = 0; a < CFArrayGetCount(acls); a++) {
        SecACLRef acl = (SecACLRef)CFArrayGetValueAtIndex(acls, a);
        CFArrayRef apps = NULL; CFStringRef desc = NULL; SecKeychainPromptSelector sel = 0;
        OSStatus st2 = SecACLCopyContents(acl, &apps, &desc, &sel);
        if (st2 != errSecSuccess) { printf("ACL[%ld] SecACLCopyContents failed status=%d\n", (long)a, (int)st2); continue; }
        char dbuf[8192] = "";
        if (desc) CFStringGetCString(desc, dbuf, sizeof dbuf, kCFStringEncodingUTF8);
        printf("ACL[%ld] description=%s promptSelector=%u\n", (long)a, dbuf, (unsigned)sel);
        {   // Some ACL descriptions are hex-encoded bytes; decode if so.
            size_t dlen = strlen(dbuf);
            int ishex = dlen >= 8 && (dlen % 2 == 0);
            for (size_t i = 0; ishex && i < dlen; i++) {
                char c = dbuf[i];
                if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F'))) ishex = 0;
            }
            if (ishex) {
                unsigned char *raw = malloc(dlen / 2 + 1);
                int ok = 1;
                for (size_t i = 0; i < dlen / 2; i++) {
                    char h2[3] = {dbuf[2*i], dbuf[2*i+1], 0};
                    raw[i] = (unsigned char)strtoul(h2, NULL, 16);
                    if (raw[i] < 0x09 || (raw[i] > 0x0d && raw[i] < 0x20) || raw[i] > 0x7e) ok = 0;
                }
                if (ok) { raw[dlen/2] = 0; printf("ACL[%ld] description-decoded:\n%s\nACL[%ld] description-decoded-end\n", (long)a, raw, (long)a); }
                free(raw);
            }
        }
        CFArrayRef auths = SecACLCopyAuthorizations(acl);
        if (auths) {
            printf("ACL[%ld] authorizations-count=%ld\n", (long)a, (long)CFArrayGetCount(auths));
            for (CFIndex t = 0; t < CFArrayGetCount(auths); t++) {
                CFTypeRef tagObj = CFArrayGetValueAtIndex(auths, t);
                long long v = 0; char sb[256] = ""; const char *sv = "";
                if (tagObj && CFGetTypeID(tagObj) == CFNumberGetTypeID()) {
                    CFNumberGetValue((CFNumberRef)tagObj, kCFNumberSInt64Type, &v);
                    printf("ACL[%ld] authorization[%ld]=number:%lld\n", (long)a, (long)t, v);
                } else if (tagObj && CFGetTypeID(tagObj) == CFStringGetTypeID()) {
                    CFStringGetCString((CFStringRef)tagObj, sb, sizeof sb, kCFStringEncodingUTF8);
                    sv = sb;
                    printf("ACL[%ld] authorization[%ld]=string:%s\n", (long)a, (long)t, sv);
                } else {
                    printf("ACL[%ld] authorization[%ld]=other\n", (long)a, (long)t);
                }
            }
            CFRelease(auths);
        }
        if (apps) {
            printf("ACL[%ld] app-count=%ld\n", (long)a, (long)CFArrayGetCount(apps));
            for (CFIndex e = 0; e < CFArrayGetCount(apps); e++) {
                CFTypeRef entry = CFArrayGetValueAtIndex(apps, e);
                CFStringRef typeStr = entry ? CFCopyTypeIDDescription(CFGetTypeID(entry)) : NULL;
                char tbuf[256] = "";
                if (typeStr) { CFStringGetCString(typeStr, tbuf, sizeof tbuf, kCFStringEncodingUTF8); CFRelease(typeStr); }
                printf("ACL_APP[%d][%d] type=%s\n", (int)a, (int)e, tbuf);
                if (!entry) continue;
                CFTypeID tid = CFGetTypeID(entry);
                if (tid == SecCodeGetTypeID()) {
                    inspectSecCode((SecCodeRef)entry, (int)a, (int)e);
                } else if (tid == SecRequirementGetTypeID()) {
                    CFStringRef s = NULL;
                    if (SecRequirementCopyString((SecRequirementRef)entry, kSecCSDefaultFlags, &s) == errSecSuccess && s) {
                        char buf[4096] = "";
                        CFStringGetCString(s, buf, sizeof buf, kCFStringEncodingUTF8);
                        printf("ACL_APP[%d][%d] KIND=requirement VALUE=%s\n", (int)a, (int)e, buf);
                        CFRelease(s);
                    }
                } else if (tid == SecTrustedApplicationGetTypeID()) {
                    CFDataRef d = NULL;
                    if (SecTrustedApplicationCopyData((SecTrustedApplicationRef)entry, &d) == errSecSuccess && d) {
                        char label[64]; snprintf(label, sizeof label, "ACL_APP[%d][%d] KIND=trusted-app-data VALUE=", (int)a, (int)e);
                        printHexData(label, d);
                        char label2[64]; snprintf(label2, sizeof label2, "ACL_APP[%d][%d] KIND=trusted-app-text VALUE=", (int)a, (int)e);
                        printPrintableData(label2, d);
                        CFRelease(d);
                    } else {
                        printf("ACL_APP[%d][%d] KIND=trusted-app-data unavailable\n", (int)a, (int)e);
                    }
                } else if (tid == CFStringGetTypeID()) {
                    char buf[4096] = "";
                    CFStringGetCString((CFStringRef)entry, buf, sizeof buf, kCFStringEncodingUTF8);
                    printf("ACL_APP[%d][%d] KIND=string VALUE=%s\n", (int)a, (int)e, buf);
                } else if (tid == CFDataGetTypeID()) {
                    char label[64]; snprintf(label, sizeof label, "ACL_APP[%d][%d] KIND=data VALUE=", (int)a, (int)e);
                    printHexData(label, (CFDataRef)entry);
                }
            }
            CFRelease(apps);
        }
        if (desc) CFRelease(desc);
    }
    CFRelease(acls);
    if (ownedAccess) CFRelease(access);
    CFRelease(result);
    return 0;
}

int main(int argc, char **argv) {
    printStamp();
    if (argc < 2) { fprintf(stderr, "usage: probe create|read|inspect|delete ...\n"); return 2; }
    if (strcmp(argv[1], "create") == 0 && argc == 5) return cmdCreate(argv[2], argv[3], argv[4]);
    if (strcmp(argv[1], "read") == 0 && argc == 4) return cmdRead(argv[2], argv[3]);
    if (strcmp(argv[1], "inspect") == 0 && argc == 4) return cmdInspect(argv[2], argv[3]);
    if (strcmp(argv[1], "delete") == 0 && argc == 4) return cmdDelete(argv[2], argv[3]);
    fprintf(stderr, "usage: probe create <service> <account> <secret> | read|inspect|delete <service> <account>\n");
    return 2;
}
