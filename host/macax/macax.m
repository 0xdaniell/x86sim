// x86Sim: a retail Mac's screen as accessibility elements, for core ax.rs (docs/protocols/SIMAX.md, "A Mac").
// On macOS a program may read every app's elements (AXUIElement), so this one agent of the user's session answers for the
// whole screen where simax answers in each app: the app in front (its menus and windows), what lies above it (dialogs,
// notifications), the Dock and the menu bar's extras. One JSON line in, one out, on simax's kind of socket.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>

extern AXError _AXUIElementGetWindow(AXUIElementRef, CGWindowID*);

static NSMutableDictionary<id, NSString*>* oids;  // element -> oid: the same one for as long as this program runs
static NSMutableDictionary<NSString*, id>* elements;

static NSString* oidOf(id el) {
	NSString* o = oids[el];
	if (o) return o;
	if (oids.count > 50000) { [oids removeAllObjects]; [elements removeAllObjects]; }
	static unsigned long next;
	o = [NSString stringWithFormat:@"ax%lu", ++next];
	CFDictionarySetValue((__bridge CFMutableDictionaryRef)oids, (__bridge CFTypeRef)el, (__bridge CFTypeRef)o); // (an element cannot be copied, as setObject: does)
	elements[o] = el;
	return o;
}

static id attr(id el, NSString* name) {
	CFTypeRef v = NULL;
	return AXUIElementCopyAttributeValue((__bridge AXUIElementRef)el, (__bridge CFStringRef)name, &v) == kAXErrorSuccess ? CFBridgingRelease(v) : nil;
}
static BOOL setAttr(id el, NSString* name, id v) {
	return AXUIElementSetAttributeValue((__bridge AXUIElementRef)el, (__bridge CFStringRef)name, (__bridge CFTypeRef)v) == kAXErrorSuccess;
}
static BOOL perform(id el, NSString* action) {
	return AXUIElementPerformAction((__bridge AXUIElementRef)el, (__bridge CFStringRef)action) == kAXErrorSuccess;
}
static NSArray* actions(id el) {
	CFArrayRef a = NULL;
	return AXUIElementCopyActionNames((__bridge AXUIElementRef)el, &a) == kAXErrorSuccess ? CFBridgingRelease(a) : @[];
}

// What a walk asks each element for, in one message
static NSArray* names(void) {
	static NSArray* n;
	return n ?: (n = @[ @"AXRole", @"AXSubrole", @"AXTitle", @"AXDescription", @"AXValue", @"AXPosition", @"AXSize", @"AXEnabled", @"AXFocused",
		@"AXSelected", @"AXIdentifier", @"AXHelp", @"AXPlaceholderValue", @"AXTitleUIElement", @"AXChildren", @"AXMinimized", @"AXURL", @"AXRoleDescription" ]);
}
static NSDictionary* look(id el) {
	CFArrayRef a = NULL;
	if (AXUIElementCopyMultipleAttributeValues((__bridge AXUIElementRef)el, (__bridge CFArrayRef)names(), 0, &a) != kAXErrorSuccess) return nil;
	NSArray* v = CFBridgingRelease(a);
	NSMutableDictionary* d = [NSMutableDictionary new];
	for (NSUInteger i = 0; i < v.count; i++) {
		id x = v[i];
		// (an attribute an element has not comes as an AXValue holding the error)
		if (x == NSNull.null || (CFGetTypeID((__bridge CFTypeRef)x) == AXValueGetTypeID() && AXValueGetType((__bridge AXValueRef)x) == kAXValueTypeAXError)) continue;
		d[names()[i]] = x;
	}
	return d;
}

