# Keep JNA, its native interfaces and Structure subclasses used by UniFFI.
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class * extends com.sun.jna.Structure { *; }

# Keep generated UniFFI bindings and native bridge entry points.
-keep class uniffi.** { *; }

# Keep annotations, generic signatures, enclosing class metadata, and source lines for crash reports.
-keepattributes *Annotation*,Signature,InnerClasses,EnclosingMethod,SourceFile,LineNumberTable

# JNA references java.awt types that are absent on Android.
-dontwarn java.awt.**

# Keep readable class and method names for problem-report stack traces.
-dontobfuscate
