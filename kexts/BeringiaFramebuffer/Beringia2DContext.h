// SPDX-License-Identifier: APSL-2.0
/*
 * Beringia2DContext.h - the type-2 ("2D") user client, an IOAccel2DContext2 subclass.
 *
 * WindowServer's type-2 IOServiceOpen reaches IOGraphicsAccelerator2::newUserClient (IOAF2 0x3e056,
 * dump full/all/IOAcceleratorFamily2/IOGraphicsAccelerator2__newUserClient.c) case 2: it calls the
 * accelerator's new2DContext (vtable slot 327, offset 0xa38) and then, when that returns non-NULL,
 * IOAccelContext2::init(context, NULL, task) (0x7658), attaches it and hands it back as the user
 * client.  Apple's own driver returns an AppleParavirt2DContext here:
 *
 *   full/all/AppleParavirtGPU/AppleParavirtAccelerator__new2DContext.c (APGPU 0x312e)
 *   full/all/AppleParavirtGPU/AppleParavirt2DContext__AppleParavirt2DContext__c58.c (APGPU 0xc58)
 *
 * so the object must *be* an IOAccel2DContext2, not a plain IOUserClient: IOAF2's own
 * set_surface/blit/finish/contextStart/contextStop and the whole IOAccelContext2 external-method
 * machinery run on it.  We therefore rebuild the three IOAF2 class prefixes from the KDK 25A349
 * binary and add only the slots Apple's subclass changes.
 *
 * ABI source (read-only, KDK 25A349 x86_64):
 *   $BERINGIA_KDK_EXTENSIONS/IOAcceleratorFamily2.kext/Contents/MacOS/IOAcceleratorFamily2
 *     __ZTV17IOAccel2DContext2  = 0x6b140, 368 slots (idx 0..367), vptr = +0x10
 *     __ZTV15IOAccelContext2    = 0x6d760, 360 slots
 *     __ZTV17IOAccelSubmitter2  = 0x729f0, 316 slots
 *   The slot contents below were read from those symbols through their relocation tables
 *   (tools/build/gen_ioaf2_aux.py's rows() method).  Method bodies are the Ghidra pseudocode in
 *   r0/scratchpad/ghidra-dump/full/all/IOAcceleratorFamily2/ (addresses cited per function).
 *
 * Class facts:
 *   IOUserClient                        idx 0..299   (KDK IOUserClient.h vtable; verified by
 *                                                   compiling a probe subclass, 300 slots)
 *   IOAccelSubmitter2 : IOUserClient    idx 300..315
 *   IOAccelContext2   : IOAccelSubmitter2 idx 316..359 (plus overrides of 18/184/185/193/206/
 *                                                   266/284?/286/291/292/296; see below)
 *   IOAccel2DContext2 : IOAccelContext2 idx 360..367
 *
 * Slots whose real vtable entry is non-external ("LOCAL"): IOAF2 compiles those inline member
 * bodies into every user (AppleParavirtGPU has its own copies at APGPU 0xcf8..0xd4e); they are
 * defined out of line in Beringia2DContext.cpp with the same bodies, cited there.
 *
 * AppleParavirt2DContext overrides (vtables_AppleParavirtGPU.txt, vtable 0x182a0):
 *   0,1 dtor 0xb42/0xb4c; 7 getMetaClass 0xb8c; 296 getTargetAndMethodForIndex 0xcb8;
 *   316 contextStart 0xc88; 317 contextStop 0xc9a; 352 getSurfaceReqBits 0xcca;
 *   356 allowsExclusiveMode 0xcdc; 360 blitCopy 0xcac; 361 blitFill 0xcb2.
 *   The 296/316/317/352/356 bodies are pass-throughs to the IOAccel2DContext2 vtable entries
 *   (they tail-jump through the base vtable), i.e. exactly what inheritance gives us; 360/361 are
 *   empty bodies (full/all/AppleParavirtGPU/AppleParavirt2DContext__blitCopy.c / __blitFill.c).
 *   Beringia2DContext reproduces the pair that has behaviour (360/361) and the metaclass identity
 *   (7); the rest is inherited unchanged.
 */