static NSString* text(id v) {
	if ([v isKindOfClass:NSAttributedString.class]) v = [v string];
	if ([v isKindOfClass:NSNumber.class]) v = [v stringValue];
	if ([v isKindOfClass:NSURL.class]) v = [v absoluteString];
	if (![v isKindOfClass:NSString.class]) return nil;
	v = [v stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
	return [v length] > 4000 ? [v substringToIndex:4000] : [v length] ? v : nil;
}
static CGRect frameOf(NSDictionary* d) {
	CGPoint p = CGPointZero;
	CGSize s = CGSizeZero;
	if (d[@"AXPosition"]) AXValueGetValue((__bridge AXValueRef)d[@"AXPosition"], kAXValueTypeCGPoint, &p);
	if (d[@"AXSize"]) AXValueGetValue((__bridge AXValueRef)d[@"AXSize"], kAXValueTypeCGSize, &s);
	return (CGRect){ p, s };
}
static NSArray* rect(CGRect r) { return @[ @(round(r.origin.x * 10) / 10), @(round(r.origin.y * 10) / 10), @(round(r.size.width * 10) / 10), @(round(r.size.height * 10) / 10) ]; }

// macOS's role as one of the launcher's (ax.rs TARGET_ROLES); nil: a container, or nothing to name
static NSString* roleOf(NSString* r, NSString* sub) {
	static NSDictionary* m;
	if (!m) m = @{ @"AXButton": @"button", @"AXPopUpButton": @"button", @"AXMenuButton": @"button", @"AXMenuBarItem": @"button", @"AXMenuItem": @"button",
		@"AXDisclosureTriangle": @"button", @"AXRadioButton": @"button", @"AXColorWell": @"button", @"AXCheckBox": @"switch", @"AXLink": @"link",
		@"AXTextField": @"textfield", @"AXTextArea": @"textfield", @"AXComboBox": @"textfield", @"AXStaticText": @"text", @"AXHeading": @"heading",
		@"AXImage": @"image", @"AXSlider": @"adjustable", @"AXIncrementor": @"adjustable", @"AXDateField": @"adjustable", @"AXTimeField": @"adjustable", @"AXDockItem": @"icon" };
	if ([sub isEqual:@"AXSearchField"]) return @"searchfield";
	if ([sub isEqual:@"AXTabButton"]) return @"tab";
	return m[r ?: @""];
}

typedef struct { CGRect screen; BOOL all; int left; CFAbsoluteTime until; } Limits; // screen: what shows of the part being walked
@interface Walk : NSObject
@property NSMutableArray* out;
@property NSMutableArray* windows;     // the answer's
@property NSArray* screen;             // its size and scale, for each window
@property NSArray* onScreen;           // CGWindowListCopyWindowInfo, front to back
@property pid_t pid;
@property NSString *app, *layer;       // of another app than the one in front
@end
@implementation Walk
@end

// The texts in an element that has no name itself (a link around its text, a row's cell)
static NSString* inner(id el, int depth) {
	NSMutableArray* t = [NSMutableArray new];
	for (id c in attr(el, @"AXChildren")) {
		NSString* s = text(attr(c, @"AXTitle")) ?: text(attr(c, @"AXDescription")) ?: ([attr(c, @"AXRole") isEqual:@"AXStaticText"] ? text(attr(c, @"AXValue")) : nil) ?: (depth ? inner(c, depth - 1) : nil);
		if (s) [t addObject:s];
		if (t.count == 6) break;
	}
	return t.count ? [t componentsJoinedByString:@", "] : nil;
}

// What lies over an element's middle: the owner of a window in front of its own, nil when a click reaches it
static NSString* over(Walk* w, id el, CGPoint at, CGWindowID own) {
	// (a window just opened is not in the list yet: nothing known)
	if (![[w.onScreen valueForKey:(id)kCGWindowNumber] containsObject:@(own)]) return nil;
	for (NSDictionary* i in w.onScreen) {
		CGWindowID n = [i[(id)kCGWindowNumber] unsignedIntValue];
		if (n == own) return nil;
		CGRect r;
		if ([i[(id)kCGWindowAlpha] doubleValue] < 0.05 || !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)i[(id)kCGWindowBounds], &r) || !CGRectContainsPoint(r, at)) continue;
		NSString* owner = i[(id)kCGWindowOwnerName] ?: @"?";
		// (the pointer, the Dock's and the notifications' whole-screen windows let clicks through)
		if ([i[(id)kCGWindowLayer] intValue] >= CGWindowLevelForKey(kCGCursorWindowLevelKey) || CGRectContainsRect(r, CGDisplayBounds(CGMainDisplayID()))) continue;
		CGWindowID real = 0;
		// (a popover's or menu's elements are in their window's tree, and in a window of their own)
		if ([i[(id)kCGWindowOwnerPID] intValue] == w.pid && _AXUIElementGetWindow((__bridge AXUIElementRef)el, &real) == kAXErrorSuccess && real == n) return nil;
		return owner;
	}
	return nil;
}

