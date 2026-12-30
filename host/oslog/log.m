// x86Sim: /usr/bin/log of a retail device, whose firmware has none (core retail/guest.rs puts it there; `x86sim log
// stream` / `log show` run it where they run the runtime's log on a simulator). Apple's log is a client of LoggingSupport:
// logd's local store (OSLogEventStore; entitlement com.apple.private.logging.diagnostic) and, live, diagnosticd. So is this,
// from the store alone, for the options core passes (LogQuery::args):
// stream | show, --level info|debug (stream), --info and --debug (show), --last 30s|5m|2h|1d|boot (show), --predicate
// (NSPredicate on the events, as log takes it) and --style default|compact|json|ndjson|syslog, each printed as log prints it.
// The texts of the system's libraries come from /private/var/db/uuidtext/dsc (core retail/uuidtext.rs).
#import <Foundation/Foundation.h>
#include <dlfcn.h>
#include <objc/message.h>
#include <objc/runtime.h>
#include <sys/sysctl.h>
#include <signal.h>

#define MSG(ret, ...) ((ret(*)(__VA_ARGS__))objc_msgSend)

// os_log_type_t; the activity stream's info and debug flags (libsystem_trace)
enum { LT_INFO = 0x01, LT_DEBUG = 0x02, LT_ERROR = 0x10, LT_FAULT = 0x11, F_DEBUG = 0x20, F_INFO = 0x100 };

static NSString* lgType(unsigned long long t) {
	return t == LT_INFO ? @"Info" : t == LT_DEBUG ? @"Debug" : t == LT_ERROR ? @"Error" : t == LT_FAULT ? @"Fault" : @"Default";
}

static const char* lgShort(unsigned long long t) {
	return t == LT_INFO ? "I" : t == LT_DEBUG ? "Db" : t == LT_ERROR ? "E" : t == LT_FAULT ? "F" : "Df";
}

static NSString* lgStr(id e, const char* sel) {
	id v = MSG(id, id, SEL)(e, sel_getUid(sel));
	return [v isKindOfClass:NSString.class] ? v : v ? [v description] : @"";
}

static unsigned long long lgNum(id e, const char* sel) {
	return MSG(unsigned long long, id, SEL)(e, sel_getUid(sel));
}

static NSDateFormatter* lgFormatter(NSString* f) {
	NSDateFormatter* d = [NSDateFormatter new];
	d.locale = [NSLocale localeWithLocaleIdentifier:@"en_US_POSIX"];
	d.dateFormat = f;
	return d;
}

