import com.android.build.api.variant.BuildConfigField
import java.security.MessageDigest
import java.time.Duration
import java.util.Properties
import javax.inject.Inject
import org.gradle.process.ExecOperations
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val repo: File = rootProject.projectDir.resolve("../..").canonicalFile
val vendor = repo.resolve("vendor/inhouse-services-updater")
// Same package, signing key and global versionCode sequence as the published APK (UPDATER.md).
val versionCodeValue = (findProperty("ihn.versionCode") as String?)?.toInt() ?: 31
val versionNameValue = (findProperty("ihn.versionName") as String?) ?: "1.1.0"
val appVersion = Regex("const APP_VERSION = '([^']+)'").find(repo.resolve("index.html").readText())?.groupValues?.get(1) ?: error("APP_VERSION not found")
val signing = Properties().apply { rootProject.file("keystore.properties").takeIf { it.isFile }?.inputStream()?.use(::load) }

android {
    namespace = "com.local.inhousenotes"
    compileSdk = 36
    buildToolsVersion = "36.0.0"
    ndkVersion = "28.2.13676358"
    defaultConfig {
        applicationId = "com.local.inhousenotes"
        minSdk = 24
        targetSdk = 36
        versionCode = versionCodeValue
        versionName = versionNameValue
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        ndk { abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64") }
    }
    signingConfigs {
        if (signing.isNotEmpty()) create("release") {
            storeFile = rootProject.file(signing.getProperty("storeFile"))
            storePassword = signing.getProperty("storePassword")
            keyAlias = signing.getProperty("keyAlias")
            keyPassword = signing.getProperty("keyPassword")
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release")
        }
        // The release code with the debug key: what the emulator suite and the frame benchmarks measure.
        create("benchmark") {
            initWith(getByName("release"))
            signingConfig = signingConfigs.getByName("debug")
            matchingFallbacks += "release"
        }
    }
    for (name in listOf("debug", "benchmark")) sourceSets.getByName(name) { kotlin.srcDir("src/demo/kotlin"); res.srcDir("src/demo/res") }
    buildFeatures { buildConfig = true }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    androidResources { localeFilters += listOf("en", "es") }
    packaging {
        jniLibs.useLegacyPackaging = false
        resources.excludes += listOf("META-INF/*.version", "META-INF/**/LICENSE*", "META-INF/androidx/**", "kotlin/**", "DebugProbesKt.bin", "okhttp3/internal/publicsuffix/**")
    }
    testOptions {
        unitTests.isIncludeAndroidResources = true
        unitTests.all { test ->
            test.maxHeapSize = "2g"
            test.systemProperty("robolectric.graphicsMode", "NATIVE")
            test.systemProperty("robolectric.pixelCopyRenderMode", "hardware")
            test.systemProperty("robolectric.dependency.repo.url", "https://maven-central.storage-download.googleapis.com/maven2")
            test.systemProperty("ihn.repo", repo.path)
            (findProperty("ihn.states") as String?)?.let { test.systemProperty("ihn.states", it) }
            test.systemProperty("ihn.shots", layout.buildDirectory.dir("shots").get().asFile.path)
            // `native/build-android.sh --host`, then `-Pihn.host=true --tests '*RealCoreTest'`: the real core in these tests.
            if ((findProperty("ihn.host") as String?) == "true") {
                test.systemProperty("java.library.path", layout.buildDirectory.dir("host").get().asFile.path)
                test.inputs.dir(layout.buildDirectory.dir("host"))
                test.timeout.set(Duration.ofMinutes(6))
            }
            test.jvmArgs("-XX:+EnableDynamicAgentLoading", "--add-opens=java.base/java.lang=ALL-UNNAMED", "--add-opens=java.base/java.nio=ALL-UNNAMED")
            test.testLogging {
                events("failed")
                exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
            }
        }
    }
    lint {
        abortOnError = true
        checkReleaseBuilds = false
        disable += listOf("RequestInstallPackagesPolicy", "GradleDependency", "AndroidGradlePluginVersion", "ExportedContentProvider")
    }
}

kotlin { compilerOptions { jvmTarget.set(JvmTarget.JVM_17); freeCompilerArgs.add("-Xjvm-default=all") } }

/** Compiles the shared updater and session sources exactly as vendored: every file must match its locked hash. */
abstract class VendorSources : DefaultTask() {
    @get:InputDirectory @get:PathSensitive(PathSensitivity.RELATIVE) abstract val vendorDir: DirectoryProperty
    @get:InputFiles @get:PathSensitive(PathSensitivity.NAME_ONLY) abstract val locks: ConfigurableFileCollection
    /** Path below the vendor directory → package directory. */
    @get:Input abstract val sources: MapProperty<String, String>
    @get:OutputDirectory abstract val out: DirectoryProperty
    @TaskAction fun run() {
        val root = out.get().asFile
        root.deleteRecursively()
        val locked = locks.files.joinToString("\n") { it.readText() }
        for ((path, target) in sources.get()) {
            val bytes = vendorDir.get().asFile.resolve(path).readBytes()
            val hash = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
            check(Regex(Regex.escape("inhouse-services-updater/$path") + "\"[^}]*" + hash).containsMatchIn(locked)) {
                "Updater drift: $path. Read vendor/inhouse-services-updater/FROZEN_INSTALLER.md."
            }
            root.resolve(target).apply { mkdirs() }.resolve(path.substringAfterLast('/')).writeBytes(bytes)
        }
    }
}

/** Fonts and the few raster icons of the site, below the same relative paths. */
abstract class SiteAssets : DefaultTask() {
    @get:InputFiles @get:PathSensitive(PathSensitivity.NAME_ONLY) abstract val fonts: ConfigurableFileCollection
    @get:InputFiles @get:PathSensitive(PathSensitivity.NAME_ONLY) abstract val icons: ConfigurableFileCollection
    @get:OutputDirectory abstract val out: DirectoryProperty
    @TaskAction fun run() {
        val root = out.get().asFile
        root.deleteRecursively()
        fonts.forEach { it.copyTo(root.resolve("fonts/${it.name}")) }
        icons.forEach { it.copyTo(root.resolve("icons/${it.name}")) }
    }
}

val updaterPackage = "com/inhouse/services/updater"
val vendorSources = tasks.register<VendorSources>("vendorSources") {
    vendorDir.set(vendor)
    locks.from(repo.resolve("inhouse-updater.lock.json"), repo.resolve("inhouse-oauth.lock.json"))
    // The WebView hosts (NativeUpdates, UpdateActivity, UpdateAssetClient, GoogleSessionBridge) are not part of this app.
    sources.set(
        listOf(
            "PhotosUpdateInstaller.kt", "UpdateFileProvider.java", "UpdateState.java", "InstallState.java",
            "InstallResultPolicy.java", "InstallActivity.java", "InstallReceiver.java",
        ).associate { "android/$it" to updaterPackage } + ("auth/GoogleSessionProvider.java" to "com/inhouse/services/oauth"),
    )
}
val siteAssets = tasks.register<SiteAssets>("siteAssets") {
    fonts.from(fileTree(repo.resolve("vendor/fonts")) { include("*.ttf") })
    icons.from(fileTree(repo.resolve("icons")) { include("*.png") })
}

androidComponents.onVariants { variant ->
    variant.sources.java?.addGeneratedSourceDirectory(vendorSources, VendorSources::out)
    variant.sources.assets?.addGeneratedSourceDirectory(siteAssets, SiteAssets::out)
    variant.buildConfigFields?.put("APP_VERSION", BuildConfigField("String", "\"$appVersion\"", "Version of the shared interface"))
}

// Builds libihn.so with cargo and the NDK. `-Pihn.rust=false` skips it (debug builds then show the demo scene).

abstract class CargoBuild : DefaultTask() {
    @get:Inject abstract val exec: ExecOperations
    @get:Input abstract val abis: MapProperty<String, String>
    @get:Input abstract val features: Property<String>
    @get:Internal abstract val workspace: DirectoryProperty
    @get:Internal abstract val target: DirectoryProperty
    @get:Internal abstract val ndk: DirectoryProperty
    @get:OutputDirectory abstract val out: DirectoryProperty

    @TaskAction fun run() {
        val bin = ndk.get().asFile.resolve("toolchains/llvm/prebuilt").listFiles()!!.first { it.isDirectory }.resolve("bin")
        for ((abi, triple) in abis.get()) {
            val clang = bin.resolve((if (triple.startsWith("armv7")) "armv7a-linux-androideabi" else triple) + "24-clang").path
            val key = triple.replace('-', '_')
            exec.exec {
                workingDir = workspace.get().asFile
                environment("CARGO_TARGET_DIR", target.get().asFile.path)
                environment("CARGO_TARGET_${key.uppercase()}_LINKER", clang)
                environment("CARGO_TARGET_${key.uppercase()}_RUSTFLAGS", "-C link-arg=-Wl,-z,max-page-size=16384 -C link-arg=-Wl,-z,common-page-size=16384 -C link-arg=-Wl,--strip-all")
                environment("CC_$key", clang)
                environment("CARGO_PROFILE_RELEASE_PANIC", "unwind") // the engine contains its panics
                environment("AR_$key", bin.resolve("llvm-ar").path)
                commandLine(listOf("cargo", "build", "--release", "--locked", "-p", "ihn-jni", "--no-default-features", "--features", features.get(), "--target", triple))
            }
            target.get().asFile.resolve("$triple/release/libihn.so").copyTo(out.get().asFile.resolve("$abi/libihn.so"), overwrite = true)
        }
    }
}

val nativeDir: File = rootProject.projectDir.resolve("..").canonicalFile
val withRust = (findProperty("ihn.rust") as String?)?.toBoolean()
    ?: nativeDir.resolve("crates/ihn-jni/src").walk().any { it.extension == "rs" && it.readText().contains("NativeCore_create") }
if (withRust) {
    val triples = mapOf("arm64-v8a" to "aarch64-linux-android", "armeabi-v7a" to "armv7-linux-androideabi", "x86_64" to "x86_64-linux-android")
    val cargo = tasks.register<CargoBuild>("cargoBuild") {
        abis.set((findProperty("ihn.abis") as String? ?: "arm64-v8a,armeabi-v7a,x86_64").split(',').associateWith { triples.getValue(it) })
        features.set(findProperty("ihn.features") as String? ?: "ui")
        workspace.set(nativeDir)
        target.set(file(System.getenv("CARGO_TARGET_DIR") ?: layout.buildDirectory.dir("cargo").get().asFile.path))
        ndk.set(android.sdkDirectory.resolve("ndk/${android.ndkVersion}"))
        out.set(layout.buildDirectory.dir("jniLibs"))
        outputs.upToDateWhen { false } // cargo knows better
    }
    android.sourceSets.getByName("main").jniLibs.setSrcDirs(listOf(layout.buildDirectory.dir("jniLibs"))) // not the output of build-android.sh
    tasks.matching { it.name.startsWith("merge") && it.name.endsWith("JniLibFolders") }.configureEach { dependsOn(cargo) }
}

dependencies {
    implementation("androidx.core:core:1.17.0")
    implementation("androidx.activity:activity:1.11.0")
    implementation("androidx.browser:browser:1.9.0")
    implementation("androidx.work:work-runtime:2.11.0")
    implementation("androidx.graphics:graphics-core:1.0.4")
    implementation("com.squareup.okhttp3:okhttp:4.12.0")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.16.1")
    testImplementation("androidx.test:core:1.7.0")
    testImplementation("androidx.work:work-testing:2.11.0")
    testImplementation("com.squareup.okhttp3:mockwebserver:4.12.0")
    androidTestImplementation("androidx.test:core:1.7.0")
    androidTestImplementation("androidx.test:runner:1.7.0")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
    androidTestImplementation("androidx.test.uiautomator:uiautomator:2.3.0")
}