#ifndef _BERINGIA_2D_CONTEXT_H
#define _BERINGIA_2D_CONTEXT_H

#include <IOKit/IOUserClient.h>
#include <IOKit/IOService.h>
#include <IOKit/IOBufferMemoryDescriptor.h>
#include <libkern/c++/OSSet.h>

/* Pointer/reference-only types in the IOAF2 virtual signatures.  Names are the mangled names in
 * the KDK vtable (e.g. __ZN15IOAccelContext226getTargetAndMethodForIndexEPP9IOServicej). */
class IOAccelEvent;
class IOAccelEventFence;
class IOAccelResource2;
class IOAccelResourcePrivate;
class IOAccelChannel2;
class IOAccelMemoryMap;
class IOAccelCommandDescriptor;
class IOAccelCommandStreamInfo;
class IOAccelSidebandBufferHeader;
class IOAccelContextGetDataBufferIn;
class IOAccelContextGetDataBufferOut;
class IOAccelContextConfig;
class IOAccelAllocationInfo;
struct IOAccel2DBlitRectStruc;

/*
 * IOAccelSubmitter2 slots 300..315 (its own vtable, IOAF2 0x729f0).
 * 300..303, 305 are pure there and IOAccelContext2 implements them; 304/308/315 are LOCAL
 * inline bodies emitted by IOAccelContext2 below; the rest are external IOAF2 symbols.
 */
class IOAccelSubmitter2 : public IOUserClient
{
public:
	/* 300 */ virtual void *getOwningTask() const = 0;
	/* 301 */ virtual void *getGPUTask() const = 0;
	/* 302 */ virtual unsigned int getOwningTaskPid() const = 0;
	/* 303 */ virtual void affectedByHardwareReset(bool, unsigned int) = 0;
	/* 304 */ virtual inline void retireCommandBuffer(IOAccelEventFence *fence);  /* LOCAL: 0x39bc */
	/* 305 */ virtual void shouldHardwareCommandNooped() = 0;
	/* 306 */ virtual void orphanClientMappings(OSSet *mappings);                  /* 0x18608 */
	/* 307 */ virtual void setProtectionOptions(unsigned long long options);       /* 0x1860e */
	/* 308 */ virtual inline void setSubmissionError(unsigned int error);          /* LOCAL: 0x39c2 */
	/* 309 */ virtual void _RESERVEDIOAccelSubmitter0();
	/* 310 */ virtual void _RESERVEDIOAccelSubmitter1();
	/* 311 */ virtual void _RESERVEDIOAccelSubmitter2();
	/* 312 */ virtual void _RESERVEDIOAccelSubmitter3();
	/* 313 */ virtual void _RESERVEDIOAccelSubmitter4();
	/* 314 */ virtual void _RESERVEDIOAccelSubmitter5();
	/* 315 */ virtual inline bool isOpportunisticWorkload() const;                 /* LOCAL: 0x39c8 */
};

/*
 * IOAccelContext2 : IOAccelSubmitter2.  Slots 300..315 overridden where IOAF2's final vtable has
 * an IOAccelContext2 symbol; slots 316..359 are its own (vtable 0x6d760, 360 entries).
 */
