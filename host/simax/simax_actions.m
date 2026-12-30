// x86Sim: simax's action requests for agents (agent tools round 2; host side tools/launcher/core/src/axact.rs, protocol
// docs/protocols/SIMAX.md). Kept apart from simax.m, which calls simax_actions_handle() from its request dispatch.
//
//   focus                  the first responder: oid, class, kind (textfield / securefield / searchfield / textview / web /
//                          keyinput / other), its frame on the screen, value, placeholder, and the oids of the views it
//                          is inside (the host matches a tapped element against them)
//   control, setvalue      controls: simax_controls.m
#include <TargetConditionals.h>
#if TARGET_OS_WATCH
#include <AvailabilityInternal.h>
#undef __API_UNAVAILABLE_PLATFORM_watchos
#define __API_UNAVAILABLE_PLATFORM_watchos watchos,introduced=2.0
#endif
#import <UIKit/UIKit.h>
#import <objc/runtime.h>
#import <objc/message.h>

#include "simax.h"

// ---------------------------------------------------------------------------------------------------------------------
// focus
static NSDictionary* focus_info(void) {
	UIResponder* r = simax_first_responder();
	if (!r) return @{ @"focused": @NO };
	NSMutableDictionary* d = [NSMutableDictionary dictionary];
	NSString* cls = NSStringFromClass([r class]);
	d[@"focused"] = @YES;
	d[@"oid"] = simax_hex(r);
	d[@"class"] = cls;
	BOOL input = [r conformsToProtocol:@protocol(UIKeyInput)];
	d[@"text_input"] = @(input);
	NSString* kind = @"other";
	BOOL secure = NO;
	if ([cls containsString:@"WKContentView"]) kind = @"web";
	else if (isa_(r, @"UISearchTextField")) kind = @"searchfield";
	else if (isa_(r, @"UITextField")) {
		secure = [kv(r, @"secureTextEntry") boolValue];
		kind = secure ? @"securefield" : @"textfield";
	} else if (isa_(r, @"UITextView")) kind = @"textview";
	else if (input) kind = @"keyinput";
	d[@"kind"] = kind;
	if ([r isKindOfClass:[UIView class]]) {
		UIView* v = (UIView*)r;
		if (v.window) d[@"frame"] = rect_a(UIAccessibilityConvertFrameToScreenCoordinates(v.bounds, v));
		NSMutableArray* up = [NSMutableArray array];
		for (UIView* p = v.superview; p && up.count < 40; p = p.superview) [up addObject:simax_hex(p)];
		d[@"inside"] = up;
	}
	if (![kind isEqualToString:@"web"] && ![kind isEqualToString:@"other"]) {
		NSString* t = s_(kv(r, @"text"));
		if (t) d[@"value"] = secure ? [@"" stringByPaddingToLength:t.length withString:@"•" startingAtIndex:0] : t;
		NSString* ph = [r respondsToSelector:@selector(placeholder)] ? s_(((id(*)(id, SEL))objc_msgSend)(r, @selector(placeholder))) : nil;
		if (ph) d[@"placeholder"] = ph;
		NSString* l = s_([r accessibilityLabel]);
		if (l) d[@"label"] = l;
		NSString* i = s_(kv(r, @"accessibilityIdentifier"));
		if (i) d[@"id"] = i;
	}
	return d;
}

#if TARGET_OS_IOS && !TARGET_OS_SIMULATOR
#include <notify.h>
// ---------------------------------------------------------------------------------------------------------------------
// Device > Shake (x86sim shake): the simulator's UIKit takes the darwin notification com.apple.UIKit.SimulatorShake and
// sends a shake to the key window's first responder. A real iOS's has no such way in: this does the same in the app on
// screen, with UIKit's own motion event. (Its detector in UIMotionEvent wants a real sensor's samples: a movement's end has
// to come within half a second, behind filters made for the sensor's rate.)
@interface UIApplication (X86SimShake)
- (UIEvent*)_motionEvent;
@end
@interface UIEvent (X86SimShake)
- (void)_setSubtype:(UIEventSubtype)s;
@end

