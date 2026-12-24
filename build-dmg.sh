#!/bin/bash
set -e

APP_NAME="Gemini Workbench"
SCRIPT_DIR_EARLY="$(cd "$(dirname "$0")" && pwd)"
node "$SCRIPT_DIR_EARLY/scripts/sync-version.mjs" >/dev/null
VERSION=$(grep '"version"' package.json | head -1 | sed 's/.*"version": "\([^"]*\)".*/\1/')
ARCH=$(uname -m)
DMG_NAME="Gemini-Workbench_${VERSION}_${ARCH}"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO="gprot42/app-gemini-workbench"

usage() {
    echo "Usage: $0 [OPTIONS]"
    echo ""
    echo "Options:"
    echo "  --release    Create a GitHub release and upload the DMG"
    echo "  --help       Show this help message"
    echo ""
    echo "Examples:"
    echo "  $0            Build DMG only"
    echo "  $0 --release  Build DMG and create GitHub release"
}

CREATE_RELEASE=false

while [[ $# -gt 0 ]]; do
    case $1 in
        --release)
            CREATE_RELEASE=true
            shift
            ;;
        --help)
            usage
            exit 0
            ;;
        *)
            echo "Unknown option: $1"
            usage
            exit 1
            ;;
    esac
done

echo "================================================"
echo "  Building ${APP_NAME} v${VERSION}"
echo "================================================"

cd "$SCRIPT_DIR"

echo ""
echo "[1/5] Checking dependencies..."
echo "------------------------------------------------"

if ! command -v cargo &> /dev/null; then
    echo "Error: Rust/Cargo not found. Install from https://rustup.rs"
    exit 1
fi

if ! command -v node &> /dev/null; then
    echo "Error: Node.js not found. Install from https://nodejs.org"
    exit 1
fi

if [ "$CREATE_RELEASE" = true ] && ! command -v gh &> /dev/null; then
    echo "Error: GitHub CLI (gh) not found. Install from https://cli.github.com"
    exit 1
fi

if command -v bun &> /dev/null; then
    PKG_MGR="bun"
elif command -v pnpm &> /dev/null; then
    PKG_MGR="pnpm"
else
    PKG_MGR="npm"
fi

echo "Using package manager: $PKG_MGR"
echo "Rust version: $(rustc --version)"
echo "Node version: $(node --version)"

echo ""
echo "[2/5] Installing frontend dependencies..."
echo "------------------------------------------------"
$PKG_MGR install

echo ""
echo "[3/5] Building frontend..."
echo "------------------------------------------------"
$PKG_MGR run build

echo ""
echo "[4/5] Building Tauri application..."
echo "------------------------------------------------"
cd src-tauri

if [ ! -f "icons/icon.icns" ]; then
    echo "icon.icns missing — regenerating from icons/1024x1024.png..."
    if [ ! -f "icons/1024x1024.png" ]; then
        echo "ERROR: icons/1024x1024.png is required to build macOS icons." >&2
        exit 1
    fi
    python3 "$SCRIPT_DIR/scripts/regenerate-icons.py" || exit 1
fi

# Build .app only — avoid Tauri's create-dmg path, which mounts a volume and
# runs Finder AppleScript (pops a Gemini Workbench icon/window during the build).
"${SCRIPT_DIR}/node_modules/.bin/tauri" build --bundles app --ignore-version-mismatches

cd "$SCRIPT_DIR"

echo ""
echo "[5/5] Creating DMG..."
echo "------------------------------------------------"

FINAL_DMG="${SCRIPT_DIR}/${DMG_NAME}.dmg"
APP_BUNDLE="src-tauri/target/release/bundle/macos/${APP_NAME}.app"

if [ ! -d "$APP_BUNDLE" ]; then
    echo "Error: .app bundle not found at $APP_BUNDLE"
    echo "Check src-tauri/target/release/bundle/ for build artifacts"
    exit 1
fi

# Plain hdiutil (no mount / Finder / Dock icon). Stage .app + Applications link.
rm -f "$FINAL_DMG"
mkdir -p src-tauri/target/release/bundle/dmg
STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
cp -R "$APP_BUNDLE" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
hdiutil create \
    -volname "${APP_NAME}" \
    -srcfolder "$STAGE" \
    -ov \
    -format UDZO \
    -imagekey zlib-level=9 \
    "$FINAL_DMG"
rm -rf "$STAGE"
trap - EXIT

# Keep a copy under the usual Tauri dmg output path for tooling that looks there.
cp "$FINAL_DMG" "src-tauri/target/release/bundle/dmg/${APP_NAME}_${VERSION}_$(uname -m | sed 's/arm64/aarch64/').dmg"

rm -f src-tauri/target/release/bundle/macos/rw.*.dmg 2>/dev/null || true
rm -f src-tauri/target/release/bundle/dmg/rw.*.dmg 2>/dev/null || true

echo ""
echo "================================================"
echo "  Build Complete!"
echo "================================================"
echo ""
echo "DMG Location: $FINAL_DMG"
echo "Size: $(du -h "$FINAL_DMG" | cut -f1)"
echo ""
echo "The .dmg contains a self-contained .app bundle"
echo "with all frameworks and libraries embedded."
echo ""

if [ "$CREATE_RELEASE" = true ]; then
    echo ""
    echo "[6/6] Creating GitHub Release..."
    echo "------------------------------------------------"
    
    TAG="v${VERSION}"
    RELEASE_TITLE="${APP_NAME} ${TAG}"
    RELEASE_NOTES="## ${APP_NAME} ${TAG}

### Downloads
- **macOS (${ARCH})**: ${DMG_NAME}.dmg

### What's New
- Chat: a stopped reply no longer shows up later; thinking level resets when you switch to a model that does not accept it; image-only models are out of the chat model list; Cmd+W asks before closing a prompt with messages
- Image tab: its own loading and error state; each image keeps its own prompt
- Settings: unsaved keys survive other setting changes; the AI Studio key can be removed; the Google sign-in check no longer freezes the window
- Live and Speech to Text: reconnecting quickly works; microphone and playback errors are shown; the last live caption is kept on Stop; recordings use the current language and mode
- Deep Research and Veo survive brief network failures and report real errors; Knowledge Base no longer mixes up file lists between stores
- Coding agent: the tool spinner stops when a result arrives; blocked responses are not retried unchanged
- Saved file and project names cannot write outside their folder; replacing the Vertex key takes effect at once; all provider requests have timeouts
- From 0.0.25: chat cost fix, attachments for Gemini, custom endpoint model name, coding agent safety fixes

### Installation
1. Download the DMG file for your architecture
2. Open the DMG and drag Gemini Workbench to Applications
3. Launch from Applications folder

Built with Tauri, React, and Rust. No external dependencies required."

    echo "Creating release ${TAG}..."
    
    if gh release view "$TAG" --repo "$REPO" &> /dev/null; then
        echo "Release ${TAG} already exists, uploading asset..."
        gh release upload "$TAG" "$FINAL_DMG" --repo "$REPO" --clobber
    else
        gh release create "$TAG" "$FINAL_DMG" \
            --repo "$REPO" \
            --title "$RELEASE_TITLE" \
            --notes "$RELEASE_NOTES"
    fi
    
    echo ""
    echo "GitHub Release created: https://github.com/${REPO}/releases/tag/${TAG}"
fi
# Intentionally no "open DMG" prompt — mounting opens Finder and shows the app icon.
