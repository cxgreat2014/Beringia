// SPDX-License-Identifier: GPL-2.0-only
// vdisplay [--go FILE] WIDTH HEIGHT: a second, virtual display that WindowServer composes like any display, placed to
// the right of the main one; prints its display number and stays until SIGTERM. A test tool for the seamless-windows
// plan (a second display that stands for the Windows desktop, macOS's own window dragging between displays): never in
// a customer image as it is.
//
// CoreGraphics' CGVirtualDisplay (macOS 25A353, ghidra-dump CoreGraphics/index.txt: CGVirtualDisplayDescriptor
// setName/setMaxPixelsWide/setMaxPixelsHigh/setSizeInMillimeters/setVendorID/setProductID/setSerialNum/setQueue,
// CGVirtualDisplay initWithDescriptor:/applySettings:/displayID, CGVirtualDisplaySettings setModes:/setHiDPI:,
// CGVirtualDisplayMode initWithWidth:height:refreshRate:) is private: its interface is declared here.
#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#include <signal.h>
#include <unistd.h>

@interface CGVirtualDisplayDescriptor : NSObject
@property (retain, nonatomic) NSString *name;
@property (nonatomic) unsigned int maxPixelsWide, maxPixelsHigh, vendorID, productID, serialNum;
@property (nonatomic) CGSize sizeInMillimeters;
@property (retain, nonatomic) dispatch_queue_t queue;
@end
@interface CGVirtualDisplayMode : NSObject
- (instancetype)initWithWidth:(unsigned int)w height:(unsigned int)h refreshRate:(double)r;
@end
@interface CGVirtualDisplaySettings : NSObject
@property (retain, nonatomic) NSArray *modes;
@property (nonatomic) unsigned int hiDPI;
@end
@interface CGVirtualDisplay : NSObject
- (instancetype)initWithDescriptor:(CGVirtualDisplayDescriptor *)d;
- (BOOL)applySettings:(CGVirtualDisplaySettings *)s;
@property (readonly, nonatomic) unsigned int displayID;
@end

static void print_displays(const char *when)
{
	CGDirectDisplayID ids[8];
	uint32_t n = 0;
	CGGetActiveDisplayList(8, ids, &n);
	printf("vdisplay: %s: %u active displays:", when, n);
	for (uint32_t i = 0; i < n; i++) {
		CGRect b = CGDisplayBounds(ids[i]);
		printf(" 0x%x %gx%g@%g,%g%s", ids[i], b.size.width, b.size.height, b.origin.x, b.origin.y,
		       CGDisplayIsMain(ids[i]) ? " (main)" : "");
	}
	printf("\n");
	fflush(stdout);
}

int main(int argc, char **argv)
{
	@autoreleasepool {
		const char *go = NULL;
		if (argc >= 3 && !strcmp(argv[1], "--go")) {
			go = argv[2];
			argv += 2;
			argc -= 2;
		}
		if (argc != 3) {
			fprintf(stderr, "usage: vdisplay [--go FILE] WIDTH HEIGHT\n");
			return 2;
		}
		unsigned w = (unsigned)atoi(argv[1]), h = (unsigned)atoi(argv[2]);
		if (go)
			while (access(go, F_OK) != 0)
				sleep(1);
		[NSApplication sharedApplication];   // a window server connection, as an application has
		print_displays("before");
		CGVirtualDisplayDescriptor *d = [[NSClassFromString(@"CGVirtualDisplayDescriptor") alloc] init];
		d.name = @"Beringia Windows desktop";
		d.maxPixelsWide = w;
		d.maxPixelsHigh = h;
		d.sizeInMillimeters = CGSizeMake(w * 0.2646, h * 0.2646);   // 96 dpi, as Windows' 100 %
		d.vendorID = 0x4252;  // 'BR'
		d.productID = 1;
		d.serialNum = 1;
		d.queue = dispatch_get_main_queue();
		CGVirtualDisplay *vd = [[NSClassFromString(@"CGVirtualDisplay") alloc] initWithDescriptor:d];
		if (!vd) {
			printf("vdisplay: initWithDescriptor: nil\n");
			return 1;
		}
		CGVirtualDisplaySettings *s = [[NSClassFromString(@"CGVirtualDisplaySettings") alloc] init];
		s.hiDPI = 0;
		s.modes = @[ [[NSClassFromString(@"CGVirtualDisplayMode") alloc] initWithWidth:w height:h refreshRate:60] ];
		BOOL ok = [vd applySettings:s];
		printf("vdisplay: display 0x%x, applySettings %d\n", vd.displayID, ok);
		// to the right of the main display, top edges aligned
		CGDisplayConfigRef cfg;
		if (CGBeginDisplayConfiguration(&cfg) == kCGErrorSuccess) {
			CGRect m = CGDisplayBounds(CGMainDisplayID());
			CGConfigureDisplayOrigin(cfg, vd.displayID, (int32_t)(m.origin.x + m.size.width), (int32_t)m.origin.y);
			printf("vdisplay: place it: %d\n", CGCompleteDisplayConfiguration(cfg, kCGConfigureForSession));
		}
		sleep(1);
		print_displays("after");
		signal(SIGTERM, SIG_DFL);
		dispatch_main();
	}
}
