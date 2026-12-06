#!/bin/sh
set -eu

REPO="${HTTP_INSPECTOR_REPO:-leedonggyu1848/http_proxy}"
INSTALL_DIR="${HTTP_INSPECTOR_INSTALL_DIR:-${HOME}/.local/bin}"
BASE_URL="${HTTP_INSPECTOR_INSTALL_BASE_URL:-}"
EDITION="gui"
CHANNEL="stable"
REQUESTED_VERSION=""
UNINSTALL=0
REMOVE_QUARANTINE=0

TMP_DIR=""
STAGED_BIN=""
STAGED_META=""

usage() {
    cat <<'EOF'
Install, update, or uninstall HTTP Inspector (http-proxy).

Usage:
  install.sh [OPTIONS]

Options:
  --cli                Install the CLI-only edition (default: desktop GUI + CLI)
  --version <tag>      Install a specific release tag (e.g. v0.1.0)
  --nightly            Install the latest nightly development prerelease
  --prefix <dir>       Install directory for http-proxy (default: ~/.local/bin)
  --remove-quarantine  (macOS) Remove com.apple.quarantine from the installed binary
  --uninstall          Remove http-proxy and its install metadata
  -h, --help           Show this help message

Environment variables:
  HTTP_INSPECTOR_INSTALL_DIR       Default install directory (overridden by --prefix)
  HTTP_INSPECTOR_REPO              GitHub repository (default: leedonggyu1848/http_proxy)
  HTTP_INSPECTOR_INSTALL_BASE_URL  Override release base URL (supports file:// for testing)
  GITHUB_TOKEN                     Optional token for GitHub API requests (--nightly)
EOF
}

fail() {
    printf 'Error: %s\n' "$1" >&2
    exit 1
}

warn() {
    printf 'Warning: %s\n' "$1" >&2
}

info() {
    printf '%s\n' "$1"
}

cleanup() {
    if [ -n "$STAGED_BIN" ] && [ -e "$STAGED_BIN" ]; then
        rm -f "$STAGED_BIN"
    fi
    if [ -n "$STAGED_META" ] && [ -e "$STAGED_META" ]; then
        rm -f "$STAGED_META"
    fi
    if [ -n "$TMP_DIR" ] && [ -d "$TMP_DIR" ]; then
        rm -rf "$TMP_DIR"
    fi
}

trap cleanup EXIT
trap 'trap - EXIT; cleanup; exit 130' INT
trap 'trap - EXIT; cleanup; exit 143' TERM

parse_args() {
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --cli)
                EDITION="cli"
                shift
                ;;
            --nightly)
                CHANNEL="nightly"
                shift
                ;;
            --version)
                [ "$#" -ge 2 ] || fail "--version requires a tag argument (e.g. v0.1.0)."
                REQUESTED_VERSION="$2"
                shift 2
                ;;
            --version=*)
                REQUESTED_VERSION="${1#--version=}"
                [ -n "$REQUESTED_VERSION" ] || fail "--version requires a tag argument (e.g. v0.1.0)."
                shift
                ;;
            --prefix)
                [ "$#" -ge 2 ] || fail "--prefix requires a directory argument."
                INSTALL_DIR="$2"
                shift 2
                ;;
            --prefix=*)
                INSTALL_DIR="${1#--prefix=}"
                [ -n "$INSTALL_DIR" ] || fail "--prefix requires a directory argument."
                shift
                ;;
            --remove-quarantine)
                REMOVE_QUARANTINE=1
                shift
                ;;
            --uninstall)
                UNINSTALL=1
                shift
                ;;
            -h | --help)
                usage
                exit 0
                ;;
            *)
                fail "Unknown option: $1 (run with --help for usage)"
                ;;
        esac
    done

    if [ "$CHANNEL" = "nightly" ] && [ -n "$REQUESTED_VERSION" ]; then
        fail "--nightly and --version cannot be used together."
    fi

    if [ -n "$REQUESTED_VERSION" ]; then
        case "$REQUESTED_VERSION" in
            [0-9]*)
                REQUESTED_VERSION="v${REQUESTED_VERSION}"
                ;;
        esac
        case "$REQUESTED_VERSION" in
            v[0-9]*)
                ;;
            *)
                fail "Invalid version tag: ${REQUESTED_VERSION} (expected e.g. v0.1.0)"
                ;;
        esac
        case "$REQUESTED_VERSION" in
            */* | *..* | *[[:space:]]*)
                fail "Invalid version tag: ${REQUESTED_VERSION}"
                ;;
        esac
    fi

    [ -n "$INSTALL_DIR" ] || fail "Install directory must not be empty."
    INSTALL_DIR="${INSTALL_DIR%/}"
    [ -n "$INSTALL_DIR" ] || INSTALL_DIR="/"
}

detect_target() {
    OS_NAME=$(uname -s)
    ARCH_NAME=$(uname -m)
    case "${OS_NAME}:${ARCH_NAME}" in
        Linux:x86_64)
            TARGET="x86_64-unknown-linux-gnu"
            ;;
        Darwin:arm64 | Darwin:aarch64)
            TARGET="aarch64-apple-darwin"
            ;;
        Darwin:x86_64)
            TARGET="x86_64-apple-darwin"
            ;;
        *)
            fail "Unsupported platform: ${OS_NAME} ${ARCH_NAME}. Supported targets: Linux x86_64, macOS arm64, macOS x86_64."
            ;;
    esac
}

detect_downloader() {
    if is_file_base_url; then
        DOWNLOADER="file"
        return
    fi
    if command -v curl >/dev/null 2>&1; then
        DOWNLOADER="curl"
    elif command -v wget >/dev/null 2>&1; then
        DOWNLOADER="wget"
    else
        fail "Neither curl nor wget is installed. Install curl or wget and try again."
    fi
}

is_file_base_url() {
    case "$BASE_URL" in
        file://*) return 0 ;;
        *) return 1 ;;
    esac
}

file_base_dir() {
    printf '%s\n' "${BASE_URL#file://}"
}

download_file() {
    url="$1"
    dest="$2"
    case "$url" in
        file://*)
            src="${url#file://}"
            [ -f "$src" ] || fail "File not found: ${url}"
            cp "$src" "$dest"
            ;;
        *)
            if [ "$DOWNLOADER" = "curl" ]; then
                curl -fsSL -o "$dest" "$url" || fail "Failed to download ${url}"
            else
                wget -qO "$dest" "$url" || fail "Failed to download ${url}"
            fi
            ;;
    esac
}

resolve_latest_tag() {
    if is_file_base_url; then
        latest_file="$(file_base_dir)/latest"
        [ -f "$latest_file" ] || fail "Missing latest tag file: ${latest_file}"
        RESOLVED_TAG=$(awk 'NF { print $1; exit }' "$latest_file")
        [ -n "$RESOLVED_TAG" ] || fail "Empty latest tag file: ${latest_file}"
        return
    fi

    latest_url="https://github.com/${REPO}/releases/latest"
    if [ -n "$BASE_URL" ]; then
        latest_url="${BASE_URL%/}/releases/latest"
    fi

    if [ "$DOWNLOADER" = "curl" ]; then
        headers=$(curl -fsSI "$latest_url" 2>/dev/null) || fail "Failed to resolve latest release from ${latest_url}"
    else
        headers=$(wget --max-redirect=0 --server-response -qO /dev/null "$latest_url" 2>&1 || true)
    fi

    location=$(printf '%s\n' "$headers" | awk 'tolower($1) == "location:" { sub(/\r$/, "", $2); print $2; exit }')
    case "$location" in
        */releases/tag/*)
            RESOLVED_TAG="${location##*/releases/tag/}"
            ;;
        *)
            fail "Could not determine latest release tag from ${latest_url}"
            ;;
    esac
    [ -n "$RESOLVED_TAG" ] || fail "Could not determine latest release tag from ${latest_url}"
}

