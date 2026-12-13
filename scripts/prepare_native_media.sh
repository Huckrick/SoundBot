#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 || ( $# = 2 && $2 != --sqlite-only ) ]]; then
  echo 'Usage: bash scripts/prepare_native_media.sh OUTPUT_DIRECTORY [--sqlite-only]' >&2
  exit 2
fi
sqlite_only=${2:-}
mkdir -p "$1"
output=$(cd "$1" && pwd)
source_dir="$output/sources"
licenses="$output/licenses"
mkdir -p "$source_dir" "$output/ffmpeg" "$licenses"

ffmpeg=ffmpeg-8.1.4
ffmpeg_hash=8155bdaf6640bfcec206d543a152832d1737a225eb64edf7d9e4f912f0f04bac
sqlite=sqlite-dll-win-x64-3550000.zip
sqlite_hash=7a33322371a02704554eace07eeb93d05f424533bd58ca4208c982d944e5e046

check_hash() {
  local filename=$1 expected=$2 actual
  if command -v sha256sum >/dev/null; then
    actual=$(sha256sum "$filename")
  else
    actual=$(shasum -a 256 "$filename")
  fi
  if [[ ${actual%% *} != "$expected" ]]; then
    echo "SHA-256 mismatch: $(basename "$filename")" >&2
    return 1
  fi
}

download() {
  local url=$1 filename=$2 hash=$3
  if [[ ! -f "$filename" ]]; then
    curl --fail --silent --show-error --location --retry 3 "$url" -o "$filename.part"
    check_hash "$filename.part" "$hash"
    mv "$filename.part" "$filename"
  fi
  check_hash "$filename" "$hash"
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
platform=$(uname -s)
arch=$(uname -m)
case "$platform:$arch" in
  Darwin:arm64)
    [[ -z $sqlite_only ]] || exit 2
    jobs=$(sysctl -n hw.logicalcpu 2>/dev/null || printf 4)
    options=(--arch=aarch64 --install-name-dir=@loader_path)
    ;;
  MSYS*:x86_64|MINGW*:x86_64|UCRT*:x86_64)
    jobs=$(nproc)
    download "https://www.sqlite.org/2026/$sqlite" "$source_dir/$sqlite" "$sqlite_hash"
    python -m zipfile -e "$source_dir/$sqlite" "$output"
    test -f "$output/sqlite3.dll"
    printf '%s\n' 'SQLite 3.55.0, public domain. https://www.sqlite.org/copyright.html' > "$licenses/SQLite.txt"
    if [[ -n $sqlite_only ]]; then exit 0; fi
    static_libs="$work/static-libs"
    mkdir -p "$static_libs"
    winpthread=$(gcc -print-file-name=libwinpthread.a)
    if [[ ! -f $winpthread ]]; then
      echo "Missing static libwinpthread.a in MSYS2 toolchain" >&2
      exit 1
    fi
    # Resolve gcc/FFmpeg winpthread references statically so avutil DLL has no libwinpthread-1.dll dependency.
    cp "$winpthread" "$static_libs/libwinpthread.a"
    cp "$winpthread" "$static_libs/libpthread.a"
    options=(--arch=x86_64 --target-os=mingw32 --cc=gcc --disable-x86asm
      --disable-pthreads --enable-w32threads "--extra-ldflags=-static-libgcc -L$static_libs")
    ;;
  *) echo "Unsupported build host: $platform $arch" >&2; exit 2 ;;
esac

download "https://ffmpeg.org/releases/$ffmpeg.tar.xz" "$source_dir/$ffmpeg.tar.xz" "$ffmpeg_hash"
tar -xf "$source_dir/$ffmpeg.tar.xz" -C "$work"
cd "$work/$ffmpeg"
options+=(--disable-autodetect --disable-network --disable-programs --disable-doc --disable-static
  --enable-shared --disable-avdevice)
./configure "${options[@]}"
make -j "$jobs"
rm -f "$output/ffmpeg"/*.dylib "$output/ffmpeg"/*.dll
if [[ $platform = Darwin ]]; then
  for library in libavutil libavcodec libavformat libavfilter libswresample libswscale; do
    # The runtime loads the ABI-major name, which is also the dependency install name.
    matched=0
    for file in "$library"/*.dylib; do
      name=$(basename "$file")
      if [[ $name =~ ^${library}\.[0-9]+\.dylib$ ]]; then
        cp -L "$file" "$output/ffmpeg/$name"
        matched=$((matched + 1))
      fi
    done
    if [[ $matched -ne 1 ]]; then
      echo "Expected exactly one ABI-major dylib for $library, found $matched" >&2
      exit 1
    fi
  done
else
  for library in libavutil libavcodec libavformat libavfilter libswresample libswscale; do
    # Copy only the ABI-major DLL (e.g. avutil-60.dll) so unversioned aliases do not duplicate it.
    short=${library#lib}
    matched=0
    for file in "$library"/*.dll; do
      name=$(basename "$file")
      if [[ $name =~ ^(lib)?${short}-[0-9]+\.dll$ ]]; then
        cp -L "$file" "$output/ffmpeg/$name"
        matched=$((matched + 1))
      fi
    done
    if [[ $matched -ne 1 ]]; then
      echo "Expected exactly one ABI-major DLL for $library, found $matched" >&2
      ls -la "$library"/*.dll >&2 || true
      exit 1
    fi
  done
  if command -v objdump >/dev/null; then
    for dll in "$output/ffmpeg"/*.dll; do
      deps=$(objdump -p "$dll" | awk '/DLL Name:/ {print $3}')
      printf 'Imports for %s: %s\n' "$(basename "$dll")" "$(echo "$deps" | tr '\n' ' ')"
      if echo "$deps" | grep -qiE '^(libgcc|libwinpthread|libstdc\+\+|libiconv|zlib|msys-|libbz2|liblzma)'; then
        echo "Unexpected non-system runtime DLL import in $(basename "$dll"):" >&2
        echo "$deps" >&2
        exit 1
      fi
    done
  fi
fi
cp COPYING.LGPLv2.1 "$licenses/FFmpeg-LGPL-2.1.txt"
cp LICENSE.md "$licenses/FFmpeg-LICENSE.md"
printf './configure' > "$licenses/FFmpeg-BUILD.txt"
for option in "${options[@]}"; do
  printf ' %s' "${option/ -L$work\/static-libs/}" >> "$licenses/FFmpeg-BUILD.txt"
done
printf '\nmake\nUnmodified official FFmpeg source: https://ffmpeg.org/releases/%s.tar.xz\n' "$ffmpeg" >> "$licenses/FFmpeg-BUILD.txt"
