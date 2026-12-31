// x86Sim: a retail iPhone and Apple Watch paired with each other (x86sim pair), the part inside their daemons.
//
// Between real devices, IDS (Apple's messaging) carries what a pair says to each other: NanoRegistry's properties,
// WatchConnectivity's messages, app installs. Its way there is an encrypted tunnel over Bluetooth and Wi-Fi, which nothing
// here has. CoreSimulator puts ids_simd in its place on a simulator (host/pairsimhost); real firmware has no such door. So
// libsimshim loads this into the daemons that talk to the paired device (nanoregistryd, wcd, ...), and
//   - what they send to it through IDSService goes to the peer device's same service over a socket the launcher joins
//     (core retail/pair.rs), and comes in there where IDS hands a message to its client (_IDSService's connection:incoming*);
//   - the peer is IDS's one paired device, nearby and connected while both run;
//   - in nanoregistryd, the pairing itself: the steps the simulator's nanoregistryd takes for CoreSimulator's
//     pairWithSimulator:, with the daemon's own registry (the real one answers that call "not supported").
#import <Foundation/Foundation.h>
#import <objc/message.h>
#import <objc/runtime.h>
#include <dlfcn.h>
#include <pthread.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

// (an object for an init sent by MSG: ARC counts both as borrowed, which comes out even)
static id fresh(Class c) { return [c alloc]; }

#define MSG(ret, ...) ((ret (*)(__VA_ARGS__))objc_msgSend)

static FILE* logf_;
#define LOG(fmt, ...) do { if (logf_) { NSString* s_ = [NSString stringWithFormat:@"%.3f " fmt, NSDate.date.timeIntervalSince1970, ##__VA_ARGS__]; fprintf(logf_, "%s\n", s_.UTF8String); fflush(logf_); } } while (0)

// ---- the socket: frames of u32 length + a binary property list ----

static int peer_fd = -1;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static NSMutableArray<NSData*>* waiting;      // messages from before the launcher is there
static NSDictionary* versions;                // nanoregistryd's: this device's pairing versions
static NSMutableDictionary<NSString*, id>* services; // by name: the _IDSService (kept: a daemon's live as long as it does)
static NSMutableSet<NSString*>* open_;        // of those, the ones with a client
static NSDictionary* peer;                    // uuid, name, ... ; nil until the launcher said it
static BOOL up;

static BOOL all(int fd, void* p, size_t n, BOOL out) {
	for (char* c = p; n;) {
		ssize_t k = out ? write(fd, c, n) : read(fd, c, n);
		if (k < 0 && errno == EINTR) continue;
		if (k <= 0) return NO;
		c += k; n -= (size_t)k;
	}
	return YES;
}

static NSData* framed(NSDictionary* d) {
	NSData* b = [NSPropertyListSerialization dataWithPropertyList:d format:NSPropertyListBinaryFormat_v1_0 options:0 error:nil];
	if (!b) { LOG(@"not a frame: %@", d); return nil; }
	uint32_t n = (uint32_t)b.length;
	NSMutableData* f = [NSMutableData dataWithBytes:&n length:4];
	[f appendData:b];
	return f;
}

// to the launcher; without one, a message waits (services and versions are said to every new one)
static void frame(NSDictionary* d) {
	NSData* f = framed(d);
	if (!f) return;
	pthread_mutex_lock(&lock);
	if (peer_fd >= 0) all(peer_fd, (void*)f.bytes, f.length, YES);
	else if ([d[@"t"] isEqual:@"msg"]) [waiting addObject:f];
	pthread_mutex_unlock(&lock);
}

// ---- IDS ----

static NSString* constant(const char* name) {
	NSString* __unsafe_unretained* p = (NSString* __unsafe_unretained*)dlsym(RTLD_DEFAULT, name);
	return p ? *p : @"";
}

// IDS calls its clients on a queue of its own
static void on_ids(dispatch_block_t b) {
	id q = MSG(id, id, SEL)((id)objc_getClass("IDSInternalQueueController"), sel_getUid("sharedInstance"));
	if ([q respondsToSelector:sel_getUid("performBlock:")]) MSG(void, id, SEL, id)(q, sel_getUid("performBlock:"), b);
	else dispatch_async(dispatch_get_main_queue(), b);
}

static BOOL ours(NSString* service) {
	return [service hasPrefix:@"com.apple.private.alloy."] && ![service containsString:@"cloud"] && ![service containsString:@"tinker"];
}

static NSString* name_of(id service) {
	for (NSString* k in services) if (services[k] == service) return k;
	return nil;
}

static id uri(void) {
	return MSG(id, id, SEL, id)(fresh(objc_getClass("IDSURI")), sel_getUid("initWithPrefixedURI:"), [@"device:" stringByAppendingString:peer[@"uuid"] ?: @""]);
}