static void shake(void) {
	UIApplication* app = UIApplication.sharedApplication;
	if (app.applicationState != UIApplicationStateActive || ![app respondsToSelector:@selector(_motionEvent)]) return;
	UIEvent* e = [app _motionEvent];
	if ([e respondsToSelector:@selector(_setSubtype:)]) [e _setSubtype:UIEventSubtypeMotionShake];
	UIResponder* r = simax_first_responder();
	for (UIScene* s in r ? nil : app.connectedScenes)
		if ([s isKindOfClass:UIWindowScene.class] && ((UIWindowScene*)s).keyWindow) r = ((UIWindowScene*)s).keyWindow.rootViewController ?: ((UIWindowScene*)s).keyWindow;
	[r ?: app motionBegan:UIEventSubtypeMotionShake withEvent:e];
	dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 300 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
		[r ?: app motionEnded:UIEventSubtypeMotionShake withEvent:e];
		if ([e respondsToSelector:@selector(_setSubtype:)]) [e _setSubtype:UIEventSubtypeNone];
	});
}

__attribute__((constructor)) static void shake_init(void) {
	int token;
	notify_register_dispatch("com.apple.UIKit.SimulatorShake", &token, dispatch_get_main_queue(), ^(int t) { shake(); });
}

// ---------------------------------------------------------------------------------------------------------------------
// StandBy (x86sim standby show | hide): the simulator's SpringBoard takes the state of the darwin notification below. A real
// one asks its motion coprocessor whether the phone stands still on a charger (CoreMotion's CMMagicMountManager; this phone
// says it is charging, and has no such coprocessor). This tells that manager, by its own way in for simulated reports, and
// SpringBoard does the rest: it presents StandBy when locked and in landscape.
@interface NSObject (X86SimStandBy)
- (void)feedMountStatus:(NSInteger)status apAwake:(BOOL)awake simulated:(BOOL)simulated timestamp:(NSTimeInterval)t;
@end

static id mounts;          // SpringBoard's manager
static uint64_t mounted;   // what was asked for

static void mount(void) {
	// (4: what -[CMMagicMountState isMounted] looks for; 1: not mounted)
	if (mounts) [mounts feedMountStatus:mounted ? 4 : 1 apAwake:YES simulated:YES timestamp:NSProcessInfo.processInfo.systemUptime];
}

// The side button (x86sim lock): iDroid's fwprep makes a phone that never locks (SBDontLockEver: it starts at its Home
// Screen and does not sleep while nobody touches it), and SpringBoard then ignores the button too. For the time of a press
// it may lock.
static BOOL may_lock;

static void pressed(Class button, const char* does) {
	SEL sel = sel_getUid(does);
	Method m = class_getInstanceMethod(button, sel);
	if (!m) return;
	void (*was)(id, SEL) = (void*)method_getImplementation(m);
	method_setImplementation(m, imp_implementationWithBlock(^(id self) {
		may_lock = YES;
		was(self, sel);
		dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{ may_lock = NO; });
	}));
}

__attribute__((constructor)) static void lock_init(void) {
	Class button = objc_getClass("SBSleepWakeHardwareButtonInteraction"), sb = objc_getClass("SpringBoard");
	SEL never = sel_getUid("shouldNeverLock");
	Method n = sb ? class_getInstanceMethod(sb, never) : NULL;
	if (!button || !n) return;
	BOOL (*asked)(id, SEL) = (void*)method_getImplementation(n);
	method_setImplementation(n, imp_implementationWithBlock(^BOOL(id self) { return !may_lock && asked(self, never); }));
	pressed(button, "_performSleep");
	pressed(button, "_performWake");
}

__attribute__((constructor)) static void standby_init(void) {
	Class c = objc_getClass("CMMagicMountManager");
	SEL start = sel_getUid("startMagicMountUpdatesToQueue:withHandler:");
	Method m = c ? class_getInstanceMethod(c, start) : NULL;
	if (!m || ![c instancesRespondToSelector:@selector(feedMountStatus:apAwake:simulated:timestamp:)] || ![NSBundle.mainBundle.bundleIdentifier isEqual:@"com.apple.springboard"]) return;
	void (*was)(id, SEL, id, id) = (void*)method_getImplementation(m);
	method_setImplementation(m, imp_implementationWithBlock(^(id self, id queue, id handler) {
		was(self, start, queue, handler);
		mounts = self;
		if (mounted) dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), dispatch_get_main_queue(), ^{ mount(); });
	}));
	int token;
	notify_register_dispatch("com.apple.springboard.ambient.presentation", &token, dispatch_get_main_queue(), ^(int t) {
		notify_get_state(t, &mounted);
		mount();
	});
}
#endif

BOOL simax_actions_handle(NSString* op, NSDictionary* req, void (^reply)(NSDictionary*)) {
	if ([op isEqualToString:@"focus"]) { reply(focus_info()); return YES; }
	return simax_controls_handle(op, req, reply);   // control, setvalue (simax_controls.m)
}
