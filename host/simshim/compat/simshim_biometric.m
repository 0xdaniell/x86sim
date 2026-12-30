// x86Sim: Face ID / Touch ID in the third-party apps of a retail device (x86sim biometric enroll|unenroll|match|nomatch).
//
// A real iOS asks biometrickitd and the Secure Enclave, and there is none under ikernel. Apple's simulator runs the real
// LocalAuthentication on a simulated sensor, driven by darwin notifications: com.apple.BiometricKit.enrollmentChanged
// (its state: 1 enrolled) and com.apple.BiometricKit_Sim.<pearl|fingerTouch>.<match|nomatch>. This takes the same ones
// (core retail/panel.rs has host/openurl post them) at LAContext, the public interface:
//   - canEvaluatePolicy: and biometryType: the device's own kind; not enrolled is LAErrorBiometryNotEnrolled;
//   - evaluatePolicy:localizedReason:reply: shows a prompt drawn here, in the app, and answers at a match, after the third
//     miss, at Cancel or the fallback button, or when the context is invalidated.
// "With passcode" policies are these too while a face or finger is enrolled, else Apple's (a device here has no passcode).
// Not covered (docs/WORKAROUNDS.md): keychain items behind biometry, evaluateAccessControl:, the first use's permission.
#import <Foundation/Foundation.h>
#import <LocalAuthentication/LocalAuthentication.h>
#import <UIKit/UIKit.h>
#import <objc/message.h>
#import <objc/runtime.h>
#include <dlfcn.h>
#include <mach-o/dyld.h>
#include <notify.h>
#include "simshim_log.h"

static BOOL (*real_can)(LAContext*, SEL, LAPolicy, NSError**);
static void (*real_evaluate)(LAContext*, SEL, LAPolicy, NSString*, void (^)(BOOL, NSError*));
static void (*real_invalidate)(LAContext*, SEL);

static NSError* bio_error(LAError code, NSString* text)
{
	return [NSError errorWithDomain:@"com.apple.LocalAuthentication" code:code userInfo:@{ NSLocalizedDescriptionKey: text }];
}

// The device's own sensor, as LocalAuthentication reads it of MobileGestalt; the firmware's answer may be none here, where
// there is no sensor. An iPhone that has no answer has Face ID, an iPad Touch ID unless it is said to have Face ID's camera.
static LABiometryType bio_type(void)
{
	Class g = objc_getClass("LACMobileGestalt");
	SEL s = sel_registerName("builtinBiometryType");
	long t = [g respondsToSelector:s] ? ((long (*)(id, SEL)) objc_msgSend)(g, s) : 0;
	if (t == LABiometryTypeTouchID || t == LABiometryTypeFaceID)
		return t;
	bool (*answer)(CFStringRef) = dlsym(RTLD_DEFAULT, "MGGetBoolAnswer");
	BOOL phone = UIDevice.currentDevice.userInterfaceIdiom == UIUserInterfaceIdiomPhone;
	return phone || (answer && answer(CFSTR("PearlIDCapability"))) ? LABiometryTypeFaceID : LABiometryTypeTouchID;
}

static BOOL bio_enrolled(void)
{
	static int token = -1;
	static dispatch_once_t once;
	dispatch_once(&once, ^{ notify_register_check("com.apple.BiometricKit.enrollmentChanged", &token); });
	uint64_t on = 0;
	return notify_get_state(token, &on) == NOTIFY_STATUS_OK && on;
}

static BOOL bio_ours(LAPolicy p)
{
	return p == LAPolicyDeviceOwnerAuthenticationWithBiometrics || (p == LAPolicyDeviceOwnerAuthentication && bio_enrolled());
}

// ---- one evaluation: the prompt, the sensor's notifications, the answer
@interface X86SimBiometricPrompt : NSObject
@end

@implementation X86SimBiometricPrompt {
	void (^_reply)(BOOL, NSError*);
	NSString *_reason, *_fallback, *_cancel;
	UIWindow* _window;
	int _tokens[2], _misses;
	BOOL _face;
	id _self;   // until answered: an app may let go of its context right after it asked
}

