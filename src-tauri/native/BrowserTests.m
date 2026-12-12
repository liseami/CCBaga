// [INPUT]: 虚构默认关联ID、argv 与本测试进程的显式资料参数。
// [OUTPUT]: 默认关联直接读注册ID、缺失值不解析应用包；精确资料归属及窗口 PID 筛选回归。
// [POS]: 独立原生测试，不查询真实默认应用、不启动/关闭浏览器或修改默认关联。
// [PROTOCOL]: 变更时更新此头部，然后检查 CLAUDE.md
#import <CoreServices/CoreServices.h>
static int defaultIdentifierReads = 0;
static CFStringRef copyFixtureDefaultIdentifier(CFStringRef scheme) {
    defaultIdentifierReads++;
    if (CFEqual(scheme, CFSTR("http"))) return CFStringCreateCopy(NULL, CFSTR("fixture.http.uninstalled"));
    if (CFEqual(scheme, CFSTR("https"))) return CFStringCreateCopy(NULL, CFSTR("fixture.https.uninstalled"));
    return NULL;
}
// Replace only the read API in this test translation unit; never access installed apps.
#define LSCopyDefaultHandlerForURLScheme copyFixtureDefaultIdentifier
#import "Browser.m"
#undef LSCopyDefaultHandlerForURLScheme
#include <assert.h>
int main(int argc, char **argv) {
    @autoreleasepool {
        assert([handlerFor(@"http") isEqualToString:@"fixture.http.uninstalled"]);
        assert([handlerFor(@"https") isEqualToString:@"fixture.https.uninstalled"]);
        assert([handlerFor(@"fixture-unregistered") isEqualToString:@""]);
        assert(defaultIdentifierReads == 3);
        NSString *profile = @"/test/独立 环境";
        assert(profileArgumentsMatch(@[@"Chromium", @"--user-data-dir=/test/独立 环境", @"about:blank"], profile));
        assert(profileArgumentsMatch(@[@"Chromium", @"--user-data-dir", profile], profile));
        assert(!profileArgumentsMatch(@[@"Chromium", @"--user-data-dir=/test/独立 环境-other"], profile));
        assert(!profileArgumentsMatch(@[@"Chromium", @"--user-data-dir=/other", @"--user-data-dir=/test/独立 环境"], profile));
        assert(!profileArgumentsMatch(@[@"Chromium", @"--", @"--user-data-dir=/test/独立 环境"], profile));
        assert(!profileArgumentsMatch(@[@"Chromium", @"--user-data-dir"], profile));
        assert(!profileArgumentsMatch(@[@"Chromium", @"https://example.org/?--user-data-dir=/test/独立 环境"], profile));
        NSArray<NSString *> *actual = profileArguments(getpid());
        assert(actual != nil);
        assert(profileArgumentsMatch(actual, profile));
        NSDictionary *bounds = CFBridgingRelease(CGRectCreateDictionaryRepresentation(CGRectMake(0, 0, 900, 700)));
        NSArray *windows = @[@{(__bridge NSString *)kCGWindowOwnerPID:@12,
                               (__bridge NSString *)kCGWindowLayer:@0,
                               (__bridge NSString *)kCGWindowIsOnscreen:@YES,
                               (__bridge NSString *)kCGWindowAlpha:@1,
                               (__bridge NSString *)kCGWindowBounds:bounds}];
        assert(profileWindowPresent(windows, 12));
        assert(!profileWindowPresent(windows, 13));
        assert(!profileWindowPresent(@[@{(__bridge NSString *)kCGWindowOwnerPID:@12,
                                         (__bridge NSString *)kCGWindowLayer:@0}], 12));
        NSMutableDictionary *helper = [windows[0] mutableCopy];
        [helper removeObjectForKey:(__bridge NSString *)kCGWindowIsOnscreen];
        assert(!profileWindowPresent(@[helper], 12));
        helper[(__bridge NSString *)kCGWindowIsOnscreen] = @YES;
        helper[(__bridge NSString *)kCGWindowAlpha] = @0;
        assert(!profileWindowPresent(@[helper], 12));
        helper[(__bridge NSString *)kCGWindowAlpha] = @1;
        helper[(__bridge NSString *)kCGWindowBounds] = CFBridgingRelease(CGRectCreateDictionaryRepresentation(CGRectMake(0, 0, 1920, 30)));
        assert(!profileWindowPresent(@[helper], 12));
        assert(browserProcessCandidate(@"/Applications/Brave Browser.app/Contents/Frameworks/Brave Browser Helper (Renderer)"));
        assert(!browserProcessCandidate(@"/usr/bin/sleep"));
        assert(profileArgumentsMatch(@[@"Chromium Helper", @"--type=renderer", @"--user-data-dir=/test/独立 环境"], profile));
        puts("Browser profile/default-ID/window/activity selection: 22 assertions passed");
    }
    return 0;
}
