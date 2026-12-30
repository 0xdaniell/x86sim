// x86Sim: Bluetooth LE with virtual peripherals in the third-party apps of a retail device (x86sim bluetooth, the device
// feature "bluetooth").
//
// A simulator has no bluetoothd, so x86Sim's virtual radio (host/bluetoothsim) has the Mach service of the real one there.
// A real iOS runs its own bluetoothd, with no controller to talk to, and its daemons and Settings keep it. Here the radio
// has a service of its own, X86SIM_BT_SERVICE, and an app's CoreBluetooth is turned to it: -[CBXpcConnection initWith...]
// opens the connection to bluetoothd, but nothing goes over it before -connect, which checks in. Before that this puts
// a connection to the radio in its place. Classic Bluetooth and the pipe service stay bluetoothd's.
//
// iOS's question at an app's first use: an app whose access is undecided sends CBMsgIdCheckAppTCC (8), bluetoothd asks the
// person and answers CBMsgIdAppTCCCheckComplete (9), and the app looks at its access again. Here the app asks itself, as
// it does for the camera, and gives itself that answer.
#import <Foundation/Foundation.h>
#import <objc/message.h>
#import <objc/runtime.h>
#include <dlfcn.h>
#include <mach-o/dyld.h>
#include <xpc/xpc.h>
#include "simshim_log.h"

// (marked unavailable in the SDK's header, but libxpc has it: as host/bluetoothsim)
extern xpc_connection_t bt_create_mach_service(const char*, dispatch_queue_t, uint64_t) __asm__("_xpc_connection_create_mach_service");

static void (*real_connect)(id, SEL);
static void (*real_send)(id, SEL, int, NSDictionary*);
static Ivar bt_connection, bt_queue, bt_connected;

static void bt_connect(id self, SEL sel)
{
	xpc_connection_t was = object_getIvar(self, bt_connection);
	const char* name = was ? xpc_connection_get_name(was) : NULL;
	BOOL connected = *((BOOL*) ((char*) (__bridge void*) self + ivar_getOffset(bt_connected)));
	if (!connected && name && !strcmp(name, "com.apple.server.bluetooth.le.att.xpc")) {
		xpc_connection_t c = bt_create_mach_service(getenv("X86SIM_BT_SERVICE"), object_getIvar(self, bt_queue), 0);
		__weak id me = self;
		xpc_connection_set_event_handler(c, ^(xpc_object_t e) {
			((void (*)(id, SEL, id)) objc_msgSend)(me, sel_registerName("_handleConnectionEvent:"), e);
		});
		xpc_connection_resume(c);
		// (kept: its end would tell the app that there is no Bluetooth)
		objc_setAssociatedObject(self, &real_connect, was, OBJC_ASSOCIATION_RETAIN);
		object_setIvar(self, bt_connection, c);
	}
	real_connect(self, sel);
}

static void bt_send(id self, SEL sel, int msg, NSDictionary* args)
{
	void (*ask)(CFStringRef, CFDictionaryRef, void (^)(Boolean)) = msg != 8 || !objc_getAssociatedObject(self, &real_connect) ? NULL :
		dlsym(dlopen("/System/Library/PrivateFrameworks/TCC.framework/TCC", RTLD_LAZY), "TCCAccessRequest");
	if (!ask) {
		real_send(self, sel, msg, args);
		return;
	}
	dispatch_queue_t q = object_getIvar(self, bt_queue);
	ask(CFSTR("kTCCServiceBluetoothAlways"), NULL, ^(Boolean granted) {
		dispatch_async(q, ^{
			xpc_object_t m = xpc_dictionary_create(NULL, NULL, 0), a = xpc_dictionary_create(NULL, NULL, 0);
			xpc_dictionary_set_bool(a, "kCBMsgArgTCCAbortMissingUsageString", false);
			xpc_dictionary_set_int64(m, "kCBMsgId", 9);
			xpc_dictionary_set_value(m, "kCBMsgArgs", a);
			((void (*)(id, SEL, id)) objc_msgSend)(self, sel_registerName("_handleConnectionEvent:"), m);
		});
	});
}

static void bt_added(const struct mach_header* mh, intptr_t slide)
{
	static BOOL done;
	Class c = done ? nil : objc_getClass("CBXpcConnection");
	if (!c)
		return;
	done = YES;
	Method m = class_getInstanceMethod(c, sel_registerName("connect")), send = class_getInstanceMethod(c, sel_registerName("sendMsg:args:"));
	bt_connection = class_getInstanceVariable(c, "_xpcConnection");
	bt_queue = class_getInstanceVariable(c, "_xpcQueue");
	bt_connected = class_getInstanceVariable(c, "_xpcConnectionConnected");
	if (!m || !send || !bt_connection || !bt_queue || !bt_connected || !class_getInstanceMethod(c, sel_registerName("_handleConnectionEvent:"))) {
		shim_logf("simshim: bluetooth: CoreBluetooth is not the one known here\n");
		return;
	}
	real_connect = (void*) method_setImplementation(m, (IMP) bt_connect);
	real_send = (void*) method_setImplementation(send, (IMP) bt_send);
}

__attribute__((constructor)) static void bt_init(void)
{
	if (getenv("X86SIM_BT_SERVICE") && shim_app_exe())
		_dyld_register_func_for_add_image(bt_added);
}