- (instancetype)initWithContext:(LAContext*)c reason:(NSString*)reason policy:(LAPolicy)p reply:(void (^)(BOOL, NSError*))reply
{
	if (!(self = [super init]))
		return nil;
	_reply = [reply copy];
	_reason = [reason copy];
	_fallback = [c.localizedFallbackTitle copy] ?: (p == LAPolicyDeviceOwnerAuthentication ? @"Enter Passcode" : @"Enter Password");
	_cancel = [c.localizedCancelTitle copy] ?: @"Cancel";
	_face = bio_type() == LABiometryTypeFaceID;
	_self = self;
	return self;
}

- (void)begin
{
	NSString* kind = _face ? @"pearl" : @"fingerTouch";
	__weak X86SimBiometricPrompt* me = self;
	NSArray* names = @[ @"match", @"nomatch" ];
	for (int i = 0; i < 2; i++)
		notify_register_dispatch([NSString stringWithFormat:@"com.apple.BiometricKit_Sim.%@.%@", kind, names[i]].UTF8String, &_tokens[i],
			dispatch_get_main_queue(), ^(int t) { i == 0 ? [me finish:YES error:nil] : [me missed]; });
	UIWindowScene* scene = nil;
	for (UIScene* s in UIApplication.sharedApplication.connectedScenes)
		if ([s isKindOfClass:UIWindowScene.class] && (!scene || s.activationState == UISceneActivationStateForegroundActive))
			scene = (UIWindowScene*) s;
	if (!scene) {
		[self finish:NO error:bio_error(LAErrorNotInteractive, @"User interaction is required.")];
		return;
	}
	_window = [[UIWindow alloc] initWithWindowScene:scene];
	_window.windowLevel = UIWindowLevelAlert + 1;
	_window.rootViewController = [UIViewController new];
	_window.accessibilityIdentifier = @"x86sim.biometric";
	_window.hidden = NO;
	[self show];
}

- (void)show
{
	if (!_face) {
		[self alert:@"Touch ID" retry:NO];
		return;
	}
	UIView* root = _window.rootViewController.view;
	UIVisualEffectView* card = [[UIVisualEffectView alloc] initWithEffect:[UIBlurEffect effectWithStyle:UIBlurEffectStyleSystemMaterial]];
	card.frame = CGRectMake(0, 0, 156, 156);
	card.center = CGPointMake(CGRectGetMidX(root.bounds), CGRectGetMidY(root.bounds));
	card.autoresizingMask = UIViewAutoresizingFlexibleTopMargin | UIViewAutoresizingFlexibleBottomMargin | UIViewAutoresizingFlexibleLeftMargin | UIViewAutoresizingFlexibleRightMargin;
	card.layer.cornerRadius = 32;
	card.clipsToBounds = YES;
	UIImageView* glyph = [[UIImageView alloc] initWithImage:[UIImage systemImageNamed:@"faceid"]];
	glyph.contentMode = UIViewContentModeScaleAspectFit;
	glyph.frame = CGRectMake(45, 28, 66, 66);
	UILabel* name = [[UILabel alloc] initWithFrame:CGRectMake(0, 108, 156, 26)];
	name.text = @"Face ID";
	name.textAlignment = NSTextAlignmentCenter;
	name.font = [UIFont systemFontOfSize:20 weight:UIFontWeightSemibold];
	name.accessibilityIdentifier = @"x86sim.biometric";
	[card.contentView addSubview:glyph];
	[card.contentView addSubview:name];
	[root addSubview:card];
}

- (void)alert:(NSString*)title retry:(BOOL)retry
{
	UIAlertController* a = [UIAlertController alertControllerWithTitle:title message:_reason preferredStyle:UIAlertControllerStyleAlert];
	if (retry && _face)
		[a addAction:[UIAlertAction actionWithTitle:@"Try Face ID Again" style:UIAlertActionStyleDefault handler:^(UIAlertAction* x) { [self show]; }]];
	if (retry && _fallback.length)
		[a addAction:[UIAlertAction actionWithTitle:_fallback style:UIAlertActionStyleDefault handler:^(UIAlertAction* x) {
			[self finish:NO error:bio_error(LAErrorUserFallback, @"Fallback authentication mechanism selected.")];
		}]];
	UIAlertAction* cancel = [UIAlertAction actionWithTitle:_cancel style:UIAlertActionStyleCancel handler:^(UIAlertAction* x) {
		[self finish:NO error:bio_error(LAErrorUserCancel, @"Authentication canceled.")];
	}];
	cancel.accessibilityIdentifier = @"x86sim.biometric";   // (the alert's own view is no element of the screen)
	[a addAction:cancel];
	[_window.rootViewController presentViewController:a animated:YES completion:nil];
}

