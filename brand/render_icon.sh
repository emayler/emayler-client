#!/bin/bash
# Regenerate from the supplied PNG with ImageMagick and macOS iconutil.
set -eu
cd "$(dirname "$0")"
public=../apps/client/public
native=../apps/client/src-tauri/icons
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
setdir="$tmp/OpenMayl.iconset"
mkdir "$setdir"
for size in 16 32 64 128 180 192 256 512 1024; do
  magick "$public/emayl.png" -resize "${size}x${size}" -strip "PNG32:$tmp/$size.png"
done
for size in 16 32 128 256 512; do
  cp "$tmp/$size.png" "$setdir/icon_${size}x${size}.png"
  cp "$tmp/$((size*2)).png" "$setdir/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$setdir" -o "$native/icon.icns"
for size in 32 128 512; do cp "$tmp/$size.png" "icon-$size.png"; done
for size in 180 192 512; do cp "$tmp/$size.png" "$public/icons-pwa/icon-$size.png"; done
cp icon-32.png "$native/32x32.png"
cp icon-128.png "$native/128x128.png"
cp "$tmp/256.png" "$native/128x128@2x.png"
cp icon-32.png "$public/favicon-32.png"
magick "$tmp/16.png" "$tmp/32.png" "$tmp/64.png" favicon.ico
cp favicon.ico "$public/favicon.ico"