// of a message from the peer, or (sent) of a receipt for one to it
static id context(NSString* service, NSDictionary* f, BOOL sent) {
	id c = MSG(id, id, SEL, id, id)(fresh(objc_getClass("IDSMessageContext")), sel_getUid("initWithDictionary:boostContext:"), @{}, nil);
	MSG(void, id, SEL, id)(c, sel_getUid("setServiceIdentifier:"), f[@"sub"] ?: service);
	MSG(void, id, SEL, id)(c, sel_getUid("setFromID:"), [@"device:" stringByAppendingString:peer[@"uuid"] ?: @""]);
	if (sent) MSG(void, id, SEL, id)(c, sel_getUid("setOriginalDestinationDevice:"), peer[@"uuid"]);
	if (f[@"id"]) MSG(void, id, SEL, id)(c, sel_getUid("setOutgoingResponseIdentifier:"), f[@"id"]);
	if (f[@"re"]) MSG(void, id, SEL, id)(c, sel_getUid("setIncomingResponseIdentifier:"), f[@"re"]);
	if ([f[@"expects"] boolValue]) MSG(void, id, SEL, BOOL)(c, sel_getUid("setExpectsPeerResponse:"), YES);
	return c;
}

// nanoregistryd's "will unpair" (type 1) has the peer erase itself: that is never this pair's to ask (x86sim unpair ends it)
static BOOL erases(NSString* s, NSDictionary* f) {
	return [s hasPrefix:@"com.apple.private.alloy.bluetoothregistry"] && [f[@"k"] isEqual:@"pb"] && [f[@"type"] intValue] == 1 && ![f[@"resp"] boolValue];
}

static BOOL send_out(id self, NSMutableDictionary* f, NSDictionary* opts, NSString* __autoreleasing* ident) {
	NSString* s = name_of(self);
	id u = opts[constant("IDSSendMessageOptionUUIDKey")];
	if ([u isKindOfClass:NSData.class] && [u length] == 16) u = [[NSUUID alloc] initWithUUIDBytes:[u bytes]];
	NSString* i = [u isKindOfClass:NSUUID.class] ? [u UUIDString] : [u isKindOfClass:NSString.class] ? u : NSUUID.UUID.UUIDString;
	f[@"t"] = @"msg"; f[@"s"] = s; f[@"id"] = i;
	id re = opts[constant("IDSSendMessageOptionPeerResponseIdentifierKey")];
	if ([re isKindOfClass:NSString.class]) f[@"re"] = re;
	if ([opts[constant("IDSSendMessageOptionExpectsPeerResponseKey")] boolValue]) f[@"expects"] = @YES;
	id sub = opts[constant("IDSSendMessageOptionSubServiceKey")]; // (WatchConnectivity's: the app)
	if ([sub isKindOfClass:NSString.class]) f[@"sub"] = sub;
	id one = opts[constant("IDSSendMessageOptionQueueOneIdentifierKey")]; // (of those that wait, only the last with it)
	if ([one isKindOfClass:NSString.class]) f[@"one"] = one;
	LOG(@"send %@ %@ type %@ resp %@ %lu bytes, re %@, id %@", s, f[@"k"], f[@"type"], f[@"resp"], (unsigned long)[f[@"data"] length], f[@"re"], i);
	if (ident) *ident = i;
	if (erases(s, f)) LOG(@"not sent: it would erase the peer");
	else frame(f);
	on_ids(^{ MSG(void, id, SEL, id, id, BOOL, id, id)(self, sel_getUid("connection:identifier:didSendWithSuccess:error:context:"), nil, i, YES, nil, context(s, sub ? @{ @"sub": sub } : @{}, YES)); });
	return YES;
}

static id account(id sv);
static char public_; // of an _IDSService: the IDSService its clients have

// A file: IDS puts it in a folder of the process's own for as long as the client looks at it
static void incoming_file(id sv, NSDictionary* f, id c) {
	NSString* d = [NSTemporaryDirectory() stringByAppendingPathComponent:[@"x86sim-pair-" stringByAppendingString:f[@"id"]]];
	NSString* p = [d stringByAppendingPathComponent:[f[@"name"] lastPathComponent]];
	NSError* e = nil;
	[NSFileManager.defaultManager createDirectoryAtPath:d withIntermediateDirectories:YES attributes:nil error:nil];
	if (![f[@"data"] writeToFile:p options:0 error:&e]) { LOG(@"file %@: %@", p, e); return; }
	id service = objc_getAssociatedObject(sv, &public_), url = [NSURL fileURLWithPath:p], from = [@"device:" stringByAppendingString:peer[@"uuid"]];
	MSG(void, id, SEL, id)(sv, sel_getUid("_callDelegatesWithBlock:"), ^(id client) {
		SEL with = sel_getUid("service:account:incomingResourceAtURL:metadata:fromID:context:"), without = sel_getUid("service:account:incomingResourceAtURL:fromID:context:");
		if ([client respondsToSelector:with]) MSG(void, id, SEL, id, id, id, id, id, id)(client, with, service, account(sv), url, f[@"meta"], from, c);
		else if ([client respondsToSelector:without]) MSG(void, id, SEL, id, id, id, id, id)(client, without, service, account(sv), url, from, c);
	});
	dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 60 * NSEC_PER_SEC), dispatch_get_global_queue(0, 0), ^{ [NSFileManager.defaultManager removeItemAtPath:d error:nil]; });
}

