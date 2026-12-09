# R8 for release builds: what is reached by name from native code or by reflection stays.

# The core's Kotlin side (UniFFI) binds its functions and callbacks through JNA by name.
-keep class uniffi.** { *; }
-keep class com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.** { public *; }
-dontwarn java.awt.**

# rustls-platform-verifier: the core calls the system's certificate checks by class name.
-keep, includedescriptorclasses class org.rustls.platformverifier.** { *; }

# Called from the core over JNI by name (Java_dev_detour_android_core_Native_init).
-keep class dev.detour.android.core.Native { *; }

# The QR scanner (ML Kit) finds its parts by class name and makes them with no arguments.
-keep class * implements com.google.firebase.components.ComponentRegistrar { public <init>(); }