static void walk(Walk* w, id el, Limits* lim, NSString* in, NSUInteger win, CGWindowID wid, BOOL selected, int depth) {
	if (depth > 60 || lim->left <= 0 || CFAbsoluteTimeGetCurrent() > lim->until) return;
	NSDictionary* d = look(el);
	if (!d || [d[@"AXMinimized"] boolValue]) return;
	lim->left--;
	NSString *r = d[@"AXRole"], *sub = d[@"AXSubrole"];
	CGRect f = frameOf(d);
	if ([r isEqual:@"AXScrollBar"] || [r isEqual:@"AXSplitter"] || [r isEqual:@"AXGrowArea"] || [r isEqual:@"AXRuler"]) return;
	BOOL shows = CGRectIntersectsRect(f, lim->screen) && f.size.width >= 1 && f.size.height >= 1;
	if ([r isEqual:@"AXWindow"] || [r isEqual:@"AXSheet"]) {
		wid = 0;
		_AXUIElementGetWindow((__bridge AXUIElementRef)el, &wid);
		win = w.windows.count;
		in = text(d[@"AXTitle"]) ?: in;
		[w.windows addObject:@{ @"class": sub ?: r, @"frame": rect(f), @"key": @([attr(el, @"AXMain") boolValue]), @"level": @0, @"orient": @1, @"screen": w.screen }];
	}
	selected |= [d[@"AXSelected"] boolValue];
	NSString* role = roleOf(r, sub);
	NSString* value = text(d[@"AXValue"]);
	NSString* label = text(d[@"AXTitle"]) ?: text(d[@"AXDescription"]);
	NSArray* kids = d[@"AXChildren"];
	BOOL menu = [r isEqual:@"AXMenuBarItem"] || [r isEqual:@"AXMenuItem"];
	if (role) {
		BOOL field = [role hasSuffix:@"field"], plain = [role isEqual:@"text"] || [role isEqual:@"heading"];
		if (!label && plain) { label = value; value = nil; }
		if (!label && d[@"AXTitleUIElement"]) label = text(attr(d[@"AXTitleUIElement"], @"AXValue")) ?: text(attr(d[@"AXTitleUIElement"], @"AXTitle"));
		if (!label && field) label = text(d[@"AXPlaceholderValue"]);
		if (!label && ([role isEqual:@"button"] || [role isEqual:@"link"]) && !menu) label = inner(el, 2);
		// (a window's own buttons have no name: "close button")
		if (!label && [sub hasSuffix:@"Button"]) label = text(d[@"AXRoleDescription"]);
		if (!label && [r isEqual:@"AXDockItem"]) return; // (a separator)
		BOOL on = [value isEqual:@"1"];
		if ([r isEqual:@"AXRadioButton"]) { selected |= on; value = nil; }
		if ([r isEqual:@"AXDisclosureTriangle"]) value = on ? @"expanded" : @"collapsed";
		if ((label || value || field) && (shows || lim->all)) {
			NSMutableDictionary* e = [@{ @"oid": oidOf(el), @"role": role, @"frame": rect(f), @"win": @(win), @"depth": @(depth), @"class": sub ?: r } mutableCopy];
			if (label) e[@"label"] = label;
			if (value) e[@"value"] = value;
			if (text(d[@"AXIdentifier"])) e[@"id"] = d[@"AXIdentifier"];
			if (text(d[@"AXHelp"]) && ![text(d[@"AXHelp"]) isEqual:label]) e[@"hint"] = text(d[@"AXHelp"]);
			if ([role isEqual:@"link"] && text(d[@"AXURL"])) e[@"href"] = text(d[@"AXURL"]);
			if (d[@"AXEnabled"] && ![d[@"AXEnabled"] boolValue]) e[@"enabled"] = @NO;
			if (selected) e[@"selected"] = @YES;
			if ([d[@"AXFocused"] boolValue]) e[@"focused"] = @YES;
			if (in) e[@"in"] = in;
			if (w.app) e[@"app"] = w.app;
			if (w.layer) e[@"layer"] = w.layer;
			if (!shows) e[@"offscreen"] = @YES;
			else {
				CGRect v = CGRectIntersection(f, lim->screen);
				NSString* o = wid ? over(w, el, CGPointMake(CGRectGetMidX(v), CGRectGetMidY(v)), wid) : nil;
				if (o) { e[@"covered"] = @YES; e[@"under"] = o; }
			}
			[w.out addObject:e];
		}
		// a closed menu lists its items too, and has no size; a control's inside is itself
		if (menu && !(kids.count && frameOf(look(kids[0])).size.height > 0)) return;
		if (!menu && ![r isEqual:@"AXPopUpButton"] && ![r isEqual:@"AXMenuButton"] && ![r isEqual:@"AXComboBox"] && (label || !kids.count)) return;
	} else if (!shows && !lim->all && ![r isEqual:@"AXApplication"] && f.size.width > 0) {
		return; // (scrolled out of view, all of it)
	}
	if ([r isEqual:@"AXGroup"] || [r isEqual:@"AXToolbar"] || [r isEqual:@"AXList"] || [r isEqual:@"AXTabGroup"]) in = label ?: in;
	if (!lim->all && ([r isEqual:@"AXTable"] || [r isEqual:@"AXOutline"])) kids = attr(el, @"AXVisibleRows") ?: kids;
	if (![r isEqual:@"AXRow"] && ![r isEqual:@"AXCell"]) selected = NO;
	NSUInteger before = w.out.count;
	CGRect outer = lim->screen;
	if ([r isEqual:@"AXScrollArea"] || [r isEqual:@"AXWindow"]) lim->screen = CGRectIntersection(outer, f);
	for (id k in kids) walk(w, k, lim, in, win, wid, selected, depth + 1);
	lim->screen = outer;
	// something with a name of its own and nothing in it that has one (a view that draws itself)
	if (!role && shows && w.out.count == before && !kids.count && (label || value))
		[w.out addObject:[@{ @"oid": oidOf(el), @"role": @"element", @"label": label ?: value, @"frame": rect(f), @"win": @(win), @"depth": @(depth), @"class": sub ?: r ?: @"" } mutableCopy]];
}