static void incoming(NSDictionary* f) {
	NSString* s = f[@"s"];
	id sv = services[s];
	LOG(@"incoming %@ %@ type %@ resp %@ %lu bytes, re %@, id %@%@", s, f[@"k"], f[@"type"], f[@"resp"], (unsigned long)[f[@"data"] length], f[@"re"], f[@"id"], sv ? @"" : @" (no such service here)");
	if (!sv || erases(s, f)) return;
	on_ids(^{ @try {
		id c = context(s, f, NO);
		if ([f[@"k"] isEqual:@"pb"]) {
			id pb = MSG(id, id, SEL, id, unsigned short, BOOL)(fresh(objc_getClass("IDSProtobuf")), sel_getUid("initWithProtobufData:type:isResponse:"), f[@"data"], [f[@"type"] unsignedShortValue], [f[@"resp"] boolValue]);
			MSG(void, id, SEL, id)(pb, sel_getUid("setContext:"), c);
			MSG(void, id, SEL, id, id, id, id)(sv, sel_getUid("connection:incomingProtobuf:fromURI:context:"), nil, pb, uri(), c);
		} else if ([f[@"k"] isEqual:@"data"])
			MSG(void, id, SEL, id, id, id, id)(sv, sel_getUid("connection:incomingData:fromURI:context:"), nil, f[@"data"], uri(), c);
		else if ([f[@"k"] isEqual:@"msg"])
			MSG(void, id, SEL, id, id, id, id)(sv, sel_getUid("connection:incomingMessage:fromURI:context:"), nil, f[@"msg"], uri(), c);
		else if ([f[@"k"] isEqual:@"file"]) incoming_file(sv, f, c);
		frame(@{ @"t": @"ack", @"s": s, @"id": f[@"id"], @"sub": f[@"sub"] ?: s });
	} @catch (NSException* e) { LOG(@"incoming: %@", e); } });
}

// a class of ours in place of one of IDS's, whose methods answer `m`'s blocks (they get the object)
static Class stand_in(const char* base, const char* name, NSDictionary<NSString*, id>* m) {
	Class b = objc_getClass(base), k = objc_allocateClassPair(b, name, 0);
	for (NSString* n in m) {
		SEL s = NSSelectorFromString(n);
		class_addMethod(k, s, imp_implementationWithBlock(m[n]), method_getTypeEncoding(class_getInstanceMethod(b, s)));
	}
	objc_registerClassPair(k);
	return k;
}

// the peer as IDS's paired device
static id peer_device(void) {
	static id d;
	static dispatch_once_t once;
	if (!peer) return nil;
	dispatch_once(&once, ^{
		id yes = ^BOOL(id self) { return YES; }, near = ^BOOL(id self) { return up; }, uuid = ^id(id self) { return peer[@"uuid"]; };
		Class k = stand_in("IDSDevice", "X86SimPeerDevice", @{
			@"isNearby": near, @"isConnected": near, @"isDefaultPairedDevice": yes, @"isLocallyPaired": yes, @"isActive": yes,
			@"nsuuid": ^id(id self) { return [[NSUUID alloc] initWithUUIDString:peer[@"uuid"]]; }, @"uniqueID": uuid, @"uniqueIDOverride": uuid,
			@"name": ^id(id self) { return peer[@"name"]; }, @"modelIdentifier": ^id(id self) { return peer[@"model"]; },
			@"productName": ^id(id self) { return [peer[@"model"] hasPrefix:@"Watch"] ? @"Watch OS" : @"iPhone OS"; }, @"service": ^id(id self) { return @"com.apple.private.alloy.local"; }, @"identities": ^id(id self) { return @[]; },
			@"operatingSystemVersion": ^NSOperatingSystemVersion(id self) {
				NSArray<NSString*>* v = [[peer[@"os"] stringByAppendingString:@".0.0"] componentsSeparatedByString:@"."];
				return (NSOperatingSystemVersion){ v[0].integerValue, v[1].integerValue, v[2].integerValue };
			},
			@"productVersion": ^id(id self) { return peer[@"os"]; }, @"productBuildVersion": ^id(id self) { return peer[@"build"]; },
			// (the pairing protocol's versions: a pairing request that names others is not answered)
			@"pairingProtocolVersion": ^unsigned long(id self) { return [peer[@"pcv"] unsignedLongValue]; },
			@"minCompatibilityVersion": ^unsigned long(id self) { return [peer[@"pcvmin"] unsignedLongValue]; },
			@"maxCompatibilityVersion": ^unsigned long(id self) { return [peer[@"pcvmax"] unsignedLongValue]; } });
		d = MSG(id, id, SEL, id)(fresh(k), sel_getUid("initWithDictionary:"), @{});
	});
	return d;
}

// IDS's local account of service `sv`, which reaches the paired device: without one no client looks at the devices
static id account(id sv) {
	static Class k;
	static dispatch_once_t once;
	static char key;
	if (!peer) return nil;
	dispatch_once(&once, ^{
		id yes = ^BOOL(id self) { return YES; }, devices = ^id(id self) { return @[ peer_device() ]; };
		k = stand_in("IDSAccount", "X86SimLocalAccount", @{
			@"accountType": ^int(id self) { return 2; }, @"isActive": yes, @"canSend": yes, @"devices": devices, @"nearbyDevices": devices, @"connectedDevices": devices,
			@"uniqueID": ^id(id self) { return [@"x86sim-" stringByAppendingString:objc_getAssociatedObject(self, &key)]; },
			@"serviceName": ^id(id self) { return objc_getAssociatedObject(self, &key); } });
	});
	id a = objc_getAssociatedObject(sv, &key);
	if (!a) {
		a = class_createInstance(k, 0); // (no init: that one asks identityservicesd)
		objc_setAssociatedObject(a, &key, name_of(sv), OBJC_ASSOCIATION_RETAIN);
		objc_setAssociatedObject(sv, &key, a, OBJC_ASSOCIATION_RETAIN);
	}
	return a;
}

