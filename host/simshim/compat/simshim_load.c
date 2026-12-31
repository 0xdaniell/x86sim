// x86Sim: what libsimshim does in every program of a device that is not about Darling: its own log lines (shim_log),
// and loading x86Sim's libraries into the processes that want them: libsimax into those with UIKit, the per-feature
// ones into third-party apps. simshim.c includes it; a retail device's libsimshim (Apple's firmware under iDroid's
// ikernel, which inserts it into every program: core retail/guest.rs) is this file alone.
#include "simshim_log.h"
#include <dispatch/dispatch.h>
#include <TargetConditionals.h>
#include <dlfcn.h>
#include <fcntl.h>
#include <mach-o/dyld.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#include "simshim_log.c"

// x86Sim (agents): host/simax, the accessibility reader agents read the screen through (x86sim snapshot, the MCP
// server's snapshot / tap tools), runs in every process with UIKit: apps, SpringBoard, view services. It links UIKit
// and WebKit, so it is not inserted everywhere: processes that have UIKitCore at launch dlopen it here
// (X86SIM_AX_DYLIB, set by mksimdevice; X86SIM_AX_OFF=1 turns it off).
static void shim_ax_load(void* ax)
{
	if (!dlopen((const char*) ax, RTLD_NOW | RTLD_LOCAL)) {
		char b[512]; int k = snprintf(b, sizeof b, "simshim: simax: %s\n", dlerror() ?: "dlopen failed"); shim_log(b, k);
	}
}

static int shim_is_uikitcore(const char* n)
{
	size_t l = n ? strlen(n) : 0;
	return l >= 10 && !strcmp(n + l - 10, "/UIKitCore");
}

// UIKit loaded after launch: a Unity app's executable links no UIKit; its main() loads UnityFramework, which does.
// dlopen is not allowed inside dyld's add-image callback, so it waits for the main queue (UIApplicationMain's run loop);
// simax then starts itself in the running app.
static void shim_ax_added(const struct mach_header* mh, intptr_t slide)
{
	static int queued;
	Dl_info di;
	(void) slide;
	if (queued || !dladdr(mh, &di) || !shim_is_uikitcore(di.dli_fname))
		return;
	queued = 1;
	dispatch_async_f(dispatch_get_main_queue(), (void*) getenv("X86SIM_AX_DYLIB"), shim_ax_load);
}

__attribute__((constructor)) static void shim_ax_init(void)
{
	const char* ax = getenv("X86SIM_AX_DYLIB");
	if (!ax || !*ax || getenv("X86SIM_AX_OFF"))
		return;
	for (uint32_t i = 0; i < _dyld_image_count(); i++) {
		if (shim_is_uikitcore(_dyld_get_image_name(i))) {
			shim_ax_load((void*) ax);
			return;
		}
	}
	_dyld_register_func_for_add_image(shim_ax_added);
}

#if !TARGET_OS_SIMULATOR && TARGET_OS_WATCH
#include <objc/message.h>
#include <objc/runtime.h>
// A retail Watch's hand gestures (x86sim gesture: host/openurl's ownGesture hands them to watchgesturesd, which takes a
// simulator's too): the daemon first makes and starts its recognizer, which finds no motion sensors and no way to run its
// model here and ends the process over that. Here it gets one that "starts" at once, takes every other message and
// recognizes nothing.
static id gesture_nothing(id self, SEL s) { return NULL; }

__attribute__((constructor)) static void shim_gesture_init(void)
{
	Method init;
	if (strcmp(getprogname(), "watchgesturesd") ||
	    !(init = class_getInstanceMethod(objc_getClass("GEGestureRecognizerManager"), sel_registerName("initWithSupportedFeatures:delegateQueue:"))))
		return;
	Class none = objc_allocateClassPair(objc_getClass("NSObject"), "X86SimNoRecognizer", 0);
	class_addMethod(object_getClass((id) none), sel_registerName("resolveInstanceMethod:"), imp_implementationWithBlock((id) ^(Class self, SEL s) {
		return class_addMethod(self, s, (IMP) gesture_nothing, "@@:");
	}), "B@::");
	class_addMethod(none, sel_registerName("startWithCompletionHandler:withWakeEvent:"), imp_implementationWithBlock((id) ^(id self, void (^started)(void), void* wake) {
		if (started)
			dispatch_async(((dispatch_queue_t (*)(Class, SEL)) objc_msgSend)(objc_getClass("WAGQueues"), sel_registerName("defaultDaemonQueue")), started);
	}), "v@:@?@");
	objc_registerClassPair(none);
	method_setImplementation(init, imp_implementationWithBlock((id) ^(id self, long features, dispatch_queue_t queue) {
		return class_createInstance(none, 0);
	}));
}
#endif

