<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Metal Plugin Selector Inventory (Rust Migration Step 8)

Generated statically from `native/macos/metal-plugin/XnuCpuMetalPlugin.mm` (4,884 lines) and
`native/macos/metal-plugin/XnuCpuMetalShim.h` (225 lines) at commit `50560935` as the completion
contract for `crates/metal-plugin` ([ADR 0015](../adr/0015-rust-first-layout.md), Step 8).

## Summary

- Static `@implementation` classes: **22** (303 methods)
- Dynamic `XcmBackendDevice` (`_MTLDevice` subclass) entries: **116** methods
- `XnuCpuMetalShim.h` dynamic additions: **42** methods + `resolveInstanceMethod:` fallback
- Runtime protocol conformances: **36** (`MTL*`) + `MTLDevice` & `MTLDeviceSPI` on `XcmBackendDevice`

## 1. Static Objective-C Classes (`XnuCpuMetalPlugin.mm`)

### `XcmObject` (2)

- `-globalTraceObjectID`
- `-setLabel:`

### `XcmBuffer` (17)

- `-initWithHandle:device:options:`
- `-dealloc`
- `-syncFromFallbackHostMemory`
- `-device`
- `-contents`
- `-length`
- `-gpuAddress`
- `-didModifyRange:`
- `-resourceOptions`
- `-storageMode`
- `-cpuCacheMode`
- `-hazardTrackingMode`
- `-allocatedSize`
- `-setPurgeableState:`
- `-newTextureWithDescriptor:offset:bytesPerRow:`
- `-newTiledTextureWithDescriptor:offset:bytesPerRow:`
- `-newLinearTextureWithDescriptor:offset:bytesPerRow:bytesPerImage:`

### `XcmSurfaceSync` (0)

*(data-only ivar container; no explicit methods)*

### `XcmTexture` (42)

- `-initWithHandle:device:descriptor:`
- `-dealloc`
- `-syncFromIOSurfaceIfNeeded`
- `-syncToIOSurface`
- `-syncToIOSurfaceUnlessSuperseded:`
- `-iosurfaceID`
- `-iosurfaceAllocSize`
- `-isDisplay2Canvas`
- `-noteDisplay2Frame:composedAt:`
- `-registerDisplayImage:`
- `-device`
- `-textureType`
- `-pixelFormat`
- `-width`
- `-height`
- `-depth`
- `-mipmapLevelCount`
- `-sampleCount`
- `-arrayLength`
- `-usage`
- `-resourceOptions`
- `-storageMode`
- `-cpuCacheMode`
- `-hazardTrackingMode`
- `-isFramebufferOnly`
- `-allowGPUOptimizedContents`
- `-isDrawable`
- `-protectionOptions`
- `-allocatedSize`
- `-parentTexture`
- `-buffer`
- `-bufferOffset`
- `-bufferBytesPerRow`
- `-iosurface`
- `-iosurfacePlane`
- `-setPurgeableState:`
- `-newTextureViewWithPixelFormat:`
- `-heap`
- `-heapOffset`
- `-isAliasable`
- `-swizzle`
- `-gpuResourceID`

### `XcmFunction` (9)

- `-initWithHandle:device:library:name:type:`
- `-dealloc`
- `-device`
- `-name`
- `-functionType`
- `-vertexAttributes`
- `-stageInputAttributes`
- `-functionConstantsDictionary`
- `-newArgumentEncoderWithBufferIndex:`

### `XcmLibrary` (12)

- `-initWithHandle:device:data:`
- `-dealloc`
- `-device`
- `-type`
- `-installName`
- `-functionNames`
- `-externFunctionNames`
- `-xcmDataKey`
- `-xcmKnownMissing:`
- `-xcmRememberMissing:`
- `-newFunctionWithName:`
- `-newFunctionWithDescriptor:error:`

### `XcmComputePipeline` (7)

- `-initWithHandle:device:`
- `-dealloc`
- `-device`
- `-maxTotalThreadsPerThreadgroup`
- `-threadExecutionWidth`
- `-staticThreadgroupMemoryLength`
- `-supportIndirectCommandBuffers`

### `XcmRenderPipeline` (4)

- `-initWithHandle:device:`
- `-dealloc`
- `-device`
- `-supportIndirectCommandBuffers`

