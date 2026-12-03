#!/bin/bash
# Check the packaged payload, not the libraries installed on the build runner.
set -euo pipefail
image=$(readlink -f "$1")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
"$image" --appimage-extract >/dev/null
libs="$work/squashfs-root/usr/bin"
for name in libz.so.1 libnotify.so.4; do
	test -f "$libs/$name" || { echo "Missing bundled library: $name" >&2; exit 1; }
done
highest=$(objdump -T "$libs/blindradio" "$libs/"*.so.* | grep -oE 'GLIBC_[0-9]+\.[0-9]+' | sort -Vu | tail -1)
test "$(printf '%s\n' GLIBC_2.35 "$highest" | sort -V | tail -1)" = GLIBC_2.35 || {
	echo "AppImage requires $highest; maximum is GLIBC_2.35" >&2
	exit 1
}
if readelf -d "$libs/blindradio" | grep -E 'lib(jpeg|tiff)'; then
	echo "blindradio links a TIFF or JPEG library that is not on every distribution" >&2
	exit 1
fi
echo "AppImage bundles libnotify; maximum required glibc: $highest"
