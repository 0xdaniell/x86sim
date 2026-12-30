// x86Sim: the app commands on a retail Mac (core retail/guest.rs), where apps are LaunchServices' and AppKit's, not
// FrontBoard's. The rest of own.m (the app list, an app's details, addmedia, privacy) is the same on macOS.
// The job is a LaunchAgent of the user's session: only there can a program open apps and see the running ones.
#import <AppKit/AppKit.h>

static NSRunningApplication* macRunning(NSString* bid) {
	for (NSRunningApplication* a in [NSRunningApplication runningApplicationsWithBundleIdentifier:bid])
		if (!a.terminated) return a;
	return nil;
}

// /usr/bin/open: the only public way to an app's standard output, its environment and its arguments in one
static NSDictionary* macOpen(NSArray* args) {
	NSTask* t = [NSTask new];
	NSPipe* err = [NSPipe pipe];
	t.executableURL = [NSURL fileURLWithPath:@"/usr/bin/open"];
	t.arguments = args;
	t.standardError = err;
	NSError* e = nil;
	if (![t launchAndReturnError:&e]) return ownFail(@"open", e);
	NSString* said = [[NSString alloc] initWithData:[err.fileHandleForReading readDataToEndOfFile] encoding:NSUTF8StringEncoding];
	[t waitUntilExit];
	said = [said stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
	return t.terminationStatus == 0 ? @{ @"ok": @YES } : @{ @"ok": @NO, @"error": said.length ? said : @"open failed" };
}

static NSDictionary* ownTerminate(NSString* bid) {
	if (![bid isKindOfClass:NSString.class] || !bid.length) return @{ @"ok": @NO, @"error": @"no bundle id" };
	NSRunningApplication* a = macRunning(bid);
	if (!a) return @{ @"ok": @NO, @"error": @"found nothing to terminate" };
	pid_t pid = a.processIdentifier;
	[a terminate];
	// (an app that asks about a document stays: as simctl terminate, this does not take no for an answer)
	for (int ms = 0; ms < 5000; ms += 20) {
		if (kill(pid, 0) != 0 && errno == ESRCH) return @{ @"ok": @YES };
		if (ms == 1500) [a forceTerminate];
		usleep(20000);
	}
	return @{ @"ok": @NO, @"error": @"still running after 5 s" };
}

static NSDictionary* ownLaunch(NSDictionary* q) {
	NSString* bid = ownField(q, @"bundle", NSString.class);
	if (!bid.length) return @{ @"ok": @NO, @"error": @"no bundle id" };
	if ([q[@"waitForDebugger"] boolValue]) return @{ @"ok": @NO, @"error": @"launch: a retail Mac's apps do not wait for a debugger yet" };
	if ([q[@"terminate"] boolValue] && macRunning(bid)) ownTerminate(bid);
	NSMutableArray* a = [@[ @"-b", bid ] mutableCopy];
	if ([q[@"suspended"] boolValue]) [a addObject:@"-g"];
	NSDictionary* env = ownField(q, @"env", NSDictionary.class);
	for (id k in env) [a addObjectsFromArray:@[ @"--env", [NSString stringWithFormat:@"%@=%@", k, env[k]] ]];
	if (ownField(q, @"stdout", NSString.class)) [a addObjectsFromArray:@[ @"--stdout", devPath(q[@"stdout"]) ]];
	if (ownField(q, @"stderr", NSString.class)) [a addObjectsFromArray:@[ @"--stderr", devPath(q[@"stderr"]) ]];
	if (ownField(q, @"url", NSString.class)) [a addObject:q[@"url"]];
	NSArray* args = ownField(q, @"args", NSArray.class);
	if (args.count) {
		[a addObject:@"--args"];
		for (id x in args) [a addObject:[x description]];
	}
	NSDictionary* r = macOpen(a);
	if (![r[@"ok"] boolValue]) return r;
	for (int i = 0; i < 250; i++) {
		NSRunningApplication* app = macRunning(bid);
		if (app) return @{ @"ok": @YES, @"pid": @(app.processIdentifier) };
		usleep(20000);
	}
	return @{ @"ok": @NO, @"error": @"opened, but it did not start in 5 s" };
}

static NSDictionary* ownOpenURL(NSString* u) {
	return [u isKindOfClass:NSString.class] && [NSURL URLWithString:u] ? macOpen(@[ u ]) : @{ @"ok": @NO, @"error": @"not a URL" };
}

static NSDictionary* ownCanOpen(NSString* bid, double wait) {
	for (;;) {
		if ([NSWorkspace.sharedWorkspace URLForApplicationWithBundleIdentifier:bid]) return @{ @"ok": @YES };
		if ((wait -= 0.1) <= 0) return @{ @"ok": @NO, @"error": @"LaunchServices does not know it" };
		usleep(100000);
	}
}

static void macSay(NSString* what, NSString* arg, NSDictionary* r) {
	fprintf(logf_, "%s %s: %s\n", what.UTF8String, arg.UTF8String, [r[@"ok"] boolValue] ? "ok" : [@"error " stringByAppendingString:[r[@"error"] description] ?: @"?"].UTF8String);
	fflush(logf_);
}

// An app's place is /Applications, as if it had been dragged there: copied, then made known to LaunchServices
static void ownInstall(NSString* path) {
	NSString* to = [@"/Applications" stringByAppendingPathComponent:path.lastPathComponent];
	NSFileManager* fm = NSFileManager.defaultManager;
	NSString* bid = [NSBundle bundleWithPath:path].bundleIdentifier;
	if (bid && macRunning(bid)) ownTerminate(bid);
	NSError* e = nil;
	if ([fm fileExistsAtPath:to] && ![fm removeItemAtPath:to error:&e]) return macSay(@"install", path, ownFail(@"replacing it", e));
	if (![fm copyItemAtPath:path toPath:to error:&e]) return macSay(@"install", path, ownFail(@"copying it", e));
	OSStatus s = LSRegisterURL((__bridge CFURLRef)[NSURL fileURLWithPath:to], true);
	macSay(@"install", path, s ? @{ @"ok": @NO, @"error": [NSString stringWithFormat:@"LSRegisterURL: %d", (int)s] } : @{ @"ok": @YES });
}

static void ownUninstall(NSString* bid) {
	NSURL* at = [NSWorkspace.sharedWorkspace URLForApplicationWithBundleIdentifier:bid];
	if (![at.path hasPrefix:@"/Applications/"]) return macSay(@"uninstall", bid, @{ @"ok": @NO, @"error": @"not an app in /Applications" });
	if (macRunning(bid)) ownTerminate(bid);
	extern OSStatus _LSUnregisterURL(CFURLRef); // (what lsregister -u calls; a removed app stays in the list otherwise)
	_LSUnregisterURL((__bridge CFURLRef)at);
	NSError* e = nil;
	BOOL ok = [NSFileManager.defaultManager removeItemAtURL:at error:&e];
	macSay(@"uninstall", bid, ok ? @{ @"ok": @YES } : ownFail(@"removing it", e));
}

static NSDictionary* ownPush(NSString* bid, NSDictionary* payload) {
	return @{ @"ok": @NO, @"error": @"push: not on a retail Mac yet" };
}