### `XcmSampler` (4)

- `-initWithHandle:device:`
- `-dealloc`
- `-device`
- `-gpuResourceID`

### `XcmArgumentEncoder` (19)

- `-initWithHandle:device:`
- `-dealloc`
- `-device`
- `-encodedLength`
- `-alignment`
- `-setArgumentBuffer:offset:`
- `-setArgumentBuffer:startOffset:arrayElement:`
- `-setBuffer:offset:atIndex:`
- `-setBuffers:offsets:withRange:`
- `-setTexture:atIndex:`
- `-setTextures:withRange:`
- `-setSamplerState:atIndex:`
- `-setSamplerStates:withRange:`
- `-setComputePipelineState:atIndex:`
- `-setComputePipelineStates:withRange:`
- `-setRenderPipelineState:atIndex:`
- `-setRenderPipelineStates:withRange:`
- `-constantDataAtIndex:`
- `-newArgumentEncoderForBufferAtIndex:`

### `XcmDepthStencil` (3)

- `-initWithHandle:device:`
- `-dealloc`
- `-device`

### `XcmEvent` (3)

- `-initWithHandle:device:`
- `-dealloc`
- `-device`

### `XcmSharedEventHandle` (3)

- `-initWithHandle:label:`
- `-dealloc`
- `-label`

### `XcmSharedEvent` (8)

- `-initWithHandle:`
- `-dealloc`
- `-device`
- `-signaledValue`
- `-setSignaledValue:`
- `-waitUntilSignaledValue:timeoutMS:`
- `-notifyListener:atValue:block:`
- `-newSharedEventHandle`

### `XcmFence` (3)

- `-initWithHandle:device:`
- `-dealloc`
- `-device`

### `XcmHeap` (17)

- `-initWithDevice:descriptor:`
- `-device`
- `-size`
- `-usedSize`
- `-currentAllocatedSize`
- `-storageMode`
- `-cpuCacheMode`
- `-hazardTrackingMode`
- `-resourceOptions`
- `-type`
- `-protectionOptions`
- `-maxAvailableSizeWithAlignment:`
- `-setPurgeableState:`
- `-newBufferWithLength:options:`
- `-newBufferWithLength:options:offset:`
- `-newTextureWithDescriptor:`
- `-newTextureWithDescriptor:offset:`

### `XcmComputeEncoder` (27)

- `-initWithHandle:device:commandBuffer:`
- `-dealloc`
- `-device`
- `-setComputePipelineState:`
- `-setBuffer:offset:atIndex:`
- `-setBuffers:offsets:withRange:`
- `-setBufferOffset:atIndex:`
- `-setBytes:length:atIndex:`
- `-setTexture:atIndex:`
- `-setTextures:withRange:`
- `-setSamplerState:atIndex:`
- `-setSamplerStates:withRange:`
- `-setThreadgroupMemoryLength:atIndex:`
- `-setStageInRegion:`
- `-setStageInRegionWithIndirectBuffer:indirectBufferOffset:`
- `-useResource:usage:`
- `-useResources:count:usage:`
- `-useHeap:`
- `-useHeaps:count:`
- `-dispatchThreadgroups:threadsPerThreadgroup:`
- `-dispatchThreads:threadsPerThreadgroup:`
- `-updateFence:`
- `-waitForFence:`
- `-endEncoding`
- `-pushDebugGroup:`
- `-popDebugGroup`
- `-insertDebugSignpost:`

### `XcmRenderEncoder` (58)