// a service's clients hear of the peer: at its frames, and when they attach (a daemon's services are often later than those)
static void tell(id sv) {
	on_ids(^{ @try {
		NSArray* d = peer_device() ? @[ peer_device() ] : @[];
		// (not connection:devicesChanged:, which asks the connection for the list)
		MSG(void, id, SEL)(sv, sel_getUid("_callDelegatesForDevicesChanged"));
		for (NSString* n in @[ @"connection:nearbyDevicesChanged:", @"connection:connectedDevicesChanged:" ])
			MSG(void, id, SEL, id, id)(sv, NSSelectorFromString(n), nil, d);
	} @catch (NSException* e) { LOG(@"devices changed: %@", e); } });
}

static void tell_devices(void) {
	for (id sv in services.allValues) tell(sv);
}

static void hook(Class c, const char* n, id (^make)(IMP was, SEL s)) {
	SEL s = sel_getUid(n);
	Method m = c ? class_getInstanceMethod(c, s) : NULL;
	if (!m) { LOG(@"no -[%s %s]", c ? class_getName(c) : "?", n); return; }
	IMP was = method_getImplementation(m);
	class_replaceMethod(c, s, imp_implementationWithBlock(make(was, s)), method_getTypeEncoding(m));
}

static void hook_ids(void) {
	Class c = objc_getClass("_IDSService");
	hook(c, "initWithService:commands:manuallyAckMessages:delegateContext:", ^id(IMP was, SEL s) { return ^id(id self, NSString* service, id commands, BOOL manual, id ctx) {
		id r = ((id (*)(id, SEL, id, id, BOOL, id))was)(self, s, service, commands, manual, ctx);
		if (r && ours(service)) {
			pthread_mutex_lock(&lock); services[service] = r; pthread_mutex_unlock(&lock);
			objc_setAssociatedObject(r, &public_, ctx, OBJC_ASSOCIATION_ASSIGN); // (which owns r)
			LOG(@"service %@", service);
		}
		return r;
	}; });
	hook(c, "sendProtobuf:fromAccount:toDestinations:priority:options:identifier:error:", ^id(IMP was, SEL s) { return ^BOOL(id self, id pb, id acct, id dst, long prio, NSDictionary* o, NSString* __autoreleasing* i, NSError* __autoreleasing* e) {
		if (!peer || !name_of(self)) return ((BOOL (*)(id, SEL, id, id, id, long, id, NSString* __autoreleasing*, NSError* __autoreleasing*))was)(self, s, pb, acct, dst, prio, o, i, e);
		return send_out(self, [@{ @"k": @"pb", @"data": MSG(id, id, SEL)(pb, sel_getUid("data")) ?: NSData.data, @"type": @(MSG(unsigned short, id, SEL)(pb, sel_getUid("type"))), @"resp": @(MSG(BOOL, id, SEL)(pb, sel_getUid("isResponse"))) } mutableCopy], o, i);
	}; });
	hook(c, "sendData:fromAccount:toDestinations:priority:options:identifier:error:", ^id(IMP was, SEL s) { return ^BOOL(id self, NSData* d, id acct, id dst, long prio, NSDictionary* o, NSString* __autoreleasing* i, NSError* __autoreleasing* e) {
		if (!peer || !name_of(self)) return ((BOOL (*)(id, SEL, id, id, id, long, id, NSString* __autoreleasing*, NSError* __autoreleasing*))was)(self, s, d, acct, dst, prio, o, i, e);
		return send_out(self, [@{ @"k": @"data", @"data": d ?: NSData.data } mutableCopy], o, i);
	}; });
	hook(c, "sendMessage:fromAccount:toDestinations:priority:options:identifier:error:", ^id(IMP was, SEL s) { return ^BOOL(id self, NSDictionary* d, id acct, id dst, long prio, NSDictionary* o, NSString* __autoreleasing* i, NSError* __autoreleasing* e) {
		if (!peer || !name_of(self)) return ((BOOL (*)(id, SEL, id, id, id, long, id, NSString* __autoreleasing*, NSError* __autoreleasing*))was)(self, s, d, acct, dst, prio, o, i, e);
		return send_out(self, [@{ @"k": @"msg", @"msg": d ?: @{} } mutableCopy], o, i);
	}; });
	hook(c, "sendResourceAtURL:metadata:fromAccount:toDestinations:priority:options:identifier:error:", ^id(IMP was, SEL s) { return ^BOOL(id self, NSURL* url, NSDictionary* meta, id acct, id dst, long prio, NSDictionary* o, NSString* __autoreleasing* i, NSError* __autoreleasing* e) {
		if (!peer || !name_of(self)) return ((BOOL (*)(id, SEL, id, id, id, id, long, id, NSString* __autoreleasing*, NSError* __autoreleasing*))was)(self, s, url, meta, acct, dst, prio, o, i, e);
		NSData* d = [NSData dataWithContentsOfURL:url options:NSDataReadingMappedIfSafe error:e];
		return d && send_out(self, [@{ @"k": @"file", @"data": d, @"name": url.lastPathComponent ?: @"file", @"meta": meta ?: @{} } mutableCopy], o, i);
	}; });
	hook(c, "addDelegate:queue:", ^id(IMP was, SEL s) { return ^(id self, id d, id q) {
		((void (*)(id, SEL, id, id))was)(self, s, d, q);
		NSString* n = name_of(self);
		if (!n) return;
		// (from here on somebody takes its messages: one that came before would be lost)
		pthread_mutex_lock(&lock);
		BOOL known = [open_ containsObject:n];
		[open_ addObject:n];
		pthread_mutex_unlock(&lock);
		if (!known) frame(@{ @"t": @"svc", @"s": n });
		if (peer) tell(self);
		// (again: a client that looks the peer up in its registry, which it is still reading, takes it only later)
		if (!known) for (int after = 2; after < 100; after *= 3)
			dispatch_after(dispatch_time(DISPATCH_TIME_NOW, after * (int64_t)NSEC_PER_SEC), dispatch_get_global_queue(0, 0), ^{ if (peer) tell(self); });
	}; });
	for (NSString* n in @[ @"deviceForFromID:", @"deviceForUniqueID:", @"devicesForBTUUID:" ])
		hook(c, n.UTF8String, ^id(IMP was, SEL s) { return ^id(id self, id key) {
			NSString* k = [key isKindOfClass:NSUUID.class] ? [key UUIDString] : key;
			id d = name_of(self) && [k hasSuffix:peer[@"uuid"] ?: @"-"] ? peer_device() : nil;
			return !d ? ((id (*)(id, SEL, id))was)(self, s, key) : [n hasPrefix:@"devices"] ? [NSSet setWithObject:d] : d;
		}; });
	hook(c, "accounts", ^id(IMP was, SEL s) { return ^id(id self) {
		id r = ((id (*)(id, SEL))was)(self, s), a = name_of(self) ? account(self) : nil;
		return a ? [NSSet setWithObject:a] : r;
	}; });
	hook(c, "canSend", ^id(IMP was, SEL s) { return ^BOOL(id self) { return (peer && name_of(self)) || ((BOOL (*)(id, SEL))was)(self, s); }; });
	hook(c, "devices", ^id(IMP was, SEL s) { return ^id(id self) {
		id r = ((id (*)(id, SEL))was)(self, s), d = name_of(self) ? peer_device() : nil;
		return !d ? r : [r isKindOfClass:NSArray.class] ? @[ d ] : [NSSet setWithObject:d];
	}; });
}