list_release_assets() {
    tag="$1"
    if is_file_base_url; then
        release_dir="$(file_base_dir)/releases/${tag}"
        [ -d "$release_dir" ] || fail "Release directory not found: ${release_dir}"
        ls -1 "$release_dir"
        return
    fi

    api_url="https://api.github.com/repos/${REPO}/releases/tags/${tag}"
    api_body="${TMP_DIR}/release-api.json"
    http_status=""

    if [ "$DOWNLOADER" = "curl" ]; then
        if [ -n "${GITHUB_TOKEN:-}" ]; then
            http_status=$(curl -sSL -H "Accept: application/vnd.github+json" \
                -H "Authorization: Bearer ${GITHUB_TOKEN}" \
                -o "$api_body" -w '%{http_code}' "$api_url") || fail "Failed to query ${api_url}"
        else
            http_status=$(curl -sSL -H "Accept: application/vnd.github+json" \
                -o "$api_body" -w '%{http_code}' "$api_url") || fail "Failed to query ${api_url}"
        fi
        case "$http_status" in
            200)
                ;;
            403 | 429)
                if grep -qi 'rate limit' "$api_body" 2>/dev/null; then
                    fail "GitHub API unauthenticated rate limit exceeded (60 requests/hour). Set GITHUB_TOKEN or try again later."
                fi
                fail "GitHub API request to ${api_url} was denied (HTTP ${http_status})."
                ;;
            404)
                fail "Release '${tag}' was not found at ${api_url}."
                ;;
            *)
                fail "GitHub API request to ${api_url} failed with HTTP ${http_status}."
                ;;
        esac
    else
        api_err="${TMP_DIR}/release-api.err"
        if [ -n "${GITHUB_TOKEN:-}" ]; then
            wget --header="Accept: application/vnd.github+json" \
                --header="Authorization: Bearer ${GITHUB_TOKEN}" \
                -qO "$api_body" "$api_url" 2>"$api_err" || {
                if grep -Eqi '403|429|rate limit' "$api_err" "$api_body" 2>/dev/null; then
                    fail "GitHub API unauthenticated rate limit exceeded (60 requests/hour). Set GITHUB_TOKEN or try again later."
                fi
                fail "Failed to query ${api_url}"
            }
        else
            wget --header="Accept: application/vnd.github+json" \
                -qO "$api_body" "$api_url" 2>"$api_err" || {
                if grep -Eqi '403|429|rate limit' "$api_err" "$api_body" 2>/dev/null; then
                    fail "GitHub API unauthenticated rate limit exceeded (60 requests/hour). Set GITHUB_TOKEN or try again later."
                fi
                fail "Failed to query ${api_url}"
            }
        fi
    fi

    grep -o '"browser_download_url"[[:space:]]*:[[:space:]]*"[^"]*"' "$api_body" \
        | sed 's/^.*"browser_download_url"[[:space:]]*:[[:space:]]*"//; s/"$//; s|.*/||'
}

