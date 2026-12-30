# SPDX-License-Identifier: GPL-3.0-or-later
"""Check both Android configurations on a prepared Linux host. No device access."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
import zipfile

ANDROID = Path(__file__).resolve().parent
ROOT = ANDROID.parent
BUILD = ANDROID / "app/build"
PACKAGE = "io.github.boburning.pinch64"
LIBRARY = "libpinch64_android.so"
MACHINES = {"arm64-v8a": "AArch64", "x86_64": "Advanced Micro Devices X86-64"}
JNI_METHODS = ("load", "runField", "copyFrame", "haltReason", "videoError", "traceLine",
               "reset", "saveState", "writePrivateFile", "restoreState", "release", "fieldRate")
# Keep the named regressions even if a Gradle filter reports fewer tests and zero skips.
REQUIRED_TESTS = {
    "AudioFocusTest": {
        "everyFailedRequestReleasesItsListenerAndAGrantLastsUntilStop",
    },
    "ControllerInputTest": {
        "fixtureButtonsComeFromTheDesktopKeys",
        "everyButtonBitHasOneGamepadButtonOrRightStickDirection",
        "theStickIsUpPositiveAndSaturates",
        "hatAxesPressTheDPadAndTheTriggerPressesZ",
        "clearingReleasesHeldKeysAndCentresTheAxes",
        "otherKeysAreNotTaken",
    },
    "DiagnosticViewModelTest": {
        "clearingReleasesTheLiveSessionOnce",
        "aProgramThatDoesNotLoadKeepsTheCurrentSession",
        "fieldsRunOnlyWhileRequestedAtTheNominalRate",
        "overdueFieldsLetQueuedStateCommandsFinishInOrderBeforeTheNextField",
        "aHaltIsReportedAndFieldsContinueToBeRequested",
        "aScanoutThatIsNotShownIsReportedUntilAFrameIsShownAgain",
        "anUnrelatedErrorWithScanoutWordingSurvivesTheNextFrame",
        "aMissingDocumentPickerLeavesTheCurrentProgramRunning",
        "documentReadsReportTheirFailuresThroughTheScreen",
        "statesAreSavedToAndLoadedFromTheStore",
        "storageAndRestoreFailuresAreReportedAndChangeNothing",
        "aVisibleButUnconfirmedSaveIsReportedUntilRetrySucceeds",
        "saveResultsSurviveHaltedFields",
        "saveResultsSurviveUnsupportedScanouts",
        "theLastChosenDocumentIsTheOneThatOpens",
        "aLateCandidateCannotDisplaceTheLiveSessionAfterANewerReadFailure",
        "aLateRefusalCannotDisplaceTheNewerReadError",
        "theNewerLoadReplacesTheOriginalOnlyAfterTheObsoleteCandidateIsReleased",
        "clearingDuringLoadDiscardsTheCandidateBeforeReleasingTheOriginal",
        "anAbandonedReadThatFailsLateDoesNotReportOverTheNewerDocument",
    },
    "DocumentChoiceTest": {
        "aProviderPipeWithAnIdleWriterIsRejectedBeforeReadingAndRetryWorks",
        "onlyTheDeclaredSliceIsReadEvenWithShortTransfers",
        "aRangeOutsideTheFileOrOverBudgetNeverReads",
        "aShortOrChangedGameNeverReturnsItsPrefix",
        "aLostGrantOrInterruptedProviderCannotPublishButRetryWorks",
        "cancellationAfterAChunkCannotPublishOrReadAnotherChunk",
        "aResultBeforeThePickerLaunchesCannotStartARead",
        "anInterruptedLaunchStaysCanceledAcrossReturnAndRetry",
        "aBackgroundClickOrAnUnavailableWindowCannotLaunch",
        "rejectedLaunchAndObsoleteResultsCannotReplaceTheNextDocument",
        "onlyTheWorkerClosingAPlayedGameCanOfferItsFile",
        "destroyedActivityCannotPublishAReadOrKeepAnUnreadResult",
    },
    "FileShortcutTest": {
        "coldReopenRequiresTheSameBytesAndThePersistedGrant",
        "aProfileOrEncodedAuthorityCannotLeaveAnUntrackedGrant",
        "neverAdoptAnExistingPermissionOrReplaceAnotherShortcut",
        "interruptedWritesNeverTakeAccessWithoutAConfirmedOwner",
        "destructionBeforeThePermissionCallCannotTakeOrReleaseIt",
        "forgetVerifiesReleaseBeforeClearingAndCanBeRetried",
        "aStaleConfirmationCannotRemoveTheNewShortcut",
        "aDamagedRecordCannotSelectADifferentPermission",
    },
    "NativeLibraryTest": {
        "aRefusedCheckpointRetainsTheOriginalAndRetryPublishesACompleteState",
        "theFixturePresentsItsReadmePictures",
        "aRestoredStateContinuesWithTheSameTrace",
        "rejectionsThrowAndLeaveTheSessionUsable",
    },
    "StorageTest": {
        "aLegacyBackupWinsOverAnInterruptedBaseAndNewIsNeverPromoted",
        "anUncertainBackupBlocksReadingAndWritingTheBase",
        "anAliasedBackupCannotRollBackTheNextSave",
        "aDocumentUpToTheLimitIsReadWhole",
        "aLargerDocumentIsRefused",
        "aStalledProviderCannotSpinOnAnEmptyRead",
        "aCanceledReadStopsBetweenChunks",
    },
}
GAME_ONLY = {"AudioFocusTest", "DocumentChoiceTest", "FileShortcutTest"}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def read(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True)


def checkout(revision):
    require(read("git", "rev-parse", "HEAD").strip() == revision, "wrong revision")
    require(not read("git", "status", "--porcelain", "-uall", "--ignore-submodules=none"),
            "dirty checkout")
    require(read("git", "submodule", "status", "--", "third_party/parallel-rdp-standalone")
            .startswith(" "), "initialize the pinned renderer submodule")


def reports(build, game):
    suites = {}
    for path in (build / "test-results/testDebugUnitTest").glob("TEST-*.xml"):
        suite = ET.parse(path).getroot()
        name = suite.attrib["name"]
        require(suite.tag == "testsuite" and name not in suites, f"unexpected suite {name}")
        for key in ("skipped", "failures", "errors"):
            require(int(suite.attrib[key]) == 0, f"{name} has {key}")
        cases = suite.findall("testcase")
        methods = {case.attrib["name"] for case in cases}
        require(len(methods) == len(cases) == int(suite.attrib["tests"]) > 0,
                f"incomplete or repeated tests in {name}")
        for case in cases:
            require(case.get("classname") == name and not any(
                case.find(tag) is not None for tag in ("failure", "error", "skipped")
            ), f"unsuccessful test in {name}")
        suites[name] = methods

    for name, expected in REQUIRED_TESTS.items():
        suite = PACKAGE + "." + name
        if name in GAME_ONLY and not game:
            require(suite not in suites, f"unexpected game suite {name}")
            continue
        missing = expected - suites.get(suite, set())
        require(not missing, f"missing {name} tests: {sorted(missing)}")
    jni = suites[PACKAGE + ".NativeLibraryTest"]

    lint = ET.parse(build / "reports/lint-results-debug.xml").getroot()
    require(lint.tag == "issues", "missing lint results")
    issues = lint.findall("issue")
    require(all(i.get("severity") in ("Warning", "Information") for i in issues),
            "lint reported an error or unknown severity")
    return {"jvm_passed": sum(map(len, suites.values())), "jni_passed": sorted(jni),
            "lint_warnings": sum(i.get("severity") == "Warning" for i in issues)}


def check_elf(info, abi, game):
    require(re.search(r"Class:\s+ELF64\b", info) and re.search(r"Type:\s+DYN\b", info)
            and re.search(r"Machine:\s+" + re.escape(MACHINES[abi]) + r"\s*$", info, re.M),
            f"wrong library type for {abi}")
    alignments = [int(row.split()[-1], 16) for row in info.splitlines()
                  if row.lstrip().startswith("LOAD ")]
    require(alignments and min(alignments) >= 16384, f"bad LOAD alignment for {abi}")
    exports = set(re.findall(r"\bFUNC\s+GLOBAL\s+DEFAULT\s+\d+\s+(\w+)", info))
    for method in JNI_METHODS:
        require(f"Java_io_github_boburning_pinch64_Native_{method}" in exports,
                f"missing JNI {method} on {abi}")
    require(("ANativeActivity_onCreate" in exports) == game, f"wrong activity entry on {abi}")


def check_apk(apk, sdk, game, scratch):
    tools = sdk / "build-tools/36.0.0"
    readelf = sdk / "ndk/30.0.16248370/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-readelf"
    read(tools / "zipalign", "-c", "-P", "16", "4", apk)
    badging = read(tools / "aapt", "dump", "badging", apk)
    launchers = re.findall(r"^launchable-activity: name='([^']+)'", badging, re.M)
    expected = [PACKAGE + ".MainActivity"]
    if game:
        expected.append(PACKAGE + ".CartridgeActivity")
    require(sorted(launchers) == sorted(expected), f"wrong launchers in {apk.name}")

    libraries = {}
    with zipfile.ZipFile(apk) as archive:
        members = sorted(n for n in archive.namelist() if n.startswith("lib/") and n.endswith(".so"))
        require(members == sorted(f"lib/{abi}/{LIBRARY}" for abi in MACHINES),
                f"wrong native libraries in {apk.name}")
        for abi in MACHINES:
            data = archive.read(f"lib/{abi}/{LIBRARY}")
            library = scratch / LIBRARY
            library.write_bytes(data)
            check_elf(read(readelf, "-W", "-h", "-l", "--dyn-syms", library), abi, game)
            libraries[abi] = hashlib.sha256(data).hexdigest()
    return {"apk_sha256": hashlib.sha256(apk.read_bytes()).hexdigest(),
            "library_sha256": libraries, "launchers": launchers}


def run(*args, cwd=ROOT, **env):
    subprocess.run(args, cwd=cwd, env={**os.environ, "CARGO_NET_OFFLINE": "true", **env},
                   stdout=sys.stderr, check=True)


def configuration(sdk, host, game):
    # A missing task or NO-SOURCE cannot leave a previous green report behind.
    with tempfile.TemporaryDirectory(dir=BUILD, prefix="check-") as directory:
        build = Path(directory)
        run("./gradlew", "--offline", "--no-daemon", "--no-build-cache",
            "--no-configuration-cache", "--rerun-tasks", "--dependency-verification=strict",
            f"-Ppinch64.checkDir={build.name}", f"-Ppinch64.hostLibrary={host}",
            f"-Ppinch64.game={str(game).lower()}", ":app:assembleDebug",
            *([] if game else [":app:assembleRelease"]),
            ":app:testDebugUnitTest", ":app:lintDebug", cwd=ANDROID)
        results = reports(build, game)
        apk = build / "outputs/apk"
        results["debug"] = check_apk(apk / "debug/app-debug.apk", sdk, game, build)
        if not game:
            results["release_unsigned"] = check_apk(
                apk / "release/app-release-unsigned.apk", sdk, game, build)
        return results


def verify(revision, result):
    checkout(revision)
    require(os.environ.get("ANDROID_HOME"), "set ANDROID_HOME")
    sdk = Path(os.environ["ANDROID_HOME"]).resolve()
    BUILD.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=BUILD, prefix="host-") as directory:
        run("cargo", "build", "--frozen", "-p", "pinch64-android", "--lib",
            CARGO_TARGET_DIR=directory, CARGO_BUILD_BUILD_DIR=directory)
        host = Path(directory) / "debug" / LIBRARY
        result["host_sha256"] = hashlib.sha256(host.read_bytes()).hexdigest()
        for game in (False, True):
            name = "game" if game else "diagnostic"
            result[name] = configuration(sdk, host, game)
    checkout(revision)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("revision", help="full commit ID of the trusted clean checkout")
    args = parser.parse_args()
    result = {"revision": args.revision, "outcome": "failed"}
    try:
        verify(args.revision, result)
    except (OSError, ValueError, KeyError, ET.ParseError, subprocess.CalledProcessError,
            zipfile.BadZipFile) as error:
        print(error, file=sys.stderr)
        print(json.dumps(result, indent=2))
        return 1
    result["outcome"] = "pass"
    print(json.dumps(result, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