- (void)missed
{
	if (++_misses >= 3) {
		[self finish:NO error:bio_error(LAErrorAuthenticationFailed, @"Application retry limit exceeded.")];
		return;
	}
	for (UIView* v in _window.rootViewController.view.subviews)
		[v removeFromSuperview];
	UIViewController* up = _window.rootViewController.presentedViewController;
	void (^again)(void) = ^{ [self alert:self->_face ? @"Face Not Recognized" : @"Try Again" retry:YES]; };
	up ? [up dismissViewControllerAnimated:NO completion:again] : again();
}

// (main queue; once)
- (void)finish:(BOOL)ok error:(NSError*)e
{
	void (^reply)(BOOL, NSError*) = _reply;
	if (!reply)
		return;
	_reply = nil;
	for (int i = 0; i < 2; i++)
		notify_cancel(_tokens[i]);
	_window.hidden = YES;
	_window = nil;
	dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{ reply(ok, e); });
	_self = nil;
}
@end

// ---- LAContext
static char bio_prompt_key;

static BOOL bio_can(LAContext* self, SEL sel, LAPolicy p, NSError** e)
{
	if (!bio_ours(p))
		return real_can(self, sel, p, e);
	BOOL ok = bio_enrolled();
	if (e)
		*e = ok ? nil : bio_error(LAErrorBiometryNotEnrolled, @"No identities are enrolled.");
	return ok;
}

static LABiometryType bio_kind(LAContext* self, SEL sel) { return bio_type(); }

static void bio_evaluate(LAContext* self, SEL sel, LAPolicy p, NSString* reason, void (^reply)(BOOL, NSError*))
{
	if (!bio_ours(p)) {
		real_evaluate(self, sel, p, reason, reply);
		return;
	}
	if (!reason.length)
		[NSException raise:NSInvalidArgumentException format:@"Non-empty localizedReason must be provided."];
	NSError* e = nil;
	if (!bio_can(self, sel, p, &e) || self.interactionNotAllowed) {
		e = e ?: bio_error(LAErrorNotInteractive, @"User interaction is required.");
		dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{ reply(NO, e); });
		return;
	}
	X86SimBiometricPrompt* b = [[X86SimBiometricPrompt alloc] initWithContext:self reason:reason policy:p reply:reply];
	objc_setAssociatedObject(self, &bio_prompt_key, b, OBJC_ASSOCIATION_RETAIN);
	dispatch_async(dispatch_get_main_queue(), ^{ [b begin]; });
}

static void bio_invalidate(LAContext* self, SEL sel)
{
	X86SimBiometricPrompt* b = objc_getAssociatedObject(self, &bio_prompt_key);
	if (b)
		dispatch_async(dispatch_get_main_queue(), ^{ [b finish:NO error:bio_error(LAErrorAppCancel, @"Canceled by application.")]; });
	real_invalidate(self, sel);
}

static void bio_added(const struct mach_header* mh, intptr_t slide)
{
	static BOOL done;
	Class c = done ? nil : objc_getClass("LAContext");
	if (!c)
		return;
	done = YES;
	Method can = class_getInstanceMethod(c, @selector(canEvaluatePolicy:error:)), kind = class_getInstanceMethod(c, @selector(biometryType)),
		evaluate = class_getInstanceMethod(c, @selector(evaluatePolicy:localizedReason:reply:)), inval = class_getInstanceMethod(c, @selector(invalidate));
	if (!can || !kind || !evaluate || !inval) {
		shim_logf("simshim: biometric: LAContext is not the one known here\n");
		return;
	}
	real_can = (void*) method_setImplementation(can, (IMP) bio_can);
	real_evaluate = (void*) method_setImplementation(evaluate, (IMP) bio_evaluate);
	real_invalidate = (void*) method_setImplementation(inval, (IMP) bio_invalidate);
	method_setImplementation(kind, (IMP) bio_kind);
}

__attribute__((constructor)) static void bio_init(void)
{
	if (shim_app_exe())
		_dyld_register_func_for_add_image(bio_added);
}