- `-initWithHandle:device:commandBuffer:`
- `-dealloc`
- `-device`
- `-setRenderPipelineState:`
- `-setDepthStencilState:`
- `-setViewport:`
- `-setScissorRect:`
- `-setCullMode:`
- `-setFrontFacingWinding:`
- `-setVertexBuffer:offset:atIndex:`
- `-setVertexBytes:length:atIndex:`
- `-setVertexTexture:atIndex:`
- `-setVertexSamplerState:atIndex:`
- `-setFragmentBuffer:offset:atIndex:`
- `-setFragmentBytes:length:atIndex:`
- `-setFragmentTexture:atIndex:`
- `-setFragmentTextures:withRange:`
- `-setFragmentSamplerState:atIndex:`
- `-setFragmentSamplerStates:withRange:`
- `-setFragmentSamplerState:lodMinClamp:lodMaxClamp:atIndex:`
- `-setVertexSamplerState:lodMinClamp:lodMaxClamp:atIndex:`
- `-setVertexBufferOffset:atIndex:`
- `-setFragmentBufferOffset:atIndex:`
- `-setVertexBuffers:offsets:withRange:`
- `-setFragmentBuffers:offsets:withRange:`
- `-setVertexTextures:withRange:`
- `-setVertexSamplerStates:withRange:`
- `-setViewports:count:`
- `-setScissorRects:count:`
- `-setTriangleFillMode:`
- `-setDepthClipMode:`
- `-setDepthBias:slopeScale:clamp:`
- `-setBlendColorRed:green:blue:alpha:`
- `-setStencilReferenceValue:`
- `-setStencilFrontReferenceValue:backReferenceValue:`
- `-setVisibilityResultMode:offset:`
- `-useResource:usage:stages:`
- `-useResource:usage:`
- `-useResources:count:usage:stages:`
- `-useResources:count:usage:`
- `-useHeap:`
- `-useHeap:stages:`
- `-useHeaps:count:`
- `-useHeaps:count:stages:`
- `-textureBarrier`
- `-memoryBarrierWithScope:afterStages:beforeStages:`
- `-memoryBarrierWithResources:count:afterStages:beforeStages:`
- `-_windowDraw:count:`
- `-_traceDraw:prim:start:count:inst:`
- `-drawPrimitives:vertexStart:vertexCount:`
- `-setTessellationFactorBuffer:offset:instanceStride:`
- `-setTessellationFactorScale:`
- `-updateFence:afterStages:`
- `-waitForFence:beforeStages:`
- `-endEncoding`
- `-pushDebugGroup:`
- `-popDebugGroup`
- `-insertDebugSignpost:`

### `XcmBlitEncoder` (12)

- `-initWithHandle:device:commandBuffer:`
- `-dealloc`
- `-device`
- `-fillBuffer:range:value:`
- `-generateMipmapsForTexture:`
- `-synchronizeResource:`
- `-updateFence:`
- `-waitForFence:`
- `-endEncoding`
- `-pushDebugGroup:`
- `-popDebugGroup`
- `-insertDebugSignpost:`

### `XcmCommandBuffer` (36)

- `-initWithHandle:device:queue:`
- `-dealloc`
- `-retainResource:`
- `-markDirtyIOSurfaceTexture:`
- `-device`
- `-commandQueue`
- `-retainedReferences`
- `-protectionOptions`
- `-setProtectionOptions:`
- `-GPUStartTime`
- `-GPUEndTime`
- `-kernelStartTime`
- `-kernelEndTime`
- `-status`
- `-error`
- `-enqueue`
- `-addScheduledHandler:`
- `-addCompletedHandler:`
- `-_flushIOSurfacesOnce:`
- `-xcmCommitted`
- `-xcmIOSurfaceFlushDone`
- `-_fireHandlersOnce`
- `-_releaseRetainedResourcesOnce`
- `-commit`
- `-commitAndWaitUntilSubmitted`
- `-waitUntilScheduled`
- `-waitUntilCompleted`
- `-computeCommandEncoder`
- `-computeCommandEncoderWithDispatchType:`
- `-renderCommandEncoderWithDescriptor:`
- `-blitCommandEncoder`
- `-encodeSignalEvent:value:`
- `-encodeSignalEventScheduled:value:`
- `-encodeWaitForEvent:value:`
- `-pushDebugGroup:`
- `-popDebugGroup`

### `XcmQueue` (15)

- `-initWithHandle:device:`
- `-dealloc`
- `-device`
- `-setSubmissionQueue:`
- `-setCompletionQueue:`
- `-getGPUPriority`
- `-getBackgroundGPUPriority`
- `-setGPUPriority:`
- `-setGPUPriority:offset:`
- `-setBackgroundGPUPriority:`
- `-setBackgroundGPUPriority:offset:`
- `-_setGPUPriority:backgroundPriority:`
- `-commandBuffer`
- `-commandBufferWithUnretainedReferences`
- `-commandBufferWithDescriptor:`

### `XnuCpuMetalDevice` (2)

- `-initWithAcceleratorPort:options:`
- `-initWithAcceleratorPort:`

