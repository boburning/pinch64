// SPDX-License-Identifier: GPL-3.0-or-later
buildscript {
    configurations.classpath {
        resolutionStrategy.activateDependencyLocking()
    }
}

plugins {
    // AGP 9 compiles Kotlin itself (built-in Kotlin); the separate Kotlin
    // Android plugin is not applied.
    id("com.android.application") version "9.5.3" apply false
}