select_asset() {
    asset_list="$1"
    match_count=0
    SELECTED_ASSET=""
    matches=""

    old_ifs=$IFS
    IFS='
'
    for candidate in $asset_list; do
        matched=0
        case "$EDITION" in
            cli)
                case "$candidate" in
                    http-proxy-*-cli-"${TARGET}".tar.gz)
                        matched=1
                        ;;
                esac
                ;;
            gui)
                case "$candidate" in
                    *-cli-*)
                        matched=0
                        ;;
                    http-proxy-*-"${TARGET}".tar.gz)
                        matched=1
                        ;;
                esac
                ;;
        esac
        if [ "$matched" -eq 1 ]; then
            match_count=$((match_count + 1))
            SELECTED_ASSET="$candidate"
            if [ -z "$matches" ]; then
                matches="$candidate"
            else
                matches="${matches}, ${candidate}"
            fi
        fi
    done
    IFS=$old_ifs

    if [ "$match_count" -eq 0 ]; then
        fail "No matching ${EDITION} archive found for target ${TARGET}."
    fi
    if [ "$match_count" -gt 1 ]; then
        fail "Multiple matching ${EDITION} archives found for target ${TARGET}: ${matches}"
    fi
}

extract_nightly_commit() {
    archive="$1"
    case "$EDITION" in
        cli)
            stem="${archive%-cli-"${TARGET}".tar.gz}"
            ;;
        gui)
            stem="${archive%-"${TARGET}".tar.gz}"
            ;;
    esac
    printf '%s\n' "${stem##*-}"
}

