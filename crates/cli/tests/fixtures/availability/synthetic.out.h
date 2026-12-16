before
#define __AV_10_8                                         1080
#define __AV_10_9_1                                       1091
/* __AV__NA is not defined to a value but is used as a token by macros to indicate that the API is unavailable */

#define __BETA_1_0                                       10000
#define __BETA_1_256                                    125600
/* __BETA__NA is not defined to a value but is used as a token by macros to indicate that the API is unavailable */

#ifndef __API_TO_BE_DEPRECATED_ALPHA
#define __API_TO_BE_DEPRECATED_ALPHA 100000
#endif
#ifndef __API_TO_BE_DEPRECATED_ALPHA_APP
#define __API_TO_BE_DEPRECATED_ALPHA_APP 100000
#endif

#ifndef __APPLE_BLEACH_SDK__
#ifndef __API_TO_BE_DEPRECATED_BETA
#define __API_TO_BE_DEPRECATED_BETA 100000
#endif
#endif /* __APPLE_BLEACH_SDK__ */

#ifndef __ALPHA_VERSION_MIN_REQUIRED
    #if defined(__has_builtin)
        #if __has_builtin(__is_target_os)
            #if __is_target_os(alpha)
                #define __ALPHA_VERSION_MIN_REQUIRED __ENVIRONMENT_OS_VERSION_MIN_REQUIRED__
                #define __ALPHA_VERSION_MAX_ALLOWED __AV_10_9_1
                /* for compatibility with existing code.  New code should use platform specific checks */
                #define __IPHONE_OS_VERSION_MIN_REQUIRED __IPHONE_2_0
            #endif
        #endif /* __has_builtin(__is_target_os) */
    #endif /* defined(__has_builtin) */
#endif /* __ALPHA_VERSION_MIN_REQUIRED */

#ifndef __APPLE_BLEACH_SDK__
#ifndef __BETA_VERSION_MIN_REQUIRED
    #if defined(__has_builtin)
        #if __has_builtin(__is_target_os)
            #if __is_target_os(beta)
                #define __BETA_VERSION_MIN_REQUIRED __ENVIRONMENT_OS_VERSION_MIN_REQUIRED__
                #define __BETA_VERSION_MAX_ALLOWED __BETA_1_256
            #endif
        #elif  __ENVIRONMENT_BETA_VERSION_MIN_REQUIRED__ 
            #define __BETA_VERSION_MIN_REQUIRED __ENVIRONMENT_BETA_VERSION_MIN_REQUIRED__
            #define __BETA_VERSION_MAX_ALLOWED __BETA_1_256
        #endif /* __has_builtin(__is_target_os) */
    #endif /* defined(__has_builtin) */
#endif /* __BETA_VERSION_MIN_REQUIRED */
#endif /* __APPLE_BLEACH_SDK__ */

#if defined(__has_feature) && defined(__has_attribute)
 #if __has_attribute(availability)
   #define __API_AVAILABLE_PLATFORM_alpha(x) alpha,introduced=x
   #define __API_DEPRECATED_PLATFORM_alpha(x,y) alpha,introduced=x,deprecated=y
   #define __API_OBSOLETED_PLATFORM_alpha(x,y,z) alpha,introduced=x,deprecated=y,obsoleted=z
   #define __API_UNAVAILABLE_PLATFORM_alpha alpha,unavailable
   #define __API_AVAILABLE_PLATFORM_AlphaApp(x) AlphaApp,introduced=x
   #define __API_DEPRECATED_PLATFORM_AlphaApp(x,y) AlphaApp,introduced=x,deprecated=y
   #define __API_OBSOLETED_PLATFORM_AlphaApp(x,y,z) AlphaApp,introduced=x,deprecated=y,obsoleted=z
   #define __API_UNAVAILABLE_PLATFORM_AlphaApp AlphaApp,unavailable
#ifndef __APPLE_BLEACH_SDK__
   #define __API_AVAILABLE_PLATFORM_beta(x) beta,introduced=x
   #define __API_DEPRECATED_PLATFORM_beta(x,y) beta,introduced=x,deprecated=y
   #define __API_OBSOLETED_PLATFORM_beta(x,y,z) beta,introduced=x,deprecated=y,obsoleted=z
   #define __API_UNAVAILABLE_PLATFORM_beta beta,unavailable
   #define __API_AVAILABLE_PLATFORM_b2(x) beta,introduced=x
   #define __API_DEPRECATED_PLATFORM_b2(x,y) beta,introduced=x,deprecated=y
   #define __API_OBSOLETED_PLATFORM_b2(x,y,z) beta,introduced=x,deprecated=y,obsoleted=z
   #define __API_UNAVAILABLE_PLATFORM_b2 beta,unavailable
#endif /* __APPLE_BLEACH_SDK__ */
 #endif /* __has_attribute(availability) */
#endif /* defined(__has_feature) && defined(__has_attribute) */
#define DYLD_ALPHA_VERSION_10_8                         0x000a0800
#define DYLD_ALPHA_VERSION_10_9_1                       0x000a0901

#define DYLD_BD_VERSION_1_0                             0x00010000
#define DYLD_BD_VERSION_1_256                           0x000110000

// dyld_first_os_versions => alpha 10.9.1
#define dyld_first_os_versions                          ({ (dyld_build_version_t){0xffffffff, 0x007e40900}; })

// dyld_second_os_versions => alpha 10.9.1 / beta 1.256
#define dyld_second_os_versions                         ({ (dyld_build_version_t){0xffffffff, 0x007e50a05}; })

#define dyld_platform_version_Alpha_10_8                ({ (dyld_build_version_t){PLATFORM_ALPHA, DYLD_ALPHA_VERSION_10_8}; })
#define dyld_platform_version_Alpha_10_9_1              ({ (dyld_build_version_t){PLATFORM_ALPHA, DYLD_ALPHA_VERSION_10_9_1}; })

#define dyld_platform_version_Beta_1_0                  ({ (dyld_build_version_t){PLATFORM_BP, DYLD_BD_VERSION_1_0}; })
#define dyld_platform_version_Beta_1_256                ({ (dyld_build_version_t){PLATFORM_BP, DYLD_BD_VERSION_1_256}; })


#include <set>
#include <array>
namespace dyld3 {
struct __attribute__((visibility("hidden"))) VersionSetEntry {
    uint32_t set = 0;
    uint32_t alpha = 0;
    uint32_t beta = 0;
    bool operator<(const uint32_t& other) const {
        return set < other;
    }
};

static const std::array<VersionSetEntry, 2> sVersionMap = {{
	{ .set = 0x007e40900, .alpha = 0x000a0901 },
	{ .set = 0x007e50a05, .alpha = 0x000a0901, .beta = 0x000110000 }
}};
};
#define NEW_10_9_1                                       OLD_10_9_1
    #define __I0(m,arg0) __impl(m,arg0)
    #define __I1(m,arg0,arg1) __impl(m,arg0) __impl(m,arg1)
    #define __I2(m,arg0,arg1,arg2) __impl(m,arg0) __impl(m,arg1) __impl(m,arg2)
    #define __I_GET_MACRO_93585900(_0,_1,_2,_3,NAME,...) NAME
    #define API_X(...) __I_GET_MACRO_93585900(__VA_ARGS__,__I2,__I1,__I0,0,0)(__VA_ARGS__)
    #define API_X_BEGIN(...) _Pragma("clang attribute push") __I_GET_MACRO_93585900(__VA_ARGS__,__I2,__I1,__I0,0)(__VA_ARGS__)
    #define API_X_END _Pragma("clang attribute pop")
after