static NSRunningApplication* front(void) {
	__block NSRunningApplication* a;
	dispatch_sync(dispatch_get_main_queue(), ^{ a = NSWorkspace.sharedWorkspace.frontmostApplication; });
	return a;
}
static id appElement(pid_t pid) {
	AXUIElementRef e = AXUIElementCreateApplication(pid);
	AXUIElementSetMessagingTimeout(e, 1.5);
	return CFBridgingRelease(e);
}

static NSMutableDictionary* info(NSRunningApplication* a) {
	CGRect s = CGDisplayBounds(CGMainDisplayID());
	__block double scale = 1;
	dispatch_sync(dispatch_get_main_queue(), ^{ scale = NSScreen.mainScreen.backingScaleFactor; });
	// (pid: whom to ask about an element, this program)
	return [@{ @"pid": @(getpid()), @"bundle": a.bundleIdentifier ?: @"", @"process": a.localizedName ?: @"", @"state": @"active", @"orient": @1,
		@"screen": @[ @(s.size.width), @(s.size.height), @(scale ?: 1) ], @"main_screen": @YES, @"windows": @[], @"trusted": @(AXIsProcessTrusted()) } mutableCopy];
}

static NSDictionary* tree(NSDictionary* q) {
	NSRunningApplication* a = front();
	NSMutableDictionary* r = info(a);
	Walk* w = [Walk new];
	w.out = [NSMutableArray new];
	w.windows = [NSMutableArray new];
	w.screen = r[@"screen"];
	w.onScreen = CFBridgingRelease(CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
	Limits lim = { CGDisplayBounds(CGMainDisplayID()), [q[@"all"] boolValue], 6000, CFAbsoluteTimeGetCurrent() + ([q[@"timeout"] doubleValue] ?: 5) - 0.5 };
	w.pid = a.processIdentifier;
	// the app in front may still be starting: it gets the time there is, and is not left out in silence
	id app = appElement(w.pid);
	AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)app, MAX(1.5, lim.until - CFAbsoluteTimeGetCurrent() - 0.7));
	if (!attr(app, @"AXRole")) {
		r[@"error"] = @"busy: the app did not answer in time";
		return r;
	}
	walk(w, app, &lim, nil, 0, 0, NO, 0);
	// other programs' windows above the app's: a dialog of the system's, a notification
	NSMutableOrderedSet* above = [NSMutableOrderedSet new];
	for (NSDictionary* i in w.onScreen) {
		int layer = [i[(id)kCGWindowLayer] intValue];
		pid_t pid = [i[(id)kCGWindowOwnerPID] intValue];
		if (layer < 0 || (layer == 0 && (pid == w.pid || !w.windows.count))) break; // (below 0: the desktop and its widgets)
		CGRect b = CGRectZero;
		CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)i[(id)kCGWindowBounds], &b);
		// (another app's own windows are in front for a moment while an app starts)
		if (layer == 0 && [NSRunningApplication runningApplicationWithProcessIdentifier:pid].activationPolicy == NSApplicationActivationPolicyRegular) continue;
		if (pid != w.pid && b.size.width > 40 && b.size.height > 40 && layer < CGWindowLevelForKey(kCGCursorWindowLevelKey)) [above addObject:@(pid)];
	}
	pid_t mine = w.pid;
	void (^other)(pid_t, NSString*, NSString*, NSString*) = ^(pid_t pid, NSString* bid, NSString* layer, NSString* part) {
		w.pid = pid;
		w.app = bid;
		w.layer = layer;
		Limits l = { lim.screen, lim.all, 1500, lim.until };
		id app = appElement(pid), root = part ? attr(app, part) : app;
		if (root) walk(w, root, &l, nil, w.windows.count, 0, NO, 0);
	};
	for (NSString* bid in @[ @"com.apple.dock", @"com.apple.MenuBarAgent", @"com.apple.Spotlight" ])
		for (NSRunningApplication* x in [NSRunningApplication runningApplicationsWithBundleIdentifier:bid]) {
			BOOL dock = [bid isEqual:@"com.apple.dock"];
			if (x.processIdentifier != mine) other(x.processIdentifier, bid, dock ? @"home" : @"status", dock ? nil : @"AXExtrasMenuBar");
			if (dock) [above removeObject:@(x.processIdentifier)];
		}
	for (NSNumber* pid in above) {
		NSRunningApplication* x = [NSRunningApplication runningApplicationWithProcessIdentifier:pid.intValue];
		if (x) other(pid.intValue, x.bundleIdentifier ?: x.localizedName ?: @"?", @"system", nil);
	}
	r[@"windows"] = w.windows;
	r[@"elements"] = w.out;
	return r;
}