verify_checksum() {
    archive_file="$1"
    checksum_file="$2"

    expected_line=$(awk 'NF { print; count++ } END { if (count != 1) exit 1 }' "$checksum_file") \
        || fail "Invalid checksum file format: ${checksum_file}"
    case "$expected_line" in
        *"  ${archive_file}" | *" *${archive_file}")
            ;;
        *)
            fail "Checksum file does not match archive ${archive_file}."
            ;;
    esac

    if command -v sha256sum >/dev/null 2>&1; then
        (cd "$TMP_DIR" && sha256sum -c "$checksum_file" >/dev/null 2>&1) \
            || fail "Checksum verification failed for ${archive_file}."
    elif command -v shasum >/dev/null 2>&1; then
        (cd "$TMP_DIR" && shasum -a 256 -c "$checksum_file" >/dev/null 2>&1) \
            || fail "Checksum verification failed for ${archive_file}."
    else
        fail "Neither sha256sum nor shasum is available to verify checksums."
    fi
}

read_metadata_field() {
    file="$1"
    key="$2"
    [ -f "$file" ] || return 0
    awk -F= -v k="$key" '$1 == k { print substr($0, index($0, "=") + 1); exit }' "$file"
}

check_deb_conflict() {
    mode="$1"
    [ "$OS_NAME" = "Linux" ] || return 0
    command -v dpkg >/dev/null 2>&1 || return 0
    dpkg -S /usr/bin/http-proxy 2>/dev/null | grep -q '^http-inspector:' || return 0

    if [ "$INSTALL_DIR" = "/usr/bin" ]; then
        if [ "$mode" = "uninstall" ]; then
            fail "/usr/bin/http-proxy is managed by the http-inspector .deb package. Remove it with: sudo apt-get remove http-inspector"
        else
            fail "/usr/bin/http-proxy is managed by the http-inspector .deb package. Refusing to overwrite it. Manage it with apt or install elsewhere with --prefix."
        fi
    fi

    if [ "$mode" = "install" ]; then
        warn "/usr/bin/http-proxy is installed via the http-inspector .deb package and will not be overwritten."
        case ":${PATH-}:" in
            *":${INSTALL_DIR}:"*":/usr/bin:"*)
                ;;
            *)
                warn "${INSTALL_DIR} does not appear before /usr/bin in PATH, so /usr/bin/http-proxy may shadow ${INSTALL_DIR}/http-proxy."
                ;;
        esac
    fi
}

do_uninstall() {
    INSTALLED_BIN="${INSTALL_DIR}/http-proxy"
    METADATA_DIR="${INSTALL_DIR}/../share/http-inspector"
    METADATA_FILE="${METADATA_DIR}/BUILD.txt"

    check_deb_conflict "uninstall"

    removed=0
    if [ -e "$INSTALLED_BIN" ] || [ -L "$INSTALLED_BIN" ]; then
        rm -f "$INSTALLED_BIN"
        info "Removed ${INSTALLED_BIN}"
        removed=1
    fi
    if [ -e "$METADATA_FILE" ] || [ -L "$METADATA_FILE" ]; then
        rm -f "$METADATA_FILE"
        rmdir "$METADATA_DIR" 2>/dev/null || true
        info "Removed ${METADATA_FILE}"
        removed=1
    fi
    if [ "$removed" -eq 0 ]; then
        info "Nothing to uninstall at ${INSTALLED_BIN}."
    fi

    info "Note: User data (local CA, settings) and browser-registered CA certificates were not removed."
    info "If you registered the local CA in a browser, run 'Remove CA' in HTTP Inspector before removing it."
}

