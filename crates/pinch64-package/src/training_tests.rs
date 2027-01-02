// SPDX-License-Identifier: GPL-3.0-or-later
//! Substitute only the child executables. Check the complete command and
//! environment passed to the generator, trainer and both profile merges.

use super::*;
use crate::source::Revision;

fn stub(path: &Path, script: &str) -> Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    crate::program::write_program(path, &format!("#!/bin/sh\nset -eu\n{script}\n"));
    Ok(())
}

fn exercise(fault: &str) -> Result<Value> {
    let dir = tempfile::Builder::new().prefix("PGO checks ").tempdir()?;
    let root = dir.path();
    let revision = Revision {
        repo: root.into(),
        commit: "a".repeat(40),
        renderer: "b".repeat(40),
        epoch: 1,
    };
    let mut build = Build {
        revision: &revision,
        platform: Platform::Linux,
        work: root.into(),
        source: root.join("src"),
        target: root.join("final"),
        home: root.join("home"),
        offline: true,
        vars: BTreeMap::new(),
    };
    let scene = build.source.join(SCENE);
    fs::create_dir_all(scene.parent().unwrap())?;
    fs::write(scene, b"scene")?;
    build.set("PATH", format!("{}:/bin:/usr/bin", root.display()));
    build.set("TEST_ROOT", root);
    build.set("FAULT", fault);
    build.set("PINCH64_TEST", "local");
    build.set("LLVM_PROFILE_FILE", "local");
    build.set("CARGO_ENCODED_RUSTFLAGS", "--remap-path-prefix=/a=/b");
    stub(&root.join("rustc"), r#"echo "$TEST_ROOT""#)?;
    stub(
        &root.join("cargo"),
        r#"
test -z "${PINCH64_TEST-}${LLVM_PROFILE_FILE-}"
test "$PWD" = "$TEST_ROOT/src"
case "$1" in
build)
  test "$CARGO_TARGET_DIR" = "$TEST_ROOT/pgo-target"
  test "$CARGO_BUILD_BUILD_DIR" = "$CARGO_TARGET_DIR"
  printf %s "$CARGO_ENCODED_RUSTFLAGS" > "$TEST_ROOT/flags"
  destination="$CARGO_TARGET_DIR/release"
  mkdir -p "$destination"
  cp "$TEST_ROOT/run" "$destination/pinch64-trainer" ;;
run)
  test "$2 $3 $4 $5 $6" = "--quiet --frozen -p pinch64-fixtures --"
  test "$7" = "$TEST_ROOT/pgo-images"
  mkdir "$7"
  if test "$FAULT" != empty; then touch "$7/b.z64" "$7/a.z64"; fi ;;
*) exit 1 ;;
esac"#,
    )?;
    stub(
        &root.join("run"),
        r#"
test -z "${PINCH64_TEST-}"
test "$PWD" = "$TEST_ROOT/pgo-images"
printf '%s\n' "$*" >> "$TEST_ROOT/log"
if test "$FAULT" != missing; then touch "$LLVM_PROFILE_FILE"; fi
if test "$7" = --compile-cpu && test "$FAULT" != engine && test "$FAULT" != interpreted; then
  echo '{"engine":"fast","cpu_compilation":{"instructions":1}}'
elif test "$6" = --fast && test "$FAULT" != engine; then
  echo '{"engine":"fast"}'
elif test "$FAULT" = null-engine; then
  echo '{"engine":null}'
elif test "$FAULT" = array; then
  echo '[]'
else
  echo '{}'
fi"#,
    )?;
    stub(
        &root.join("lib/rustlib/x86_64-unknown-linux-gnu/bin/llvm-profdata"),
        r#"
test -z "${PINCH64_TEST-}${LLVM_PROFILE_FILE-}"
if test "$1" = --version; then echo "LLVM version 23.1.5-rust"; exit; fi
test "$1" = merge
if test "$2" = --text; then
  test "$3" = --num-threads=1
  test "$4" = '--no-function=cranelift|RandomState|init_get10init_inner'
  test "$5" = -o
  echo merged > "$6"
  shift 6
  for profile; do test -f "$profile"; echo "${profile##*/}"; done > "$TEST_ROOT/profiles"
else
  test "$2" = -o
  test "$3" = "$TEST_ROOT/training.profdata"
  test "$4" = "$TEST_ROOT/training.proftext"
  cp "$4" "$3"
fi"#,
    )?;
    let result = train(
        &mut build,
        &["build", "--locked", "--release", "-p", "pinch64-libretro"],
    )?;
    let flags = "--remap-path-prefix=/a=/b\x1f-Cprofile-";
    assert_eq!(
        fs::read_to_string(root.join("flags"))?,
        format!("{flags}generate={}/pgo-raw", root.display())
    );
    assert_eq!(
        build.get("CARGO_ENCODED_RUSTFLAGS", ""),
        format!("{flags}use={}/training.profdata", root.display())
    );
    assert_eq!(fs::read(root.join("pgo-images/training.z64"))?, b"scene");
    assert_eq!(
        fs::read_to_string(root.join("profiles"))?,
        "a-fast.profraw\na-exact.profraw\nb-fast.profraw\nb-exact.profraw\ntraining-fast.profraw\ntraining-exact.profraw\n"
    );
    let mut expected = String::new();
    for (name, count) in [("a", 45), ("b", 45), ("training", 300)] {
        let fast = match name {
            "training" => " --fast --compile-cpu check",
            _ => " --fast",
        };
        for option in [fast, ""] {
            expected.push_str(&format!("cartridge run --format json --discard-draws{option} --fields {count} --memory 0:4194304 {name}.z64\n"));
        }
    }
    assert_eq!(fs::read_to_string(root.join("log"))?, expected);
    assert!(!root.join("pgo-target").exists() && !root.join("pgo-raw").exists());
    assert_eq!(result["inputs"], json!(["a.z64", "b.z64", "training.z64"]));
    assert_eq!(result["llvm_profdata"], "LLVM version 23.1.5-rust");
    assert_eq!(
        result["profile_text_sha256"],
        sha256(&root.join("training.profdata"))?
    );
    Ok(result)
}

#[test]
fn training_is_relocatable_and_excludes_ambient_overrides() -> Result<()> {
    assert_eq!(exercise("")?, exercise("")?);
    Ok(())
}

#[test]
fn training_requires_images_profiles_and_both_engines() {
    for (fault, expected) in [
        ("empty", "unexpected public training fixture set"),
        ("missing", "training wrote no fast profile"),
        ("engine", "did not run on the fast engine"),
        (
            "interpreted",
            "unexpected CPU compilation in training on the fast engine",
        ),
        ("null-engine", "did not run on the exact engine"),
        ("array", "did not run on the exact engine"),
    ] {
        let error = exercise(fault).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
    }
}