static void lgPrint(id e, NSString* style, BOOL* first) {
	if (![lgStr(e, "composedMessage") length]) return; // (events with no message: loss, timesync)
	static NSDateFormatter *full, *ms;
	if (!full) full = lgFormatter(@"yyyy-MM-dd HH:mm:ss.SSSSSSZ"), ms = lgFormatter(@"yyyy-MM-dd HH:mm:ss.SSS");
	NSDate* date = MSG(id, id, SEL)(e, sel_getUid("date"));
	unsigned long long type = lgNum(e, "logType"), tid = lgNum(e, "threadIdentifier"), act = lgNum(e, "activityIdentifier");
	int pid = MSG(int, id, SEL)(e, sel_getUid("processIdentifier"));
	NSString *proc = lgStr(e, "process"), *sub = lgStr(e, "subsystem"), *cat = lgStr(e, "category"), *msg = lgStr(e, "composedMessage");
	NSString* sender = lgStr(e, "senderImagePath").lastPathComponent;
	NSString* tag = sub.length ? [NSString stringWithFormat:@"[%@:%@] ", sub, cat] : @"";
	NSString* line;
	if ([style isEqual:@"json"] || [style isEqual:@"ndjson"]) {
		NSDictionary* j = @{ @"timestamp": [full stringFromDate:date], @"processImagePath": lgStr(e, "processImagePath"), @"processID": @(pid),
			@"threadID": @(tid), @"activityIdentifier": @(act), @"messageType": lgType(type), @"eventType": @"logEvent",
			@"subsystem": sub, @"category": cat, @"senderImagePath": lgStr(e, "senderImagePath"), @"formatString": lgStr(e, "formatString"),
			@"processImageUUID": lgStr(e, "processImageUUID"), @"senderImageUUID": lgStr(e, "senderImageUUID"), @"bootUUID": lgStr(e, "bootUUID"),
			@"traceID": @(lgNum(e, "traceIdentifier")), @"machTimestamp": @(lgNum(e, "machContinuousTimestamp")), @"eventMessage": msg };
		NSJSONWritingOptions o = NSJSONWritingSortedKeys | ([style isEqual:@"json"] ? NSJSONWritingPrettyPrinted : 0);
		line = [[NSString alloc] initWithData:[NSJSONSerialization dataWithJSONObject:j options:o error:nil] encoding:NSUTF8StringEncoding];
		if ([style isEqual:@"json"]) line = [(*first ? @"[" : @",") stringByAppendingString:line];
	} else if ([style isEqual:@"compact"]) {
		line = [NSString stringWithFormat:@"%@ %-2s %@[%d:%llx] %@%@", [ms stringFromDate:date], lgShort(type), proc, pid, tid, tag, msg];
	} else if ([style isEqual:@"syslog"]) {
		line = [NSString stringWithFormat:@"%@  localhost %@[%d]: (%@) %@%@", [full stringFromDate:date], proc, pid, sender, tag, msg];
	} else {
		line = [NSString stringWithFormat:@"%@ 0x%-8llx %-11@ 0x%-17llx %-6d %-4llu %@: (%@) %@%@", [full stringFromDate:date], tid,
			lgType(type), act, pid, lgNum(e, "timeToLive"), proc, sender, tag, msg];
	}
	*first = NO;
	printf("%s\n", line.UTF8String);
	fflush(stdout);
}

static void lgHeader(NSString* style, NSString* pred) {
	if (pred.length && ([style isEqual:@"default"] || [style isEqual:@"compact"])) printf("Filtering the log data using \"%s\"\n", pred.UTF8String);
	if ([style isEqual:@"default"]) printf("Timestamp                       Thread     Type        Activity             PID    TTL  \n");
	if ([style isEqual:@"compact"]) printf("Timestamp               Ty Process[PID:TID]\n");
	fflush(stdout);
}

// --last: 30s, 5m, 2h, 1d, or boot
static NSDate* lgSince(const char* last) {
	if (!strcmp(last, "boot")) {
		struct timeval tv;
		size_t n = sizeof tv;
		return sysctlbyname("kern.boottime", &tv, &n, NULL, 0) == 0 ? [NSDate dateWithTimeIntervalSince1970:tv.tv_sec] : [NSDate distantPast];
	}
	char unit = 's';
	double v = 0;
	sscanf(last, "%lf%c", &v, &unit);
	double k = unit == 'm' ? 60 : unit == 'h' ? 3600 : unit == 'd' ? 86400 : 1;
	return [NSDate dateWithTimeIntervalSinceNow:-v * k];
}