// Who has the keyboard: the front app's focused element
static id focused(void) { return attr(appElement(front().processIdentifier), @"AXFocusedUIElement"); }

static NSDictionary* focus(void) {
	id el = focused();
	NSDictionary* d = el ? look(el) : nil;
	if (!d) return @{ @"focused": @NO };
	NSString *r = d[@"AXRole"], *sub = d[@"AXSubrole"], *role = roleOf(r, sub);
	BOOL field = [role hasSuffix:@"field"], secure = [sub isEqual:@"AXSecureTextField"];
	NSMutableDictionary* a = [@{ @"focused": @YES, @"oid": oidOf(el), @"class": sub ?: r ?: @"", @"text_input": @(field), @"frame": rect(frameOf(d)),
		@"kind": secure ? @"securefield" : [r isEqual:@"AXTextArea"] ? @"textview" : field ? role : @"other" } mutableCopy];
	NSMutableArray* inside = [NSMutableArray new];
	for (id p = attr(el, @"AXParent"); p && inside.count < 40; p = attr(p, @"AXParent")) [inside addObject:oidOf(p)];
	a[@"inside"] = inside;
	if (field && text(d[@"AXValue"])) a[@"value"] = text(d[@"AXValue"]);
	if (text(d[@"AXPlaceholderValue"])) a[@"placeholder"] = text(d[@"AXPlaceholderValue"]);
	if (text(d[@"AXTitle"]) ?: text(d[@"AXDescription"])) a[@"label"] = text(d[@"AXTitle"]) ?: text(d[@"AXDescription"]);
	if (text(d[@"AXIdentifier"])) a[@"id"] = d[@"AXIdentifier"];
	return a;
}

static NSDictionary* type(NSDictionary* q) {
	id el = focused();
	NSDictionary* d = el ? look(el) : nil;
	if (![roleOf(d[@"AXRole"], d[@"AXSubrole"]) hasSuffix:@"field"]) return @{ @"error": @"no focused text field" };
	NSString* t = [q[@"text"] description] ?: @"";
	if ([q[@"clear"] boolValue] && !setAttr(el, @"AXValue", @"")) return @{ @"error": @"the field does not take a value: type it as keys" };
	// (the selection, or the place of the cursor, becomes the text, as if it were pasted)
	if (t.length && !setAttr(el, @"AXSelectedText", t)) return @{ @"error": @"the field takes no text this way: type it as keys" };
	NSMutableDictionary* a = [@{ @"typed": @YES, @"field": d[@"AXSubrole"] ?: d[@"AXRole"], @"oid": oidOf(el) } mutableCopy];
	NSString* v = text(attr(el, @"AXValue"));
	if (v) a[@"value"] = v;
	return a;
}