class IOAccelContext2 : public IOAccelSubmitter2
{
public:
	/* Inherited-slot overrides, all present in __ZTV17IOAccel2DContext2:
	 * 18 free 0x83a8, 184 start 0x7704, 185 stop 0x78a0, 193 finalize 0x79a8,
	 * 206 attach 0x76bc, 266 externalMethod 0x867a, 286 clientClose 0x7974,
	 * 291 connectClient 0x83d8, 292 clientMemoryForType 0x86ee,
	 * 296 getTargetAndMethodForIndex 0x862e. */
	virtual void free() APPLE_KEXT_OVERRIDE;
	virtual bool start(IOService *provider) APPLE_KEXT_OVERRIDE;
	virtual void stop(IOService *provider) APPLE_KEXT_OVERRIDE;
	virtual bool finalize(IOOptionBits options) APPLE_KEXT_OVERRIDE;
	virtual bool attach(IOService *provider) APPLE_KEXT_OVERRIDE;
	virtual IOReturn externalMethod(uint32_t selector, IOExternalMethodArguments *arguments,
	    IOExternalMethodDispatch *dispatch, OSObject *target, void *reference) APPLE_KEXT_OVERRIDE;
	virtual IOReturn clientClose() APPLE_KEXT_OVERRIDE;
	virtual IOReturn connectClient(IOUserClient *client) APPLE_KEXT_OVERRIDE;
	virtual IOReturn clientMemoryForType(UInt32 type, IOOptionBits *options,
	    IOMemoryDescriptor **memory) APPLE_KEXT_OVERRIDE;
	virtual IOExternalMethod *getTargetAndMethodForIndex(IOService **targetP, UInt32 index)
	    APPLE_KEXT_OVERRIDE;

	/* Overrides of IOAccelSubmitter2's pure slots (IOAccelContext2 bodies 0x3994/0x39a2/0x39b0/
	 * 0xaeae/0xaf0c/0x7aa4).  300..302/324/335/336/341/342 are LOCAL and defined in the .cpp. */
	virtual void *getOwningTask() const APPLE_KEXT_OVERRIDE;                     /* 0x3994 LOCAL */
	virtual void *getGPUTask() const APPLE_KEXT_OVERRIDE;                        /* 0x39a2 LOCAL */
	virtual unsigned int getOwningTaskPid() const APPLE_KEXT_OVERRIDE;           /* 0x39b0 LOCAL */
	virtual void affectedByHardwareReset(bool reset, unsigned int reason) APPLE_KEXT_OVERRIDE;
	virtual void shouldHardwareCommandNooped() APPLE_KEXT_OVERRIDE;
	virtual void orphanClientMappings(OSSet *mappings) APPLE_KEXT_OVERRIDE;

