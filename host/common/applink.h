// x86Sim: universal links, for the two of x86Sim's own that open a URL (host/openurl/own.m, host/simbridge/apps.m).
// LaunchServices has the apps' associated domains with swcd's verdict on each (the site's apple-app-site-association,
// com.apple.SharedWebCredentials): the first app link for the URL is opened, as an https link of such a domain opens the
// installed app on Apple's simulator, whose Bridge asks LaunchServices. Reading the links takes the entitlement
// com.apple.private.canGetAppLinkInfo.
#pragma once
#import <Foundation/Foundation.h>
#include <objc/message.h>

// The bundle id of the app that opened `url` as its universal link; nil: no app has it, or the open failed (`why`), and
// the caller opens the URL as any other
static NSString* openAppLink(NSURL* url, NSError** why) {
	Class k = NSClassFromString(@"LSAppLink");
	NSString* s = url.scheme.lowercaseString;
	if (!([s isEqual:@"https"] || [s isEqual:@"http"]) || ![k respondsToSelector:sel_getUid("appLinksWithURL:limit:error:")]) return nil;
	NSArray* links = ((id(*)(id, SEL, id, NSUInteger, NSError**))objc_msgSend)(k, sel_getUid("appLinksWithURL:limit:error:"), url, 1, why);
	id link = links.firstObject;
	if (!link) return nil;
	id app = ((id(*)(id, SEL))objc_msgSend)(link, sel_getUid("targetApplicationRecord"));
	NSString* bid = app ? ((id(*)(id, SEL))objc_msgSend)(app, sel_getUid("bundleIdentifier")) : nil;
	__block BOOL opened = NO;
	__block NSError* err = nil;
	dispatch_semaphore_t done = dispatch_semaphore_create(0);
	((void(*)(id, SEL, id))objc_msgSend)(link, sel_getUid("openWithCompletionHandler:"), ^(BOOL ok, NSError* e) {
		opened = ok;
		err = e;
		dispatch_semaphore_signal(done);
	});
	// (a cold app under the JIT: as long as the callers give FrontBoard's own open)
	if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 120 * NSEC_PER_SEC)))
		return bid;  // LaunchServices is still at it: a second open would be one too many
	if (!opened && why) *why = err;
	return opened ? bid : nil;
}
