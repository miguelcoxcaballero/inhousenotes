#!/usr/bin/env bash
# Host tests only. Never assemble, sign, install or publish an APK.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
case "${1:-}" in
    samples) test_name='*PenBridgeTest.motionHistory' ;;
    raster) test_name='*PenPixelsTest.liveAndFinal' ;;
    *) echo 'Usage: native/stress/android.sh samples|raster' >&2; exit 2 ;;
esac
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export IHN_STRESS_ROOT="$work/output"
mkdir "$IHN_STRESS_ROOT"
# The Android project itself stays untouched. Only the private copy gets these tests.
git archive HEAD -- native/android index.html vendor/fonts vendor/inhouse-services-updater icons \
    inhouse-updater.lock.json inhouse-oauth.lock.json | tar -xf - -C "$work"
app="$work/native/android"
cp native/stress/android/*.kt "$app/app/src/test/kotlin/com/local/inhousenotes/"
run=(cargo run --manifest-path native/stress/Cargo.toml --release --locked --)
if [[ $1 == raster ]]; then "${run[@]}" __trace; fi
(
    cd "$app"
    ./gradlew --no-daemon :app:testDebugUnitTest --rerun --tests "$test_name" -Pihn.rust=false --console=plain
) >&2
"${run[@]}" "__$1"