// ---- a socket to the peer (IDSDeviceConnection): appconduitd's, a Watch app on its way to the Watch ----

@interface X86SimStream : NSObject {
	@public int fd;                // our end; the client has the other
	@public dispatch_queue_t in;   // what comes from the peer; it waits until the client opened its end
	@public int halves;            // directions that still run
}
@end
@implementation X86SimStream
@end

static NSMutableDictionary<NSString*, X86SimStream*>* streams; // by the name both ends give it

static X86SimStream* stream(NSString* name) {
	@synchronized(streams) {
		X86SimStream* s = streams[name];
		if (!s) {
			s = streams[name] = [X86SimStream new];
			s->fd = -1; s->halves = 2;
			s->in = dispatch_queue_create("x86sim.pair.stream", DISPATCH_QUEUE_SERIAL);
			dispatch_suspend(s->in);
		}
		return s;
	}
}

static void half_done(NSString* name, X86SimStream* s) {
	@synchronized(streams) {
		if (--s->halves) return;
		close(s->fd);
		[streams removeObjectForKey:name];
	}
}

// bytes from the peer; none: its end is closed
static void stream_in(NSDictionary* f) {
	NSString* name = f[@"c"];
	NSData* d = f[@"data"];
	X86SimStream* s = stream(name);
	dispatch_async(s->in, ^{
		if (d.length) { all(s->fd, (void*)d.bytes, d.length, YES); return; }
		shutdown(s->fd, SHUT_WR);
		half_done(name, s);
	});
}

// the client's end
static int stream_open(NSString* name) {
	int p[2], one = 1;
	if (socketpair(AF_UNIX, SOCK_STREAM, 0, p)) return -1;
	for (int i = 0; i < 2; i++) setsockopt(p[i], SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof one);
	X86SimStream* s = stream(name);
	s->fd = p[0];
	dispatch_resume(s->in);
	[NSThread detachNewThreadWithBlock:^{
		NSString* me = @(getprogname());
		NSMutableData* b = [NSMutableData dataWithLength:256 << 10];
		for (ssize_t n; (n = read(s->fd, b.mutableBytes, b.length)) > 0 || (n < 0 && errno == EINTR);) @autoreleasepool {
			if (n > 0) frame(@{ @"t": @"sock", @"s": me, @"c": name, @"data": [b subdataWithRange:NSMakeRange(0, (NSUInteger)n)] });
		}
		frame(@{ @"t": @"sock", @"s": me, @"c": name });
		half_done(name, s);
	}];
	return p[1];
}