	/* 316..359; addresses are the IOAF2 full/all dump entries. */
	virtual bool contextStart();                                                  /* 316 0x7abc */
	virtual void contextStop();                                                   /* 317 0x7f0a */
	virtual void getDataBufferLimits();                                           /* 318 0xae2c */
	virtual void context_finish();                                                /* 319 0xadca */
	virtual void initSidebandBufferHeader(IOAccelSidebandBufferHeader *header,
	    unsigned long long a, unsigned long long b);                              /* 320 0x8e68 */
	virtual void processSidebandBuffer(IOAccelCommandDescriptor *command, bool flag); /* 321 0x9788 */
	virtual void processSidebandToken(IOAccelCommandStreamInfo &info);            /* 322 0x8fe6 */
	virtual void discardSidebandToken(IOAccelCommandStreamInfo &info);            /* 323 0x9756 */
	virtual void postTokenSanityCheck(IOAccelCommandStreamInfo &info);           /* 324 0x39d0 LOCAL */
	virtual void processDataBuffers(unsigned int count);                          /* 325 0x9d56 */
	virtual void beginCommandStream(IOAccelCommandStreamInfo &info);              /* 326 0x8e4a */
	virtual void endCommandStream(IOAccelCommandStreamInfo &info);                /* 327 0x8e50 */
	virtual void bindResource(IOAccelCommandStreamInfo &info, IOAccelResource2 *resource,
	    bool flag, IOAccelChannel2 *channel, unsigned int index, bool more);       /* 328 0xac4a */
	virtual void unbindResource(IOAccelCommandStreamInfo &info, IOAccelResource2 *resource,
	    IOAccelChannel2 *channel);                                                /* 329 0xad0c */
	virtual void compactCurrentVidMemory();                                       /* 330 0x9aca */
	virtual void prepareResources(IOAccelResource2 **resources, int count);        /* 331 0xad36 */
	virtual void compactCurrentMappings(IOAccelMemoryMap *map);                    /* 332 0x9c82 */
	virtual void getDataBuffer(IOAccelContextGetDataBufferIn *in,
	    IOAccelContextGetDataBufferOut *out, IOAccelResourcePrivate *priv,
	    unsigned long long length);                                               /* 333 0x9fa2 */
	virtual void allocOneDataBuffer(bool flag, unsigned int size);                 /* 334 0xa9d4 */
	virtual void getDataBufferPrivate(IOAccelResource2 *resource,
	    IOAccelResourcePrivate *priv, unsigned long long length);                 /* 335 0x39d6 LOCAL */
	virtual bool validateDataBuffer(unsigned long long length,
	    IOBufferMemoryDescriptor *memory, IOAccelResource2 *resource);            /* 336 0x39dc LOCAL */
	virtual void populateContextConfig(IOAccelContextConfig *config);             /* 337 0x8628 */
	virtual void addDataBufferToChannel(IOAccelResource2 *resource, unsigned int slot); /* 338 0x8e56 */
	virtual void removeDataBufferFromChannel(IOAccelResource2 *resource, unsigned int slot); /* 339 0x8e5c */
	virtual void removeCurrentResourceFromChannel(IOAccelResource2 *resource,
	    unsigned int slot);                                                       /* 340 0x8e62 */
	virtual void invalidate();                                                    /* 341 0x39e4 LOCAL */
	virtual unsigned long long getFrameDelimiter();                               /* 342 0x39ea LOCAL */
	virtual void canSubmitCommandBuffer();                                        /* 343 0xb328 */
	virtual void pauseSubmitCommandBuffer();                                      /* 344 0xb330 */
	virtual void getPriorityInfo();                                               /* 345 0xb340 */
	virtual void _RESERVEDIOAccelContext0();                                      /* 346 0xb34c */
	virtual void _RESERVEDIOAccelContext1();                                      /* 347 0xb360 */
	virtual void _RESERVEDIOAccelContext2();                                      /* 348 0xb376 */
	virtual void _RESERVEDIOAccelContext3();                                      /* 349 0xb38c */
	virtual void _RESERVEDIOAccelContext4();                                      /* 350 0xb3a2 */
	virtual void _RESERVEDIOAccelContext5();                                      /* 351 0xb3b8 */
	virtual unsigned int getSurfaceReqBits() const;                               /* 352 0x38f4? (2D) */
	virtual bool requiresBackingStore() const;                                    /* 353 0xaf24 */
	virtual void set_compatible_surface_mode(unsigned long long *mode,
	    unsigned long long value, unsigned int flags);                            /* 354 0xb08c */
	virtual void removeSurface();                                                 /* 355 0xb0ae */
	virtual bool allowsExclusiveMode() const;                                     /* 356 (2D) */
	virtual bool isTripleBuffered() const;                                        /* 357 0xb0c8 */
	virtual unsigned int contextModeBits() const;                                 /* 358 0xb0d0 */
	virtual void describeDriverAllocations(IOAccelAllocationInfo *info);          /* 359 0xb0d8 */
};

/*
 * IOAccel2DContext2 : IOAccelContext2, slots 360..367 (vtable 0x6b140, 368 entries).
 *   360 blitCopy, 361 blitFill are pure in IOAF2 (___cxa_pure_virtual) and are the only slots a
 *       concrete driver must fill; signatures are AppleParavirt2DContext's overrides
 *       (APGPU 0xcac/0xcb2).
 *   Overrides: 7 getMetaClass (0x2aec), 296 getTargetAndMethodForIndex (0x38be),
 *   316 contextStart (0x3780), 317 contextStop (0x3820), 352 getSurfaceReqBits (0x38f4),
 *   356 allowsExclusiveMode (0x3900).
 *   Real instance size 0x1100 (IOAccel2DContext2::MetaClass, IOAF2 0x2a7a:
 *   OSMetaClass("IOAccel2DContext2", IOAccelContext2::gMetaClass, 0x1100)).
 */