int main(int argc, char** argv) {
	@autoreleasepool {
		dlopen("/System/Library/PrivateFrameworks/LoggingSupport.framework/LoggingSupport", RTLD_NOW);
		BOOL show = argc > 1 && !strcmp(argv[1], "show");
		if (argc < 2 || (!show && strcmp(argv[1], "stream"))) {
			fprintf(stderr, "usage: log stream|show [--level info|debug] [--info] [--debug] [--last T] [--style S] [--predicate P]\n");
			return 64;
		}
		NSString *style = @"default", *pred = nil;
		const char* last = "10m";
		unsigned long long flags = 0;
		for (int i = 2; i < argc; i++) {
			const char* a = argv[i];
			const char* v = i + 1 < argc ? argv[i + 1] : "";
			if (!strcmp(a, "--style")) style = @(v), i++;
			else if (!strcmp(a, "--predicate")) pred = @(v), i++;
			else if (!strcmp(a, "--last")) last = v, i++;
			else if (!strcmp(a, "--level")) flags |= !strcmp(v, "debug") ? F_INFO | F_DEBUG : !strcmp(v, "info") ? F_INFO : 0, i++;
			else if (!strcmp(a, "--info")) flags |= F_INFO;
			else if (!strcmp(a, "--debug")) flags |= F_DEBUG;
		}
		NSPredicate* filter = nil;
		if (pred.length) {
			@try { filter = [NSPredicate predicateWithFormat:pred]; } @catch (NSException* x) {
				fprintf(stderr, "log: bad predicate: %s\n", x.reason.UTF8String);
				return 64;
			}
		}
		lgHeader(style, pred);
		__block BOOL first = YES;
		__block NSString* failed = nil;
		// One reading of logd's store from a date to now. Live, readings overlap, as a message may reach the store after a
		// later one: those of the reading before are not printed again
		__block NSSet* before = nil;
		void (^since)(NSDate*) = ^(NSDate* from) {
			dispatch_semaphore_t done = dispatch_semaphore_create(0);
			__block id stream = nil;
			id store = MSG(id, id, SEL)(NSClassFromString(@"OSLogEventStore"), sel_getUid("localStore"));
			MSG(void, id, SEL, id)(store, sel_getUid("prepareWithCompletionHandler:"), ^(id source, NSError* err) {
				if (!source) { failed = err.description ?: @"no source"; dispatch_semaphore_signal(done); return; }
				stream = MSG(id, id, SEL, id)([NSClassFromString(@"OSLogEventStream") alloc], sel_getUid("initWithSource:"), source);
				MSG(void, id, SEL, unsigned long long)(stream, sel_getUid("setFlags:"), flags);
				if (filter) MSG(void, id, SEL, id)(stream, sel_getUid("setFilterPredicate:"), filter);
				NSMutableSet* now = show ? nil : [NSMutableSet set];
				MSG(void, id, SEL, id)(stream, sel_getUid("setEventHandler:"), ^(id e) {
					NSString* key = show ? nil : [NSString stringWithFormat:@"%llu %llu", lgNum(e, "machContinuousTimestamp"), lgNum(e, "threadIdentifier")];
					if (key) [now addObject:key];
					if (!key || (before && ![before containsObject:key])) lgPrint(e, style, &first);
				});
				MSG(void, id, SEL, id)(stream, sel_getUid("setInvalidationHandler:"), ^(unsigned reason, id position) {
					before = now;
					dispatch_semaphore_signal(done);
				});
				MSG(void, id, SEL, id, id)(stream, sel_getUid("activateStreamFromDate:toDate:"), from, [NSDate date]);
			});
			dispatch_semaphore_wait(done, DISPATCH_TIME_FOREVER);
		};
		if (show) {
			since(lgSince(last));
		} else {
			// Until interrupted, as log stream (spawn's interrupt is SIGINT). Apple's asks diagnosticd for the messages as they
			// come, which passes on none under ikernel: the store is read again and again instead, half a second behind.
			signal(SIGINT, SIG_IGN);
			signal(SIGTERM, SIG_IGN);
			static volatile BOOL stop;
			dispatch_source_t sig[2];
			int sigs[2] = { SIGINT, SIGTERM };
			for (int i = 0; i < 2; i++) {
				sig[i] = dispatch_source_create(DISPATCH_SOURCE_TYPE_SIGNAL, sigs[i], 0, dispatch_get_global_queue(0, 0));
				dispatch_source_set_event_handler(sig[i], ^{ stop = YES; });
				dispatch_resume(sig[i]);
			}
			while (!stop && !failed) {
				@autoreleasepool {
					since([NSDate dateWithTimeIntervalSinceNow:-3]);
				}
				usleep(500000);
			}
		}
		if ([style isEqual:@"json"]) printf(first ? "[]\n" : "]\n");
		if (failed) {
			fprintf(stderr, "log: %s\n", failed.UTF8String);
			return 1;
		}
		return 0;
	}
}