static void hook_sockets(void) {
	static char key;
	Class c = objc_getClass("IDSDeviceConnection");
	hook(c, "initSocketWithDevice:options:completionHandler:queue:", ^id(IMP was, SEL s) { return ^id(id self, id device, NSDictionary* o, void (^done)(int, NSError*), dispatch_queue_t q) {
		if (!peer) return ((id (*)(id, SEL, id, id, id, id))was)(self, s, device, o, done, q);
		NSString* name = [o[constant("IDSOpenSocketOptionStreamNameKey")] description] ?: @"";
		int fd = stream_open(name);
		LOG(@"socket %@: %d", name, fd);
		objc_setAssociatedObject(self, &key, @(fd), OBJC_ASSOCIATION_RETAIN);
		dispatch_async(q ?: dispatch_get_main_queue(), ^{ done(fd, fd < 0 ? [NSError errorWithDomain:NSPOSIXErrorDomain code:errno userInfo:nil] : nil); });
		return self;
	}; });
	hook(c, "socket", ^id(IMP was, SEL s) { return ^int(id self) {
		NSNumber* fd = objc_getAssociatedObject(self, &key);
		return fd ? fd.intValue : ((int (*)(id, SEL))was)(self, s);
	}; });
	hook(c, "close", ^id(IMP was, SEL s) { return ^(id self) {
		NSNumber* fd = objc_getAssociatedObject(self, &key);
		if (!fd) { ((void (*)(id, SEL))was)(self, s); return; }
		objc_setAssociatedObject(self, &key, @(-1), OBJC_ASSOCIATION_RETAIN);
		if (fd.intValue >= 0) { shutdown(fd.intValue, SHUT_RDWR); close(fd.intValue); }
	}; });
}

// ---- appconduitd ----

// The Watch app's "Automatic App Install" is on after its pairing, unless one chooses otherwise: until it is set, an
// iPhone app's Watch app goes to the Watch by itself here too
static void hook_apps(void) {
	Class c = objc_getClass("ACXGizmoState");
	if (c) hook(c, "alwaysInstallApps", ^id(IMP was, SEL s) { return ^BOOL(id self) {
		BOOL on = ((BOOL (*)(id, SEL))was)(self, s);
		return on || !MSG(id, id, SEL, id)(MSG(id, id, SEL)(self, sel_getUid("npsDomain")), sel_getUid("objectForKey:"), @"AlwaysInstall");
	}; });
}

// pairedsyncd looks for a faster link to the Watch (Wi-Fi instead of Bluetooth) at terminusd, which has none, and ends
// itself over that: the one there is stays
static void hook_sync(void) {
	Class c = objc_getClass("PSYLinkUpgradeMonitor");
	if (!c) return;
	hook(c, "createNetworkRelayDeviceMonitor", ^id(IMP was, SEL s) { return ^id(id self) { return nil; }; });
	hook(c, "_updateCompanionLinkPreferenceToAWDLforBTUUID:", ^id(IMP was, SEL s) { return ^(id self, id bt) {}; });
}

// The Watch's installd, which takes the Watch app the iPhone sends: one signed ad hoc too (built without a developer's
// profile), as x86sim install and a simulator do
static void hook_installer(void) {
	Class c = objc_getClass("MICodeSigningVerifier");
	hook(c, "initWithBundle:", ^id(IMP was, SEL s) { return ^id(id self, id bundle) {
		id r = ((id (*)(id, SEL, id))was)(self, s, bundle);
		if (r) MSG(void, id, SEL, BOOL)(r, sel_getUid("setAllowAdhocSigning:"), YES);
		return r;
	}; });
}

// ---- NanoRegistry: pairWithSimulator:'s steps, in nanoregistryd ----

static id daemon_;  // NRPairingDaemon
static BOOL pairing; // it is about to pair the two, and to start again then

// nanoregistryd's mark in the pair's folder that its registry is loaded. A daemon that reads the registry a moment earlier
// gets one without the Watch and keeps it: the others wait for the mark before they start (main() has not run yet).
static NSString* ready_mark(void) { return [@(getenv("X86SIM_PAIR_DIR")) stringByAppendingPathComponent:@"ready"]; }

static void wait_ready(void) {
	static const char* const readers[] = { "wcd", "appconduitd", "pairedsyncd", "companionappd", "nanoprefsyncd", "nanotimekitd", "nanotimekitcompaniond" };
	size_t n = 0;
	while (n < sizeof readers / sizeof *readers && strcmp(getprogname(), readers[n])) n++;
	if (n == sizeof readers / sizeof *readers) return; // (iOS starts with some of the rest: not held up)
	for (int i = 0; i < 250 && access(ready_mark().fileSystemRepresentation, F_OK); i++) usleep(100000);
}

static id prop_diff(id value) {
	id v = MSG(id, id, SEL, id)(fresh(objc_getClass("NRDevicePropertyDiff")), sel_getUid("initWithValue:"), value);
	return MSG(id, id, SEL, id, unsigned long)(fresh(objc_getClass("NRDevicePropertyDiffType")), sel_getUid("initWithDiff:andChangeType:"), v, 1);
}

