# Rust looks these up by name (ihn-jni).
-keep class com.local.inhousenotes.core.NativeCore { *; }
-keep interface com.local.inhousenotes.core.Platform { *; }
-keepclassmembers class * implements com.local.inhousenotes.core.Platform {
    void wake(); void request(int, int, byte[]); java.lang.String intl(int, java.lang.String); void log(int, java.lang.String);
}
-repackageclasses ''
-dontwarn org.conscrypt.**
-dontwarn org.bouncycastle.**
-dontwarn org.openjsse.**
-dontwarn org.jetbrains.annotations.**
# WorkManager stores the name.
-keep class com.local.inhousenotes.InhouseSyncWorker { <init>(...); }
