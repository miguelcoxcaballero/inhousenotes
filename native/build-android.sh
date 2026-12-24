#!/usr/bin/env bash
# Builds libihn.so for the APK and, with --host, for this machine (Robolectric tests).
#
#   native/build-android.sh [--host] [--testapi] [--debug] [abi…]
#
# ABIs: arm64-v8a armeabi-v7a x86_64 (default: all). Output: native/android/app/src/main/jniLibs/<abi>/libihn.so and
# native/android/app/build/host/libihn.so. Needs rustup targets and the NDK ($ANDROID_NDK_HOME, else the newest one of the SDK).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
api=24 profile=release features=ui host=0 abis=()
for a in "$@"; do
  case $a in
    --host) host=1 ;;
    --testapi) features+=,testapi ;;
    --debug) profile=dev ;;
    *) abis+=("$a") ;;
  esac
done
((host || ${#abis[@]})) || abis=(arm64-v8a armeabi-v7a x86_64)

# Panics must unwind to the engine, which contains them; `abort` would take the whole app down.
export CARGO_PROFILE_RELEASE_PANIC=unwind
target=${CARGO_TARGET_DIR:-$here/target}
dir=$profile; [ "$profile" = dev ] && dir=debug
build() { cargo build --manifest-path "$here/Cargo.toml" --locked -p ihn-jni --no-default-features --features "$features" --profile "$profile" "$@"; }

if ((${#abis[@]})); then
  ndk=${ANDROID_NDK_HOME:-$(ls -d "${ANDROID_HOME:-$HOME/android-sdk}"/ndk/* | sort -V | tail -1)}
  bin=$(echo "$ndk"/toolchains/llvm/prebuilt/*/bin)
  for abi in "${abis[@]}"; do
    case $abi in
      arm64-v8a) triple=aarch64-linux-android clang=aarch64-linux-android ;;
      armeabi-v7a) triple=armv7-linux-androideabi clang=armv7a-linux-androideabi ;;
      x86_64) triple=x86_64-linux-android clang=x86_64-linux-android ;;
      *) echo "Unknown ABI $abi" >&2; exit 2 ;;
    esac
    rustup target list --installed 2>/dev/null | grep -qx "$triple" || rustup target add "$triple"
    env=${triple//-/_}
    export "CC_$env=$bin/$clang$api-clang" "AR_$env=$bin/llvm-ar"
    export "CARGO_TARGET_${env^^}_LINKER=$bin/$clang$api-clang"
    # 16 KB pages: required of new uploads for Android 15 and later.
    export "CARGO_TARGET_${env^^}_RUSTFLAGS=-Clink-arg=-Wl,-z,max-page-size=16384 -Clink-arg=-Wl,-z,common-page-size=16384 -Clink-arg=-Wl,--build-id=sha1"
    build --target "$triple"
    so=$target/$triple/$dir/libihn.so
    while read -r align; do
      ((align % 16384 == 0)) || { echo "$abi: a segment is aligned to $align" >&2; exit 1; }
    done < <("$bin/llvm-readelf" -lW "$so" | awk '$1 == "LOAD" { print $NF }')
    out=$here/android/app/src/main/jniLibs/$abi
    mkdir -p "$out"
    "$bin/llvm-strip" --strip-unneeded -o "$out/libihn.so" "$so"
    echo "$abi: $(stat -c %s "$out/libihn.so") bytes"
  done
fi
if ((host)); then
  build
  out=$here/android/app/build/host
  mkdir -p "$out"
  cp "$target/$dir/libihn.so" "$out/libihn.so"
  echo "host: $out/libihn.so"
fi
