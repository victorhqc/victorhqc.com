#!/bin/sh
set -eu

if [ "$(uname -s)" != Darwin ]; then
    echo "Building the desktop app requires macOS." >&2
    exit 1
fi

# shellcheck source=scripts/unix/photo-env.sh
. "$(dirname "$0")/photo-env.sh"
[ "$#" -eq 0 ] || usage

package=desktop-victorhqc-com
name="victorhqc.com"
identifier=com.victorhqc.desktop
if [ "$target" = prod ]; then
    name="$name (Prod)"
    identifier="$identifier.prod"
fi

cargo build --locked --release -p "$package"
pkgid=$(cargo pkgid --locked -p "$package")
version=${pkgid##*@}
output=$(CDPATH='' cd "${CARGO_TARGET_DIR:-target}/release" && pwd)
stage=$(mktemp -d "$output/.bundle.XXXXXX")
trap 'rm -rf "$stage"' EXIT
app="$stage/$name.app"
contents="$app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources"
cp "$output/$package" "$contents/MacOS/$name"

plist="$contents/Info.plist"
cp desktop/macos/Info.plist "$plist"
minimum=$(plutil -extract LSMinimumSystemVersion raw "$plist")
xcrun actool --compile "$contents/Resources" --app-icon AppIcon \
    --platform macosx --minimum-deployment-target "$minimum" \
    --output-partial-info-plist "$stage/icons.plist" \
    --output-format human-readable-text "$PWD/desktop/macos/AppIcon.icon"
(cd "$stage" && /usr/libexec/PlistBuddy -c 'Merge icons.plist' "$plist")

plutil -insert CFBundleIdentifier -string "$identifier" "$plist"
plutil -insert CFBundleExecutable -string "$name" "$plist"
plutil -insert CFBundleName -string "$name" "$plist"
plutil -insert CFBundleDisplayName -string "$name" "$plist"
plutil -insert CFBundleShortVersionString -string "$version" "$plist"
plutil -insert CFBundleVersion -string "$version" "$plist"
plutil -insert LSEnvironment.VICTORHQC_ROOT -string "$PWD" "$plist"
plutil -insert LSEnvironment.DATABASE_URL -string "$DATABASE_URL" "$plist"
plutil -insert LSEnvironment.AWS_PROFILE -string "$AWS_PROFILE" "$plist"
plutil -insert LSEnvironment.AWS_REGION -string "$AWS_REGION" "$plist"
plutil -insert LSEnvironment.AWS_BUCKET_NAME -string "$AWS_BUCKET_NAME" "$plist"
plutil -lint "$plist"

codesign --force --sign - "$app"
codesign --verify --strict "$app"

if [ -e "$output/$name.app" ]; then
    mv "$output/$name.app" "$stage/previous.app"
fi
mv "$app" "$output/"
echo "Built $output/$name.app for ${target:-dev}"