#if !TARGET_OS_SIMULATOR && (TARGET_OS_IOS || TARGET_OS_WATCH)
// A retail iPhone or Watch paired with another one (x86sim pair): libsimpair (host/simpair) in Apple's daemons that talk to
// the paired device, which are those that have IDS, before their main() makes their IDS services; and in the Watch's
// installd, for the apps the iPhone sends. (Of the apps only Carousel, which has the Watch's end of the notifications)
__attribute__((constructor)) static void shim_pair_init(void)
{
	const char* lib = getenv("X86SIM_PAIR_DYLIB");
	char exe[1024]; uint32_t z = sizeof exe; // (image 0 is this library)
	if (!lib || !*lib || _NSGetExecutablePath(exe, &z) || (strstr(exe, ".app/") && !strstr(exe, "/Carousel.app/")) || (strncmp(exe, "/usr/libexec/", 13) && strncmp(exe, "/System/Library/", 16)))
		return;
	int want = !strcmp(exe, "/usr/libexec/installd") && TARGET_OS_WATCH;
	for (uint32_t i = 0; !want && i < _dyld_image_count(); i++) {
		const char* n = _dyld_get_image_name(i);
		size_t l = n ? strlen(n) : 0;
		want = l > 4 && !strcmp(n + l - 4, "/IDS");
	}
	if (want && !dlopen(lib, RTLD_NOW | RTLD_LOCAL)) {
		char b[512]; int k = snprintf(b, sizeof b, "simshim: simpair: %s\n", dlerror() ?: "dlopen failed"); shim_log(b, k);
	}
}
#endif

// x86Sim: libraries mksimdevice names, each with its device feature (off by default), for third-party apps
// (shim_app_exe, as simnet). Each is dlopened once the image it works with is loaded: at launch (a UIKit app has
// UIKitCore, and CoreMotion, which UIKitCore links), or right after the dlopen that brought it (a Unity app's
// UnityFramework; shim_metal_dlopen).
//   - libsimmotion (X86SIM_MOTION_DYLIB, feature "motion", with CoreMotion; apps and their extensions): CoreMotion's
//     sensors (`x86sim motion`, host/simmotion, docs/protocols/MOTION.md). Apple's simulator CoreMotion answers every
//     CMMotionManager call with "not available" (simmotion.m says why).
//   - libsimbg (X86SIM_BG_DYLIB, feature "bgtask", with UIKit; apps, not their extensions, which BackgroundTasks
//     refuses): BGTaskScheduler tasks and content-available pushes on demand (`x86sim bgtask`, `x86sim push`,
//     host/simbg, docs/protocols/BGTASK.md), which Apple's simulator never delivers (simbg.m says why).
//   - libsimcam (X86SIM_CAMERA_DYLIB, feature "camera", with CMCapture, which AVFoundation's capture classes load; apps
//     and their extensions): a virtual camera (`x86sim camera`, host/simcam). Apple's simulator CMCapture lists no
//     capture device and its capture session never runs (simcam.m says why).
//   - libsimfeatures (X86SIM_FEATURES_DYLIB, a retail device's alone, with UIKit): simshim_haptics.c, simshim_nfc.c and
//     simshim_arkit.c, which a simulator's libsimshim has in itself; a retail device's is in every program of Apple's
//     and links nothing but libobjc. Each does nothing without its own feature's variable.
static struct shim_applib {
	const char *env, *image, *name;
	int no_extensions, wanted, loaded;
} shim_applibs[] = {
	{ "X86SIM_MOTION_DYLIB", "/CoreMotion.framework/CoreMotion", "simmotion", 0, -1, 0 },
	{ "X86SIM_BG_DYLIB", "/UIKitCore", "simbg", 1, -1, 0 },
	{ "X86SIM_CAMERA_DYLIB", "/CMCapture", "simcam", 0, -1, 0 },
	{ "X86SIM_FEATURES_DYLIB", "/UIKitCore", "simfeatures", 0, -1, 0 },
};

// One of Apple's own apps: on a real iOS those a user may delete (Weather, Notes) are in containers too, as an installed one
// (launchd's name of the process: "UIKitApplication:<bundle id>[...]", an extension's its bundle id)
static int shim_apples_app(void)
{
	const char* n = getenv("XPC_SERVICE_NAME");
	if (n && !strncmp(n, "UIKitApplication:", 17))
		n += 17;
	return n && !strncmp(n, "com.apple.", 10);
}

static int shim_has_image(const char* suffix)
{
	size_t s = strlen(suffix);
	for (uint32_t i = 0; i < _dyld_image_count(); i++) {
		const char* n = _dyld_get_image_name(i);
		size_t l = n ? strlen(n) : 0;
		if (l >= s && !strcmp(n + l - s, suffix))
			return 1;
	}
	return 0;
}

static void shim_applibs_load(void)
{
	for (size_t i = 0; i < sizeof shim_applibs / sizeof *shim_applibs; i++) {
		struct shim_applib* a = &shim_applibs[i];
		if (a->wanted < 0) {
			const char *lib = getenv(a->env), *exe = shim_app_exe();
			a->wanted = lib && *lib && exe && !shim_apples_app() && !(a->no_extensions && strstr(exe, ".appex/"));
		}
		if (!a->wanted || __atomic_load_n(&a->loaded, __ATOMIC_ACQUIRE) || !shim_has_image(a->image) ||
		    __atomic_exchange_n(&a->loaded, 1, __ATOMIC_ACQ_REL))
			continue;
		if (!dlopen(getenv(a->env), RTLD_NOW | RTLD_LOCAL)) {
			char b[512];
			int k = snprintf(b, sizeof b, "simshim: %s: %s\n", a->name, dlerror() ?: "dlopen failed");
			shim_log(b, k);
		}
	}
}

__attribute__((constructor)) static void shim_applibs_init(void)
{
	shim_applibs_load();
}