## 2. Dynamic `XcmBackendDevice` (`_MTLDevice` subclass, 116 entries)

| Selector | Original C IMP | ObjC Type Encoding |
|---|---|---|
| `name` | `xcmDev_name` | `@16@0:8` |
| `model` | `xcmDev_name` | `@16@0:8` |
| `productName` | `xcmDev_name` | `@16@0:8` |
| `targetDeviceArchitecture` | `xcmDev_targetDeviceArchitecture` | `@16@0:8` |
| `registryID` | `xcmDev_registryID` | `Q16@0:8` |
| `isLowPower` | `xcmDev_isLowPower` | `B16@0:8` |
| `isHeadless` | `xcmDev_isHeadless` | `B16@0:8` |
| `isRemovable` | `xcmDev_isRemovable` | `B16@0:8` |
| `hasUnifiedMemory` | `xcmDev_hasUnifiedMemory` | `B16@0:8` |
| `maxBufferLength` | `xcmDev_maxBufferLength` | `Q16@0:8` |
| `maxThreadsPerThreadgroup` | `xcmDev_maxThreadsPerThreadgroup` | `{?=QQQ}16@0:8` |
| `maxTextureWidth2D` | `xcmDev_maxTex2D` | `Q16@0:8` |
| `maxTextureHeight2D` | `xcmDev_maxTex2D` | `Q16@0:8` |
| `maxTextureWidth1D` | `xcmDev_maxTex2D` | `Q16@0:8` |
| `maxTextureWidth3D` | `xcmDev_maxTex3D` | `Q16@0:8` |
| `maxTextureHeight3D` | `xcmDev_maxTex3D` | `Q16@0:8` |
| `maxTextureDepth3D` | `xcmDev_maxTex3D` | `Q16@0:8` |
| `maxTextureLayers` | `xcmDev_maxTexLayers` | `Q16@0:8` |
| `maxColorAttachments` | `xcmDev_maxColorAtt` | `Q16@0:8` |
| `maxViewportCount` | `xcmDev_maxViewportCount` | `Q16@0:8` |
| `maxArgumentBufferSamplerCount` | `xcmDev_maxArgBufSamplers` | `Q16@0:8` |
| `maxThreadgroupMemoryLength` | `xcmDev_maxTGMem` | `Q16@0:8` |
| `minimumLinearTextureAlignmentForPixelFormat:` | `xcmDev_minLinearAlign` | `Q24@0:8Q16` |
| `minimumTextureBufferAlignmentForPixelFormat:` | `xcmDev_minTileAlign` | `Q24@0:8Q16` |
| `linearTextureAlignmentBytes` | `xcmDev_align16` | `Q16@0:8` |
| `iosurfaceTextureAlignmentBytes` | `xcmDev_align16` | `Q16@0:8` |
| `iosurfaceReadOnlyTextureAlignmentBytes` | `xcmDev_align16` | `Q16@0:8` |
| `deviceLinearTextureAlignmentBytes` | `xcmDev_align16` | `Q16@0:8` |
| `deviceLinearReadOnlyTextureAlignmentBytes` | `xcmDev_align16` | `Q16@0:8` |
| `readWriteTextureSupport` | `xcmDev_rwTexTier` | `Q16@0:8` |
| `argumentBuffersSupport` | `xcmDev_argBufTier` | `Q16@0:8` |
| `supportsSharedStorageTextures` | `xcmDev_yes` | `B16@0:8` |
| `supportsRenderToLinearTextures` | `xcmDev_yes` | `B16@0:8` |
| `supportsLinearTextureFromSharedBuffer` | `xcmDev_yes` | `B16@0:8` |
| `supportsTextureSwizzle` | `xcmDev_yes` | `B16@0:8` |
| `supportsNonPrivateDepthStencilTextures` | `xcmDev_yes` | `B16@0:8` |
| `supportsUnalignedVertexFetch` | `xcmDev_yes` | `B16@0:8` |
| `supportsBaseVertexInstanceDrawing` | `xcmDev_yes` | `B16@0:8` |
| `supportsTessellation` | `xcmDev_yes` | `B16@0:8` |
| `maxTessellationFactor` | `xcmDev_maxTessellationFactor` | `Q16@0:8` |
| `supportsDepthClipMode` | `xcmDev_yes` | `B16@0:8` |
| `supportsTextureCubeArray` | `xcmDev_yes` | `B16@0:8` |
| `supportsNonUniformThreadgroupSize` | `xcmDev_yes` | `B16@0:8` |
| `supportsProgrammableBlending` | `xcmDev_yes` | `B16@0:8` |
| `isFramebufferReadSupported` | `xcmDev_yes` | `B16@0:8` |
| `isDepth24Stencil8PixelFormatSupported` | `xcmDev_no` | `B16@0:8` |
| `sparseTileSizeWithTextureType:pixelFormat:sampleCount:` | `xcmDev_sparseTileSize` | `{?=QQQ}40@0:8Q16Q24Q32` |
| `sparseTileSizeWithTextureType:pixelFormat:sampleCount:sparsePageSize:` | `xcmDev_sparseTileSizePage` | `{?=QQQ}48@0:8Q16Q24Q32q40` |
| `tileSizeWithSparsePageSize:textureType:pixelFormat:sampleCount:` | `xcmDev_tileSizeSparse` | `{?=QQQ}48@0:8q16Q24Q32Q40` |
| `supportsTextureSampleCount:` | `xcmDev_supportsSampleCount` | `B24@0:8Q16` |
| `supportsSampleCount:` | `xcmDev_supportsSampleCount` | `B24@0:8Q16` |
| `supportsFeatureSet:` | `xcmDev_supportsFeatureSet` | `B24@0:8Q16` |
| `supportsFamily:` | `xcmDev_supportsFamily` | `B24@0:8q16` |
| `singleFPConfig` | `xcmDev_singleFPConfig` | `Q16@0:8` |
| `doubleFPConfig` | `xcmDev_zeroU` | `Q16@0:8` |
| `halfFPConfig` | `xcmDev_halfFPConfig` | `Q16@0:8` |
| `metalAssertionsEnabled` | `xcmDev_no` | `B16@0:8` |
| `setMetalAssertionsEnabled:` | `xcmDev_noopBool` | `v20@0:8B16` |
| `copyIOSurfaceSharedTextureProperties:` | `xcmDev_nil1` | `@24@0:8@16` |
| `mapShaderSampleBufferWithBuffer:capacity:size:` | `xcmDev_noMapSample` | `B40@0:8^{?=III}16Q24Q32` |
| `unmapShaderSampleBuffer` | `xcmDev_noop` | `v16@0:8` |
| `newBufferWithDescriptor:` | `xcmDev_newBufferWithDescriptor` | `@24@0:8@16` |
| `newBufferWithIOSurface:` | `xcmDev_nilPtr1` | `@24@0:8^{__IOSurface=}16` |
| `newIndirectCommandBufferWithDescriptor:maxCount:options:` | `xcmDev_nilICB` | `@40@0:8@16Q24Q32` |
| `newIndirectComputeCommandEncoderWithBuffer:` | `xcmDev_nil1` | `@24@0:8@16` |
| `newIndirectRenderCommandEncoderWithBuffer:` | `xcmDev_nil1` | `@24@0:8@16` |
| `newRenderPipelineStateWithTileDescriptor:error:` | `xcmDev_newTilePSO` | `@32@0:8@16^@24` |
| `newRenderPipelineStateWithTileDescriptor:completionHandler:` | `xcmDev_newTilePSOAsync` | `v32@0:8@16@?24` |
| `newResourceGroupFromResources:count:` | `xcmDev_nilResGrp` | `@32@0:8r^@16Q24` |
| `newTextureLayoutWithDescriptor:isHeapOrBufferBacked:` | `xcmDev_nil2` | `@28@0:8@16B24` |
| `newTextureWithBytesNoCopy:length:descriptor:deallocator:` | `xcmDev_nilTexNoCopy` | `@48@0:8^v16Q24@32@?40` |
| `newVisibleFunctionTableWithDescriptor:` | `xcmDev_nil1` | `@24@0:8@16` |
| `reserveResourceIndicesForResourceType:indices:indexCount:` | `xcmDev_noopReserve` | `v40@0:8Q16^Q24Q32` |
| `resourcePatchingTypeForResourceType:` | `xcmDev_zeroU1` | `Q24@0:8Q16` |
| `newCommandQueue` | `xcmDev_newCommandQueue` | `@16@0:8` |
| `newCommandQueueWithMaxCommandBufferCount:` | `xcmDev_newCommandQueueMax` | `@24@0:8Q16` |
| `newBufferWithLength:options:` | `xcmDev_newBufferLen` | `@32@0:8Q16Q24` |
| `newBufferWithBytes:length:options:` | `xcmDev_newBufferBytes` | `@40@0:8^v16Q24Q32` |
| `newBufferWithBytesNoCopy:length:options:deallocator:` | `xcmDev_newBufferNoCopy` | `@48@0:8^v16Q24Q32@?40` |
| `xcmNoCopyStats` | `xcmDev_noCopyStats` | `@16@0:8` |
| `newTextureWithDescriptor:` | `xcmDev_newTexture` | `@24@0:8@16` |
| `newTiledTextureWithDescriptor:offset:bytesPerRow:` | `xcmDev_newTiledTextureWithDescriptor` | `@40@0:8@16Q24Q32` |
| `newTextureWithDescriptor:iosurface:plane:` | `xcmDev_newTextureIOSurface` | `@40@0:8@16^{__IOSurface=}24Q32` |
| `newTextureWithDescriptor:iosurface:plane:slice:` | `xcmDev_newTextureIOSurfaceSlice` | `@48@0:8@16^{__IOSurface=}24Q32Q40` |
| `newDefaultLibrary` | `xcmDev_newDefaultLibrary` | `@16@0:8` |
| `newDefaultLibraryWithBundle:error:` | `xcmDev_newDefaultLibraryWithBundle` | `@32@0:8@16^@24` |
| `newLibraryWithSource:options:error:` | `xcmDev_newLibraryWithSource` | `@40@0:8@16@24^@32` |
| `newLibraryWithSource:options:completionHandler:` | `xcmDev_newLibraryWithSourceAsync` | `v40@0:8@16@24@?32` |
| `newLibraryWithData:error:` | `xcmDev_newLibraryWithData` | `@32@0:8@16^@24` |
| `newLibraryWithURL:error:` | `xcmDev_newLibraryWithURL` | `@32@0:8@16^@24` |
| `newLibraryWithFile:error:` | `xcmDev_newLibraryWithFile` | `@32@0:8@16^@24` |
| `newLibraryWithStitchedDescriptor:error:` | `xcmDev_newLibraryWithStitched` | `@32@0:8@16^@24` |
| `newLibraryWithStitchedDescriptor:destinationBinaryArchive:error:` | `xcmDev_newLibraryWithStitchedArchive` | `@40@0:8@16@24^@32` |
| `newLibraryWithStitchedDescriptor:completionHandler:` | `xcmDev_newLibraryWithStitchedAsync` | `v32@0:8@16@?24` |
| `newComputePipelineStateWithFunction:error:` | `xcmDev_newComputePSO` | `@32@0:8@16^@24` |
| `newComputePipelineStateWithFunction:options:reflection:error:` | `xcmDev_newComputePSOOpts` | `@48@0:8@16Q24^@32^@40` |
| `newComputePipelineStateWithDescriptor:options:reflection:error:` | `xcmDev_newComputePSODesc` | `@48@0:8@16Q24^@32^@40` |
| `newComputePipelineStateWithFunction:completionHandler:` | `xcmDev_newComputePSOAsync` | `v32@0:8@16@?24` |
| `newComputePipelineStateWithFunction:options:completionHandler:` | `xcmDev_newComputePSOOptsAsync` | `v40@0:8@16Q24@?32` |
| `newComputePipelineStateWithDescriptor:error:` | `xcmDev_newComputePSODescErr` | `@32@0:8@16^@24` |
| `newComputePipelineStateWithDescriptor:completionHandler:` | `xcmDev_newComputePSODescAsync` | `v32@0:8@16@?24` |
| `newComputePipelineStateWithDescriptor:options:completionHandler:` | `xcmDev_newComputePSODescOptsAsync` | `v40@0:8@16Q24@?32` |
| `newRenderPipelineStateWithDescriptor:completionHandler:` | `xcmDev_newRenderPSOAsync` | `v32@0:8@16@?24` |
| `newRenderPipelineStateWithDescriptor:options:completionHandler:` | `xcmDev_newRenderPSOOptsAsync` | `v40@0:8@16Q24@?32` |
| `newRenderPipelineStateWithDescriptor:error:` | `xcmDev_newRenderPSO` | `@32@0:8@16^@24` |
| `newRenderPipelineStateWithDescriptor:options:reflection:error:` | `xcmDev_newRenderPSOOpts` | `@48@0:8@16Q24^@32^@40` |
| `newSamplerStateWithDescriptor:` | `xcmDev_newSampler` | `@24@0:8@16` |
| `newDepthStencilStateWithDescriptor:` | `xcmDev_newDepthStencil` | `@24@0:8@16` |
| `newEvent` | `xcmDev_newEvent` | `@16@0:8` |
| `newSharedEvent` | `xcmDev_newSharedEvent` | `@16@0:8` |
| `newSharedEventWithOptions:` | `xcmDev_newSharedEventOpts` | `@24@0:8Q16` |
| `newSharedEventWithHandle:` | `xcmDev_newSharedEventWithHandle` | `@24@0:8@16` |
| `newFence` | `xcmDev_newFence` | `@16@0:8` |
| `newHeapWithDescriptor:` | `xcmDev_newHeap` | `@24@0:8@16` |
| `heapTextureSizeAndAlignWithDescriptor:` | `xcmDev_heapTexSizeAndAlign` | `{?=QQ}24@0:8@16` |
| `heapBufferSizeAndAlignWithLength:options:` | `xcmDev_heapBufSizeAndAlign` | `{?=QQ}32@0:8Q16Q24` |