static NSDictionary* control(id el) {
	NSDictionary* d = look(el);
	NSString* r = d[@"AXRole"];
	NSString* kind = [r isEqual:@"AXSlider"] ? @"slider" : [r isEqual:@"AXCheckBox"] ? @"switch" : [r isEqual:@"AXIncrementor"] ? @"stepper" : @"none";
	NSMutableDictionary* a = [@{ @"kind": kind, @"class": r ?: @"" } mutableCopy];
	id v = d[@"AXValue"], lo = attr(el, @"AXMinValue"), hi = attr(el, @"AXMaxValue");
	if ([kind isEqual:@"switch"]) { a[@"value"] = [v boolValue] ? @"on" : @"off"; a[@"values"] = @[ @"on", @"off" ]; }
	else if ([v isKindOfClass:NSNumber.class] || [v isKindOfClass:NSString.class]) a[@"value"] = v;
	if ([lo isKindOfClass:NSNumber.class]) a[@"min"] = lo;
	if ([hi isKindOfClass:NSNumber.class]) a[@"max"] = hi;
	return a;
}

static NSDictionary* setValue(id el, id want) {
	NSDictionary* was = control(el);
	NSString *kind = was[@"kind"], *s = [want isKindOfClass:NSArray.class] ? [[want firstObject] description] : [want description];
	BOOL ok;
	if ([kind isEqual:@"switch"]) {
		NSString* l = s.lowercaseString;
		if (![@[ @"on", @"off", @"1", @"0", @"true", @"false" ] containsObject:l]) return @{ @"error": @"a switch takes on or off" };
		BOOL on = [@[ @"on", @"1", @"true" ] containsObject:l];
		ok = on == [was[@"value"] isEqual:@"on"] || perform(el, @"AXPress");
	} else if ([kind isEqual:@"none"]) {
		ok = setAttr(el, @"AXValue", s ?: @"");
	} else {
		double v = s.doubleValue, lo = [was[@"min"] doubleValue], hi = was[@"max"] ? [was[@"max"] doubleValue] : 1;
		if ([s hasSuffix:@"%"]) v = lo + (hi - lo) * v / 100;
		if ([s hasPrefix:@"+"] || [s hasPrefix:@"-"]) v += [was[@"value"] doubleValue];
		ok = setAttr(el, @"AXValue", @(v));
	}
	if (!ok) return @{ @"error": @"the control does not take a value" };
	NSMutableDictionary* a = [control(el) mutableCopy];
	a[@"was"] = was[@"value"] ?: @"";
	return a;
}

