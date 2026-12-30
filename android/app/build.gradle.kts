// SPDX-License-Identifier: GPL-3.0-or-later
import java.security.MessageDigest

plugins {
    id("com.android.application")
}

/// The ABIs cargo-ndk builds: 64-bit ARM devices and the x86_64 emulator.
val abis = listOf("arm64-v8a", "x86_64")
val minSdkVersion = 26
// Only the optional game build needs the renderer submodule and Slint.
val game = providers.gradleProperty("pinch64.game").orNull == "true"
val repositoryRoot = rootDir.parentFile
// The local build check gives each configuration a fresh directory. Never
// reuse its test reports or replace the APK used for a USB session.
providers.gradleProperty("pinch64.checkDir").orNull?.let { name ->
    require(name.matches(Regex("check-[a-z0-9_]+")))
    layout.buildDirectory.set(file("build/$name"))
}
val nativeLibraries = layout.buildDirectory.dir(
    if (game) "cargo-ndk/game/jniLibs" else "cargo-ndk/jniLibs",
)
val cargoOutput = layout.buildDirectory.dir("cargo-ndk/target")

android {
    namespace = "io.github.boburning.pinch64"
    compileSdk = providers.gradleProperty("pinch64.compileSdk").get().toInt()
    buildToolsVersion = providers.gradleProperty("pinch64.buildToolsVersion").get()
    // The NDK cargo-ndk links with; also used by AGP to strip the libraries.
    ndkVersion = providers.gradleProperty("pinch64.ndkVersion").get()

    defaultConfig {
        applicationId = "io.github.boburning.pinch64"
        minSdk = minSdkVersion
        targetSdk = 37
        versionCode = 1
        versionName = "0.1.0"
        ndk { abiFilters += abis }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    sourceSets.getByName("main").jniLibs.directories.add(nativeLibraries.get().asFile.path)

    if (game) {
        sourceSets.getByName("debug") {
            manifest.srcFile("src/game/AndroidManifest.xml")
            kotlin.directories.add("src/game/kotlin")
        }
        sourceSets.getByName("testDebug") {
            kotlin.directories.add("src/gameTest/kotlin")
        }
    }

    testOptions.unitTests.all { test ->
        // The JVM test of the native methods loads the host build of the
        // library; without this property it is skipped (and reported so).
        providers.gradleProperty("pinch64.hostLibrary").orNull?.let {
            test.systemProperty("pinch64.hostLibrary", it)
        }
        test.systemProperty(
            "pinch64.program",
            File(repositoryRoot, "cases/m1-input-video-audio/program.bin").path,
        )
    }
}

// The optional launcher and its larger library are development-only.
if (game) {
    androidComponents.beforeVariants(androidComponents.selector().withBuildType("release")) {
        it.enable = false
    }
}

/// Build libpinch64_android.so for each ABI with cargo-ndk, from the
/// repository's Cargo workspace and lockfile.
val cargoNdk = tasks.register<Exec>("cargoNdk") {
    workingDir = repositoryRoot
    val ndk = androidComponents.sdkComponents.ndkDirectory
    val archives = File(repositoryRoot, ".local/skia")
    val checksums = File(rootDir, "skia.sha256")
    val bootClasspath = androidComponents.sdkComponents.bootClasspath
    doFirst {
        environment("ANDROID_NDK_HOME", ndk.get().asFile.path)
        if (game) {
            // skia-bindings uses its own binary cache outside Gradle and Cargo.
            // Check both ABI archives before either can be consumed.
            checksums.readLines().forEach { line ->
                val (expected, name) = line.split("  ")
                val archive = File(archives, name)
                check(archive.isFile) { "Missing $name. See android/README.md." }
                val actual = MessageDigest.getInstance("SHA-256").digest(archive.readBytes())
                check(actual.toHexString() == expected) { "Wrong Skia digest for $name" }
            }
            environment("SKIA_BINARIES_URL", "file://${archives.absolutePath}/skia-binaries-{key}.tar.gz")
            // android-build 0.1.4 does not recognize the android-37.0 directory.
            environment("ANDROID_JAR", bootClasspath.get().single { it.asFile.name == "android.jar" }.asFile.path)
            environment("ANDROID_NDK_ROOT", ndk.get().asFile.path)
        }
        // cargo-ndk uses Cargo metadata to locate the libraries it stages.
        val output = cargoOutput.get().asFile.path
        environment("CARGO_TARGET_DIR", output)
        environment("CARGO_BUILD_BUILD_DIR", output)
    }
    commandLine(
        listOf("cargo", "ndk") + abis.flatMap { listOf("-t", it) } +
            listOf(
                "-P", minSdkVersion.toString(),
                "-o", nativeLibraries.get().asFile.path,
                "build", "--locked", "--release", "-p", "pinch64-android",
            ) + if (game) listOf("--features", "game") else emptyList(),
    )
    outputs.dir(nativeLibraries)
    outputs.upToDateWhen { false }
}
tasks.named("preBuild") { dependsOn(cargoNdk) }

dependencyLocking {
    lockAllConfigurations()
    lockMode = LockMode.STRICT
}

dependencies {
    implementation("androidx.activity:activity-ktx:1.13.0")
    implementation("androidx.lifecycle:lifecycle-viewmodel-ktx:2.11.1")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.11.1")
    testImplementation("junit:junit:4.13.2")
    // The activity and view model use coroutines directly. Keep the JVM test
    // tools on the same version as the runtime shipped with the APK.
    val coroutinesVersion = "1.9.0"
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:$coroutinesVersion")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:$coroutinesVersion")
}