## 3. `XnuCpuMetalShim.h` Additions

### `deviceMethods` (31)

| Selector | Original C IMP | Encoding | Override Existing |
|---|---|---|---|
| `_setAcceleratorService:` | `setAcceleratorService` | `v24@0:8@16` | `false` |
| `acceleratorPort` | `acceleratorPort` | `I16@0:8` | `true` |
| `_setDeviceWrapper:` | `setDeviceWrapper` | `v24@0:8@16` | `true` |
| `_deviceWrapper` | `deviceWrapper` | `@16@0:8` | `true` |
| `isBuiltIn` | `isBuiltIn` | `B16@0:8` | `false` |
| `supportPriorityBand` | `no` | `B16@0:8` | `false` |
| `supportsBackgroundAppRole` | `no` | `B16@0:8` | `false` |
| `isSlotted` | `no` | `B16@0:8` | `false` |
| `supportsResourceDetachBacking` | `no` | `B16@0:8` | `false` |
| `supportsVertexAmplification` | `no` | `B16@0:8` | `false` |
| `supportsVertexAmplificationCount:` | `amplificationCount` | `B24@0:8Q16` | `false` |
| `maxTransferRate` | `zero` | `Q16@0:8` | `false` |
| `location` | `zero` | `Q16@0:8` | `false` |
| `locationNumber` | `zero` | `Q16@0:8` | `false` |
| `peerGroupID` | `zero` | `Q16@0:8` | `false` |
| `peerIndex` | `zero` | `I16@0:8` | `false` |
| `peerCount` | `one` | `I16@0:8` | `false` |
| `dedicatedMemorySize` | `zero` | `Q16@0:8` | `false` |
| `hwResourcePoolCount` | `zero` | `I16@0:8` | `false` |
| `cmdBufArgsSize` | `commandBufferArgumentsSize` | `Q16@0:8` | `false` |
| `kickCleanupQueue` | `nothing` | `v16@0:8` | `false` |
| `updateGPUSelectionProperties` | `nothing` | `v16@0:8` | `false` |
| `updateResourcePoolPurgeability` | `nothing` | `v16@0:8` | `false` |
| `periodicUpdateResourcePoolPurgeability` | `nothing` | `v16@0:8` | `false` |
| `cancelPeriodicUpdateResourcePoolPurgeability` | `nothing` | `v16@0:8` | `false` |
| `recommendedMaxWorkingSetSize` | `workingSetSize` | `Q16@0:8` | `true` |
| `sharedMemorySize` | `workingSetSize` | `Q16@0:8` | `true` |
| `currentAllocatedSize` | `zero` | `Q16@0:8` | `false` |
| `gpuCoreCount` | `gpuCoreCount` | `Q16@0:8` | `false` |
| `featureProfile` | `zero` | `Q16@0:8` | `false` |
| `compilerPropagatesThreadPriority:` | `nothingWith` | `v20@0:8B16` | `false` |