// props (by the names of NanoRegistry's constants) into the registry's device `uuid`; add: it is new
static void set_props(NSUUID* uuid, NSDictionary* props, BOOL add, dispatch_block_t then) {
	NSMutableDictionary* d = [NSMutableDictionary new];
	for (NSString* k in props) d[constant(k.UTF8String)] = prop_diff(props[k]);
	id dev = MSG(id, id, SEL, id)(fresh(objc_getClass("NRDeviceDiff")), sel_getUid("initWithDiffPropertyDiffs:"), d);
	id type = MSG(id, id, SEL, id, unsigned long)(fresh(objc_getClass("NRDeviceDiffType")), sel_getUid("initWithDiff:andChangeType:"), dev, add ? 0 : 1);
	id all_ = MSG(id, id, SEL, id)(fresh(objc_getClass("NRDeviceCollectionDiff")), sel_getUid("initWithDeviceCollectionDiffDeviceDiffs:"), @{ uuid: type });
	MSG(void, id, SEL, id)(daemon_, sel_getUid("grabRegistryWithWriteBlockAsync:"), ^id(id collection, id secure) {
		// (into the write's own collection: another one's change made at that moment would undo one made in the daemon's)
		@try { MSG(void, id, SEL, id)(collection, sel_getUid("applyDiff:"), all_); } @catch (NSException* e) { LOG(@"applyDiff: %@", e); }
		LOG(@"registry: %@ %@", props.allKeys, uuid);
		dispatch_async(dispatch_get_global_queue(0, 0), then);
		return nil;
	});
}

static NSString* mac_of(NSUUID* u) {
	uuid_t b;
	[u getUUIDBytes:b];
	return [NSString stringWithFormat:@"%02X:%02X:%02X:%02X:%02X:%02X", (b[0] & 0xfc) | 2, b[1], b[12], b[13], b[14], b[15]];
}

static void pair_registry(void) {
	NSUUID* u = [[NSUUID alloc] initWithUUIDString:peer[@"uuid"]];
	id col = MSG(id, id, SEL)(daemon_, sel_getUid("collection"));
	id known = MSG(id, id, SEL, id)(col, sel_getUid("objectForKeyedSubscript:"), u);
	if (known && MSG(BOOL, id, SEL)(known, sel_getUid("isPaired"))) { LOG(@"paired already"); pairing = NO; return; }
	set_props(u, @{ @"NRDevicePropertyAdvertisedName": peer[@"name"], @"NRDevicePropertyPairingID": u, @"_NRDevicePropertyBluetoothIdentifier": u, @"_NRDevicePropertyPairingStatusBluetoothPaired": @YES,
		// (a device without one is unpaired when the daemon starts next; made up, a private one)
		@"NRDevicePropertyBluetoothMACAddress": mac_of(u),
		// (what the peer's own properties say later; without them it is "not compatible", and no client sees it)
		@"NRDevicePropertyPairingCompatibilityVersion": peer[@"pcv"], @"NRDevicePropertyMinPairingCompatibilityVersion": peer[@"pcvmin"], @"NRDevicePropertyMaxPairingCompatibilityVersion": peer[@"pcvmax"],
		@"NRDevicePropertySystemVersion": peer[@"os"], @"NRDevicePropertySystemBuildVersion": peer[@"build"], @"NRDevicePropertyProductType": peer[@"model"] }, YES, ^{
		// (the pair's own data: what createLocalPairingStore: makes)
		NSString* store = [@"/var/mobile/Library/DeviceRegistry/" stringByAppendingString:u.UUIDString];
		[NSFileManager.defaultManager createDirectoryAtPath:store withIntermediateDirectories:YES attributes:nil error:nil];
		set_props(u, @{ @"NRDevicePropertyLocalPairingDataStorePath": store, @"_NRDevicePropertyNetworkRelayIdentifier": u }, NO, ^{
			MSG(void, id, SEL, id)(daemon_, sel_getUid("grabRegistryWithWriteBlockAsync:"), ^id(id c, id secure) {
				@try { MSG(void, id, SEL, id)(c, sel_getUid("setActiveDeviceID:"), u); } @catch (NSException* e) { LOG(@"setActiveDeviceID: %@", e); }
				LOG(@"active");
				dispatch_async(dispatch_get_global_queue(0, 0), ^{
					set_props(u, @{ @"NRDevicePropertyIsPaired": @YES, @"NRDevicePropertyPairedDate": NSDate.date, @"NRDevicePropertyIsSetup": @YES, @"NRDevicePropertyIsSecurePaired": @YES,
						// (the steps of the Watch app's setup as passed: activation, Apple Account, app choice, Apple Pay. The first sync stops at them)
						@"NRDevicePropertyWatchBuddyStage": @15 }, NO, ^{
						LOG(@"paired");
						// (it opens the services its properties go through only when it starts with a paired device; launchd starts it again)
						dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 3 * NSEC_PER_SEC), dispatch_get_global_queue(0, 0), ^{ exit(0); });
					});
				});
				return nil;
			});
		});
	});
}

// this device's pairing versions, for the peer
static void say_versions(void) {
	id v = MSG(id, id, SEL)((id)objc_getClass("NRPairingCompatibilityVersionInfo"), sel_getUid("systemVersions"));
	long (^n)(const char*) = ^(const char* s) { return MSG(long, id, SEL)(v, sel_getUid(s)); };
	versions = @{ @"t": @"hello", @"pcv": @(n("pairingCompatibilityVersion")), @"pcvmin": @(n("minPairingCompatibilityVersion")), @"pcvmax": @(n("maxPairingCompatibilityVersion")) };
	LOG(@"%@", versions);
	frame(versions);
}

