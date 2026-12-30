#!/bin/bash
# x86Sim: libsimswt.dylib for a retail iPhone or iPad (host/simswt/arm64-iphoneos), on a Mac with Xcode: Swift Testing's
# module for real iOS is Xcode's, and its SDK has Swift's modules. (The simulators' are built on Linux:
# host/simswt/build.sh, by build/mac-build-arm64-shims.sh simswt.)
#   build/mac-build-simswt.sh      in a checkout on the Mac; commit what it writes
set -euo pipefail
here=$(cd "$(dirname "$0")/../host/simswt" && pwd)
out=$here/arm64-iphoneos fw=$(xcode-select -p)/Platforms/iPhoneOS.platform/Developer/Library/Frameworks
sdk=$(xcrun --sdk iphoneos --show-sdk-path) tgt=arm64-apple-ios17.0
w=$(mktemp -d); trap 'rm -rf "$w"' EXIT
mkdir -p "$out" "$w/mods/Testing.swiftmodule"
# (Testing's public interface and the SPI declarations libsimswt uses, as in build.sh)
cat "$fw/Testing.framework/Modules/Testing.swiftmodule/arm64-apple-ios.swiftinterface" "$here/Testing-SPI.swiftinterface" > "$w/mods/Testing.swiftmodule/arm64-apple-ios.swiftinterface"
xcrun --sdk iphoneos clang -target $tgt -c -o "$w/interpose.o" "$here/simswt_interpose.c"
xcrun --sdk iphoneos clang -target $tgt -O1 -Wall -c -o "$w/issues.o" "$here/simswt_issues.c"
xcrun swiftc -sdk "$sdk" -target $tgt -swift-version 5 -O -parse-as-library -module-name simswt -module-cache-path "$w/mc" -I "$w/mods" \
	-emit-library -o "$w/libsimswt.dylib" "$here/simswt.swift" "$w/interpose.o" "$w/issues.o" -Xfrontend -disable-autolink-framework \
	-Xfrontend Testing -Xlinker -F -Xlinker "$fw" -Xlinker -weak_framework -Xlinker Testing -Xlinker -install_name -Xlinker @rpath/libsimswt.dylib
nm -u "$w/libsimswt.dylib" | awk '{print $NF}' | grep '^_\$s7Testing' | LC_ALL=C sort -u > "$out/libsimswt.imports"
missing=$(comm -23 "$out/libsimswt.imports" <(nm -gU -arch arm64 "$fw/Testing.framework/Testing" | awk '{print $NF}' | LC_ALL=C sort -u))
[ -z "$missing" ] || { echo "simswt: Testing does not export: $missing" >&2; exit 1; }
(cd "$here" && cat $(LC_ALL=C ls -p | grep -v /) | shasum -a 256 | cut -c1-16) > "$out/libsimswt.src"
# the same code under an arm64e header too, for a program built so (as devsign in mac-build-arm64-shims.sh)
cp "$w/libsimswt.dylib" "$w/e" && printf '\002\000\000\200' | dd of="$w/e" bs=1 seek=8 conv=notrunc status=none
lipo -create "$w/libsimswt.dylib" "$w/e" -output "$out/libsimswt.dylib"
codesign -f -s - "$out/libsimswt.dylib"