check_already_installed() {
    INSTALLED_BIN="${INSTALL_DIR}/http-proxy"
    METADATA_DIR="${INSTALL_DIR}/../share/http-inspector"
    METADATA_FILE="${METADATA_DIR}/BUILD.txt"

    [ -x "$INSTALLED_BIN" ] || return 0

    installed_edition=$(read_metadata_field "$METADATA_FILE" "edition")
    installed_channel=$(read_metadata_field "$METADATA_FILE" "channel")
    installed_commit=$(read_metadata_field "$METADATA_FILE" "commit")

    if [ "$CHANNEL" = "nightly" ]; then
        target_commit=$(extract_nightly_commit "$SELECTED_ASSET")
        if [ -n "$installed_commit" ] && [ "$installed_commit" = "$target_commit" ] && [ "$installed_channel" = "nightly" ]; then
            if [ -z "$installed_edition" ] || [ "$installed_edition" = "$EDITION" ]; then
                info "http-proxy nightly (${target_commit}, ${EDITION}) is already up to date at ${INSTALLED_BIN}."
                exit 0
            fi
        fi
    else
        version_output=$("$INSTALLED_BIN" --version 2>/dev/null || true)
        installed_version=$(printf '%s\n' "$version_output" | awk 'NR == 1 { print $2 }')
        target_version="${RESOLVED_TAG#v}"
        if [ -n "$installed_version" ] && [ "$installed_version" = "$target_version" ] && [ "$installed_channel" != "nightly" ]; then
            if [ -z "$installed_edition" ] || [ "$installed_edition" = "$EDITION" ]; then
                info "http-proxy ${RESOLVED_TAG} (${EDITION}) is already up to date at ${INSTALLED_BIN}."
                exit 0
            fi
        fi
    fi

    if [ -n "$installed_edition" ] && [ "$installed_edition" != "$EDITION" ]; then
        info "Switching installed edition from ${installed_edition} to ${EDITION}."
    elif [ "$CHANNEL" = "stable" ] && [ "$installed_channel" = "nightly" ]; then
        info "Switching from nightly build to stable release ${RESOLVED_TAG}."
    elif [ "$CHANNEL" = "nightly" ] && [ "$installed_channel" = "stable" ]; then
        info "Switching from stable release to nightly build."
    fi
}

print_post_install_notes() {
    installed_version="$1"
    info "Installed http-proxy ${installed_version} (${EDITION}) to ${INSTALLED_BIN}"

    case ":${PATH-}:" in
        *":${INSTALL_DIR}:"*)
            ;;
        *)
            info ""
            info "${INSTALL_DIR} is not in your PATH. Add it to your shell profile (e.g. ~/.bashrc or ~/.zshrc):"
            info "  export PATH=\"${INSTALL_DIR}:\$PATH\""
            ;;
    esac

    if [ "$OS_NAME" = "Darwin" ]; then
        info ""
        info "Note: macOS binaries are not signed or notarized."
        if [ "$REMOVE_QUARANTINE" -eq 1 ]; then
            if command -v xattr >/dev/null 2>&1; then
                xattr -d com.apple.quarantine "$INSTALLED_BIN" 2>/dev/null || true
                info "Removed com.apple.quarantine attribute from ${INSTALLED_BIN}."
            fi
        else
            info "If macOS Gatekeeper blocks execution, remove the quarantine attribute on this binary only:"
            info "  xattr -d com.apple.quarantine \"${INSTALLED_BIN}\""
        fi
    elif [ "$OS_NAME" = "Linux" ] && [ "$EDITION" = "gui" ]; then
        info ""
        info "Note: The Linux desktop app requires X11 and runtime libraries. On Ubuntu 24.04, install them with:"
        info "  sudo apt-get install --yes libgl1 libegl1 libx11-6 libxkbcommon0 libxkbcommon-x11-0 libxcursor1 libxi6 libxrandr2 libasound2t64 libnss3-tools"
    fi
}