// The scroll area in `el` whose bar can move: the largest, or with a point the smallest it is in (a settings pane is
// another program's view: what is at a point does not lead up to its scroll area)
static id scroller(id el, NSString* bar, const CGPoint* at, CGFloat* best, int depth) {
	id found = nil;
	if ([attr(el, @"AXRole") isEqual:@"AXScrollArea"]) {
		id b = attr(el, bar);
		CGRect f = frameOf(look(el));
		CGFloat size = f.size.width * f.size.height;
		if (b && [attr(b, @"AXEnabled") boolValue] && (at ? CGRectContainsPoint(f, *at) && (!*best || size < *best) : size > *best)) { *best = size; found = el; }
	}
	if (depth < 14) for (id k in attr(el, @"AXChildren")) found = scroller(k, bar, at, best, depth + 1) ?: found;
	return found;
}
static NSDictionary* scrollBy(NSString* dir, double amount, NSArray* at) {
	BOOL vertical = [dir isEqual:@"up"] || [dir isEqual:@"down"];
	NSString* name = vertical ? @"AXVerticalScrollBar" : @"AXHorizontalScrollBar";
	CGFloat best = 0;
	id app = appElement(front().processIdentifier), window = attr(app, @"AXFocusedWindow") ?: attr(app, @"AXMainWindow");
	BOOL there = [at isKindOfClass:NSArray.class] && at.count == 2;
	CGPoint p = there ? CGPointMake([at[0] doubleValue], [at[1] doubleValue]) : CGPointZero;
	id area = window ? scroller(window, name, there ? &p : NULL, &best, 0) : nil;
	if (!area) return @{ @"error": @"nothing that scrolls that way in the front window" };
	// what it shows and where: the bar's value is behind
	NSString* (^places)(void) = ^{
		NSMutableString* t = [NSMutableString new];
		for (id k in attr(area, @"AXChildren")) {
			if (t.length > 400) break;
			if (![attr(k, @"AXRole") isEqual:@"AXScrollBar"]) [t appendString:NSStringFromRect(frameOf(look(k)))];
		}
		return (NSString*)t;
	};
	NSString *was = places(), *now = was;
	CGRect f = frameOf(look(area));
	double page = vertical ? f.size.height : f.size.width;
	int by = (int)round(amount * page * ([dir isEqual:@"up"] || [dir isEqual:@"left"] ? 1 : -1));
	// a wheel's event over it: what a scroll bar set by its value leaves out (rows made while it scrolls)
	// (at its middle, else near its edge: a smaller scroll view in the middle would take it)
	for (int i = 0; i < 2 && [now isEqual:was]; i++) {
		CGEventRef e = CGEventCreateScrollWheelEvent(NULL, kCGScrollEventUnitPixel, 2, vertical ? by : 0, vertical ? 0 : by);
		CGEventSetLocation(e, i ? CGPointMake(CGRectGetMinX(f) + 12, CGRectGetMaxY(f) - 24) : CGPointMake(CGRectGetMidX(f), CGRectGetMidY(f)));
		CGEventPost(kCGHIDEventTap, e);
		CFRelease(e);
		for (int ms = 0; ms < 500 && [now isEqual:was]; ms += 50) { usleep(50000); now = places(); }
	}
	return @{ @"ok": @YES, @"moved": @((BOOL)![now isEqual:was]), @"view": @"AXScrollArea" };
}

static NSDictionary* act(id el, NSDictionary* q) {
	NSString* n = q[@"name"];
	NSDictionary* m = @{ @"increment": @"AXIncrement", @"decrement": @"AXDecrement", @"escape": @"AXCancel", @"scroll": @"AXScrollToVisible" };
	NSString* a = [n isEqual:@"custom"] ? q[@"custom"] : m[n ?: @""];
	if (![actions(el) containsObject:a ?: @""]) return @{ @"error": [NSString stringWithFormat:@"it has no such action; it has %@", [actions(el) componentsJoinedByString:@", "]] };
	NSMutableDictionary* r = [@{ @"ok": @(perform(el, a)), @"by": attr(el, @"AXRole") ?: @"" } mutableCopy];
	NSString* v = text(attr(el, @"AXValue"));
	if (v) r[@"value"] = v;
	return r;
}

// An app's elements as macOS gives them, for debugging
static void dump(id el, int depth, NSMutableArray* out) {
	NSDictionary* d = look(el);
	[out addObject:[NSString stringWithFormat:@"%*s%@/%@ %@ | %@ | %@ %@", depth, "", d[@"AXRole"], d[@"AXSubrole"] ?: @"", text(d[@"AXTitle"]) ?: @"", text(d[@"AXDescription"]) ?: @"", text(d[@"AXValue"]) ?: @"", NSStringFromRect(frameOf(d))]];
	if (depth < 40 && out.count < 3000) for (id k in d[@"AXChildren"]) dump(k, depth + 1, out);
}