class IOAccel2DContext2 : public IOAccelContext2
{
	OSDeclareDefaultStructors(IOAccel2DContext2)
public:
	virtual IOExternalMethod *getTargetAndMethodForIndex(IOService **targetP, UInt32 index)
	    APPLE_KEXT_OVERRIDE;                                                      /* 296 0x38be */
	virtual bool contextStart() APPLE_KEXT_OVERRIDE;                              /* 316 0x3780 */
	virtual void contextStop() APPLE_KEXT_OVERRIDE;                               /* 317 0x3820 */
	virtual unsigned int getSurfaceReqBits() const APPLE_KEXT_OVERRIDE;           /* 352 0x38f4 */
	virtual bool allowsExclusiveMode() const APPLE_KEXT_OVERRIDE;                 /* 356 0x3900 */

	/* 360/361: pure in the KDK vtable; same signatures as AppleParavirt2DContext. */
	virtual void blitCopy(IOAccelEvent *event, IOAccelResource2 *src, IOAccelResource2 *dst,
	    IOAccel2DBlitRectStruc *rects, unsigned int count) = 0;
	virtual void blitFill(IOAccelEvent *event, unsigned int color, IOAccelResource2 *dst,
	    IOAccel2DBlitRectStruc *rects, unsigned int count) = 0;
	virtual void _RESERVEDIOAccel2DContext0();                                    /* 362 0x3908 */
	virtual void _RESERVEDIOAccel2DContext1();                                    /* 363 0x391c */
	virtual void _RESERVEDIOAccel2DContext2();                                    /* 364 0x3932 */
	virtual void _RESERVEDIOAccel2DContext3();                                    /* 365 0x3948 */
	virtual void _RESERVEDIOAccel2DContext4();                                    /* 366 0x395e */
	virtual void _RESERVEDIOAccel2DContext5();                                    /* 367 0x3974 */
};

/*
 * The concrete subclass.  Like AppleParavirt2DContext it changes only the two driver slots:
 * blitCopy/blitFill do nothing (the paravirtual device has no 2D engine; APGPU 0xcac/0xcb2 are
 * bare returns), and the metaclass identity is its own (Apple's slot 7 getMetaClass returns its
 * gMetaClass; OSDefineMetaClassAndStructors below does the same).  Everything else - set_surface,
 * blit, finish, contextStart/contextStop, getTargetAndMethodForIndex and the external-method
 * dispatch - is IOAF2's own code, inherited.
 *
 * Size: 0x1100, the size IOAccel2DContext2 registers and AppleParavirtAccelerator::new2DContext
 * allocates (APGPU 0x312e: operator_new(0x1100)).  The base chain's declared layout is only used
 * to place the vtable; the real constructors write the real 0x1100-byte layout.
 */
class Beringia2DContext : public IOAccel2DContext2
{
	OSDeclareDefaultStructors(Beringia2DContext)
public:
	virtual void blitCopy(IOAccelEvent *event, IOAccelResource2 *src, IOAccelResource2 *dst,
	    IOAccel2DBlitRectStruc *rects, unsigned int count) APPLE_KEXT_OVERRIDE;
	virtual void blitFill(IOAccelEvent *event, unsigned int color, IOAccelResource2 *dst,
	    IOAccel2DBlitRectStruc *rects, unsigned int count) APPLE_KEXT_OVERRIDE;

	/* Padding to the real 0x1100 layout; public only so -Wunused-private-field stays quiet. */
	alignas(8) UInt8 _beringiaReserved[0x1100 - sizeof(IOAccel2DContext2)];
};

static_assert(sizeof(IOAccel2DContext2) <= 0x1100, "IOAccel2DContext2 exceeds its real 0x1100 size");
static_assert(sizeof(Beringia2DContext) == 0x1100, "Beringia2DContext size");

#endif /* _BERINGIA_2D_CONTEXT_H */