// once the daemon runs and the launcher named the peer, with its versions
static void pair_once(void) {
	static dispatch_once_t once;
	if (daemon_ && peer[@"pcv"]) dispatch_once(&once, ^{ pairing = YES; dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 3 * NSEC_PER_SEC), dispatch_get_global_queue(0, 0), ^{
#if !TARGET_OS_WATCH
		// (some time after its start an iPhone's daemon looks for this mark: a registry without it came out of a backup, and
		// its devices are unpaired. Then it puts the mark there: the registry is ours from there on.)
		while (access("/var/mobile/Library/DeviceRegistry.dontBackUp/deleteMeToUnpair2", F_OK)) usleep(500000);
#endif
		pair_registry();
	}); });
}

static void hook_registry(void) {
	Class c = objc_getClass("NRPairingDaemon");
	if (!c) return;
	hook(c, "initializeAllIDSChannelsBlock:", ^id(IMP was, SEL s) { return ^(id self, id b) {
		LOG(@"NRPairingDaemon %@", self);
		daemon_ = self;
		say_versions();
		((void (*)(id, SEL, id))was)(self, s, b);
		pair_once();
		dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC), dispatch_get_global_queue(0, 0), ^{ if (!pairing) [NSData.data writeToFile:ready_mark() atomically:NO]; });
	}; });
}

// ---- the launcher's frames ----

static void* serve(void* a) {
	int s = (int)(intptr_t)a;
	for (;;) @autoreleasepool {
		int c = accept(s, NULL, NULL);
		if (c < 0) { usleep(100000); continue; }
		int one = 1;
		setsockopt(c, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof one);
		pthread_mutex_lock(&lock);
		peer_fd = c;
		NSMutableArray<NSData*>* first = [NSMutableArray new];
		for (NSString* n in open_) [first addObject:framed(@{ @"t": @"svc", @"s": n })];
		if (versions) [first addObject:framed(versions)];
		[first addObjectsFromArray:waiting];
		for (NSData* f in first) all(c, (void*)f.bytes, f.length, YES);
		[waiting removeAllObjects];
		pthread_mutex_unlock(&lock);
		uint32_t n;
		while (all(c, &n, 4, NO) && n < 256u << 20) @autoreleasepool {
			NSMutableData* b = [NSMutableData dataWithLength:n];
			if (!all(c, b.mutableBytes, n, NO)) break;
			NSDictionary* f = [NSPropertyListSerialization propertyListWithData:b options:0 format:NULL error:nil];
			NSString* t = f[@"t"];
			if ([t isEqual:@"peer"]) {
				peer = f; up = [f[@"up"] boolValue];
				LOG(@"peer %@", f);
				pair_once();
				tell_devices();
			} else if ([t isEqual:@"msg"]) incoming(f);
			else if ([t isEqual:@"sock"]) stream_in(f);
			else if ([t isEqual:@"ack"] && services[f[@"s"]]) {
				id sv = services[f[@"s"]];
				on_ids(^{ MSG(void, id, SEL, id, id, id, id)(sv, sel_getUid("connection:identifier:fromURI:hasBeenDeliveredWithContext:"), nil, f[@"id"], uri(), context(f[@"s"], @{ @"sub": f[@"sub"] }, YES)); });
			}
		}
		LOG(@"the launcher went away");
		pthread_mutex_lock(&lock); peer_fd = -1; pthread_mutex_unlock(&lock);
		close(c);
		up = NO;
		tell_devices();
	}
	return NULL;
}

__attribute__((constructor)) static void simpair_init(void) {
	@autoreleasepool {
		const char* dir = getenv("X86SIM_PAIR_DIR");
		if (!dir) return;
		waiting = [NSMutableArray new];
		services = [NSMutableDictionary new];
		open_ = [NSMutableSet new];
		streams = [NSMutableDictionary new];
		NSString* base = [NSString stringWithFormat:@"%s/%s-%d", dir, getprogname(), getpid()];
		logf_ = fopen([base stringByAppendingString:@".log"].UTF8String, "w");
		if (!strcmp(getprogname(), "installd")) {
			hook_installer();
			return;
		}
		if (!strcmp(getprogname(), "nanoregistryd")) unlink(ready_mark().fileSystemRepresentation);
		else wait_ready();
		peer = [NSDictionary dictionaryWithContentsOfFile:[@(dir) stringByAppendingPathComponent:@"peer.plist"]];
		up = [peer[@"up"] boolValue];
		hook_ids();
		hook_registry();
		hook_sockets();
		hook_apps();
		hook_sync();
		struct sockaddr_un a = { .sun_family = AF_UNIX };
		strlcpy(a.sun_path, [base stringByAppendingString:@".sock"].UTF8String, sizeof a.sun_path);
		int s = socket(AF_UNIX, SOCK_STREAM, 0);
		unlink(a.sun_path);
		if (s < 0 || bind(s, (struct sockaddr*)&a, sizeof a) || listen(s, 2)) { LOG(@"%s: %s", a.sun_path, strerror(errno)); return; }
		chmod(a.sun_path, 0777);
		pthread_t t;
		pthread_create(&t, NULL, serve, (void*)(intptr_t)s);
		LOG(@"loaded in %s, peer %@", getprogname(), peer[@"uuid"]);
	}
}