static NSDictionary* answer(NSDictionary* q) {
	NSString* op = q[@"op"];
	if (!AXIsProcessTrusted()) return @{ @"error": @"macOS does not let macax read the screen (Accessibility)" };
	if ([op isEqual:@"tree"]) return tree(q);
	if ([op isEqual:@"info"]) return info(front());
	if ([op isEqual:@"focus"]) return focus();
	if ([op isEqual:@"probe"]) {
		NSMutableArray* out = [NSMutableArray new];
		for (NSRunningApplication* x in q[@"bundle"] ? [NSRunningApplication runningApplicationsWithBundleIdentifier:q[@"bundle"]] : @[ front() ]) {
			CFArrayRef n = NULL;
			AXUIElementCopyAttributeNames((__bridge AXUIElementRef)appElement(x.processIdentifier), &n);
			[out addObject:[(CFBridgingRelease(n) ?: @[]) componentsJoinedByString:@" "]];
			dump(appElement(x.processIdentifier), 0, out);
		}
		for (NSDictionary* i in CFBridgingRelease(CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly, kCGNullWindowID)))
			[out addObject:[NSString stringWithFormat:@"window %@ layer %@ pid %@ %@", i[(id)kCGWindowOwnerName], i[(id)kCGWindowLayer], i[(id)kCGWindowOwnerPID], [[i[(id)kCGWindowBounds] description] stringByReplacingOccurrencesOfString:@"\n" withString:@""]]];
		return @{ @"tree": out };
	}
	if ([op isEqual:@"type"]) return type(q);
	if ([op isEqual:@"scrollby"]) return scrollBy(q[@"dir"], [q[@"amount"] doubleValue] ?: 0.6, q[@"at"]);
	id el = elements[[q[@"oid"] description] ?: @""];
	if (!el || !attr(el, @"AXRole")) return @{ @"error": @"the element is gone" };
	if ([op isEqual:@"activate"]) return @{ @"ok": @(perform(el, @"AXPress")) };
	if ([op isEqual:@"scroll"]) return @{ @"ok": @(perform(el, @"AXScrollToVisible")) };
	if ([op isEqual:@"control"]) return control(el);
	if ([op isEqual:@"setvalue"]) return setValue(el, q[@"value"]);
	if ([op isEqual:@"action"]) return act(el, q);
	return @{ @"error": [NSString stringWithFormat:@"unknown op %@", op] };
}

static void serve(int s) {
	for (;;) {
		int c = accept(s, NULL, NULL);
		if (c < 0) { usleep(100000); continue; }
		int one = 1;
		setsockopt(c, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof one);
		FILE* f = fdopen(c, "r+");
		char* line = NULL;
		size_t cap = 0;
		while (f && getline(&line, &cap, f) > 0) @autoreleasepool {
			CFAbsoluteTime t = CFAbsoluteTimeGetCurrent();
			NSDictionary* q = [NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:line length:strlen(line)] options:0 error:nil];
			NSMutableDictionary* a;
			@try {
				a = [([q isKindOfClass:NSDictionary.class] ? answer(q) : @{ @"error": @"not a request" }) mutableCopy];
			} @catch (NSException* e) {
				a = [@{ @"error": [NSString stringWithFormat:@"macax: %@", e] } mutableCopy];
			}
			a[@"ms"] = @(round((CFAbsoluteTimeGetCurrent() - t) * 1000));
			NSData* out = [NSJSONSerialization dataWithJSONObject:a options:0 error:nil];
			fseek(f, 0, SEEK_CUR);
			fwrite(out.bytes, 1, out.length, f);
			fputc('\n', f);
			fflush(f);
		}
		free(line);
		if (f) fclose(f); else close(c);
	}
}

int main(void) {
	AXUIElementRef every = AXUIElementCreateSystemWide(); // (its limit is every element's)
	AXUIElementSetMessagingTimeout(every, 1.5);
	CFRelease(every);
	oids = CFBridgingRelease(CFDictionaryCreateMutable(NULL, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks));
	elements = [NSMutableDictionary new];
	NSString* base = [NSString stringWithFormat:@"%s/x86sim-ax-phone-%d", getenv("X86SIM_AX_DIR") ?: "/private/var/x86sim/ax", getpid()];
	struct sockaddr_un a = { .sun_family = AF_UNIX };
	strlcpy(a.sun_path, [base stringByAppendingString:@".sock"].fileSystemRepresentation, sizeof a.sun_path);
	int s = socket(AF_UNIX, SOCK_STREAM, 0);
	unlink(a.sun_path);
	if (s < 0 || bind(s, (struct sockaddr*)&a, sizeof a) || listen(s, 8)) { perror(a.sun_path); return 1; }
	chmod(a.sun_path, 0777);
	[@"macax" writeToFile:[base stringByAppendingString:@".fg"] atomically:NO encoding:NSUTF8StringEncoding error:nil];
	[NSThread detachNewThreadWithBlock:^{ serve(s); }];
	(void)NSWorkspace.sharedWorkspace;
	[NSRunLoop.mainRunLoop addPort:[NSPort port] forMode:NSDefaultRunLoopMode]; // (which app is in front comes by the run loop)
	[NSRunLoop.mainRunLoop run];
}