### `queueMethods` (7)

| Selector | Original C IMP | Encoding | Override Existing |
|---|---|---|---|
| `getGPUPriority` | `getGPUPriority` | `Q16@0:8` | `false` |
| `getBackgroundGPUPriority` | `getBackgroundGPUPriority` | `Q16@0:8` | `false` |
| `setGPUPriority:` | `setGPUPriority` | `B24@0:8Q16` | `false` |
| `setGPUPriority:offset:` | `setGPUPriorityOffset` | `B32@0:8Q16Q24` | `false` |
| `_setGPUPriority:backgroundPriority:` | `setBothGPUPriorities` | `B32@0:8Q16Q24` | `false` |
| `setCompletionQueue:` | `nothingWith` | `v24@0:8@16` | `false` |
| `setSubmissionQueue:` | `nothingWith` | `v24@0:8@16` | `false` |

### `resMethods` (2)

| Selector | Original C IMP | Encoding | Override Existing |
|---|---|---|---|
| `setResponsibleProcess:` | `nothingWith` | `v20@0:8i16` | `false` |
| `makeAliasable` | `nothing` | `v16@0:8` | `false` |

### `cbMethods` (1)

| Selector | Original C IMP | Encoding | Override Existing |
|---|---|---|---|
| `userDictionary` | `userDictionary` | `@16@0:8` | `true` |