main() {
    parse_args "$@"
    detect_target

    if [ "$UNINSTALL" -eq 1 ]; then
        do_uninstall
        exit 0
    fi

    check_deb_conflict "install"
    detect_downloader
    TMP_DIR=$(mktemp -d "${TMPDIR:-/tmp}/http-inspector-install.XXXXXX")

    if [ "$CHANNEL" = "nightly" ]; then
        info "Note: Nightly builds are unverified development prereleases from main."
        RESOLVED_TAG="nightly"
        assets=$(list_release_assets "nightly")
        select_asset "$assets"
    else
        if [ -n "$REQUESTED_VERSION" ]; then
            RESOLVED_TAG="$REQUESTED_VERSION"
        else
            resolve_latest_tag
        fi

        if is_file_base_url; then
            assets=$(list_release_assets "$RESOLVED_TAG")
            select_asset "$assets"
        else
            case "$EDITION" in
                gui) SELECTED_ASSET="http-proxy-${RESOLVED_TAG}-${TARGET}.tar.gz" ;;
                cli) SELECTED_ASSET="http-proxy-${RESOLVED_TAG}-cli-${TARGET}.tar.gz" ;;
            esac
        fi
    fi

    check_already_installed

    if is_file_base_url; then
        download_base="${BASE_URL%/}/releases/${RESOLVED_TAG}"
    elif [ -n "$BASE_URL" ]; then
        download_base="${BASE_URL%/}/releases/download/${RESOLVED_TAG}"
    else
        download_base="https://github.com/${REPO}/releases/download/${RESOLVED_TAG}"
    fi

    archive_url="${download_base}/${SELECTED_ASSET}"
    checksum_url="${archive_url}.sha256"

    info "Downloading ${SELECTED_ASSET}..."
    download_file "$archive_url" "${TMP_DIR}/${SELECTED_ASSET}"
    download_file "$checksum_url" "${TMP_DIR}/${SELECTED_ASSET}.sha256"

    verify_checksum "$SELECTED_ASSET" "${TMP_DIR}/${SELECTED_ASSET}.sha256"

    tar -xzf "${TMP_DIR}/${SELECTED_ASSET}" -C "$TMP_DIR"
    archive_stem="${SELECTED_ASSET%.tar.gz}"
    extracted_bin="${TMP_DIR}/${archive_stem}/http-proxy"
    extracted_build="${TMP_DIR}/${archive_stem}/BUILD.txt"
    [ -f "$extracted_bin" ] || fail "Archive did not contain ${archive_stem}/http-proxy."
    [ -f "$extracted_build" ] || fail "Archive did not contain ${archive_stem}/BUILD.txt."

    mkdir -p "$INSTALL_DIR"
    STAGED_BIN="${INSTALL_DIR}/.http-proxy.tmp.$$"
    cp "$extracted_bin" "$STAGED_BIN"
    chmod 755 "$STAGED_BIN"
    mv -f "$STAGED_BIN" "$INSTALLED_BIN"
    STAGED_BIN=""

    mkdir -p "$METADATA_DIR"
    STAGED_META="${METADATA_DIR}/.BUILD.txt.tmp.$$"
    {
        cat "$extracted_build"
        printf 'edition=%s\nchannel=%s\n' "$EDITION" "$CHANNEL"
    } >"$STAGED_META"
    mv -f "$STAGED_META" "$METADATA_FILE"
    STAGED_META=""

    installed_version=$(read_metadata_field "$METADATA_FILE" "version")
    if [ "$CHANNEL" = "nightly" ]; then
        installed_commit=$(read_metadata_field "$METADATA_FILE" "commit")
        print_post_install_notes "v${installed_version} (nightly ${installed_commit})"
    else
        print_post_install_notes "v${installed_version}"
    fi
}

main "$@"
