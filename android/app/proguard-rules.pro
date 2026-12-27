# Keep UniFFI / JNA bindings and callback interfaces intact under R8
-keep class com.sun.jna.** { *; }
-keep interface com.sun.jna.** { *; }
-dontwarn com.sun.jna.**
-keep class uniffi.** { *; }
-keep interface uniffi.** { *; }
-keep class * implements uniffi.ekip_android.AndroidSecretStore { *; }
-keepattributes *Annotation*,Signature,InnerClasses,EnclosingMethod

# Keep ZXing QR decoder internals
-keep class com.google.zxing.** { *; }
-dontwarn com.google.zxing.**