### `fnMethods` (1)

| Selector | Original C IMP | Encoding | Override Existing |
|---|---|---|---|
| `bitCodeHash` | `bitCodeHash` | `^v16@0:8` | `false` |

## 4. Protocol Conformances

| Class | Protocol |
|---|---|
| `XcmBuffer` | `IOGPUMetalBuffer` |
| `XcmTexture` | `IOGPUMetalTexture` |
| `XcmQueue` | `IOGPUMetalCommandQueue` |
| `XcmCommandBuffer` | `IOGPUMetalCommandBuffer` |
| `XcmComputeEncoder` | `IOGPUMetalComputeCommandEncoder` |
| `XcmRenderEncoder` | `IOGPUMetalRenderCommandEncoder` |
| `XcmBlitEncoder` | `IOGPUMetalBlitCommandEncoder` |
| `XcmFence` | `IOGPUMetalFence` |
| `XcmEvent` | `IOGPUMetalEvent` |
| `XcmSharedEvent` | `IOGPUMetalSharedEvent` |
| `XcmHeap` | `IOGPUMetalHeap` |
| `XcmLibrary` | `_MTLLibrary` |
| `XcmFunction` | `_MTLFunction` |
| `XcmArgumentEncoder` | `_MTLArgumentEncoder` |
| `XcmComputePipeline` | `_MTLComputePipelineState` |
| `XcmRenderPipeline` | `_MTLRenderPipelineState` |
| `XcmBuffer` | `XcmTexture` |
| `XcmBuffer` | `MTLBuffer` |
| `XcmTexture` | `MTLTexture` |
| `XcmLibrary` | `MTLLibrary` |
| `XcmFunction` | `MTLFunction` |
| `XcmArgumentEncoder` | `MTLArgumentEncoder` |
| `XcmComputePipeline` | `MTLComputePipelineState` |
| `XcmRenderPipeline` | `MTLRenderPipelineState` |
| `XcmSampler` | `MTLSamplerState` |
| `XcmDepthStencil` | `MTLDepthStencilState` |
| `XcmEvent` | `MTLEvent` |
| `XcmSharedEvent` | `MTLEvent` |
| `XcmSharedEvent` | `MTLSharedEvent` |
| `XcmFence` | `MTLFence` |
| `XcmHeap` | `MTLHeap` |
| `XcmQueue` | `MTLCommandQueue` |
| `XcmCommandBuffer` | `MTLCommandBuffer` |
| `XcmComputeEncoder` | `MTLComputeCommandEncoder` |
| `XcmRenderEncoder` | `MTLRenderCommandEncoder` |
| `XcmBlitEncoder` | `MTLBlitCommandEncoder` |
| `XcmBackendDevice` | `MTLDevice`, `MTLDeviceSPI` |

