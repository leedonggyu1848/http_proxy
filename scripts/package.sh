#!/usr/bin/env bash
set -euo pipefail

fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

version() {
    cargo metadata --format-version 1 --no-deps |
        jq -er '.packages[] | select(.name == "http-proxy") | .version'
}

release_notes() {
    awk -v version="$1" '
        BEGIN { heading = "## [" version "] - " }
        { sub(/\r$/, "") }
        index($0, heading) == 1 && substr($0, length(heading) + 1) ~ /^[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]$/ {
            headings++
            section = 1
            next
        }
        /^## / || /^\[[^]]+\]: / { section = 0 }
        section { body = body "\n" $0 }
        END {
            if (headings != 1) {
                printf "CHANGELOG.md needs exactly one %sYYYY-MM-DD heading\n", heading > "/dev/stderr"
                exit 1
            }
            sub(/^[[:space:]]+/, "", body)
            sub(/[[:space:]]+$/, "", body)
            if (body == "") {
                printf "CHANGELOG.md section for %s is empty\n", version > "/dev/stderr"
                exit 1
            }
            print body
        }
    ' CHANGELOG.md
}

validate_tag() {
    local package_version="$1" tag_pattern='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'
    [[ ${REF_NAME-} =~ $tag_pattern && $REF_NAME == "v$package_version" ]] ||
        fail "Release tag must equal v<Cargo.toml package.version>"
}

make_temp() {
    temporary=$(mktemp -d "${TMPDIR:-/tmp}/http-proxy.XXXXXXXX")
    trap 'rm -rf -- "$temporary"' EXIT
}

package() {
    local target="$1" package_version commit identity name root archive
    case "$target" in
        x86_64-unknown-linux-gnu|aarch64-apple-darwin|x86_64-apple-darwin) ;;
        *) fail "Unsupported distribution target: $target" ;;
    esac

    package_version=$(version)
    commit=$(git rev-parse HEAD)
    identity="v$package_version-$commit"
    if [[ ${REF_TYPE-} == tag ]]; then
        validate_tag "$package_version"
        identity="$REF_NAME"
    fi
    name="http-proxy-$identity-$target"
    archive="$name.tar.gz"

    make_temp
    root="$temporary/$name"
    mkdir -p "$root" dist
    install -m 755 "target/$target/release/http-proxy" "$root/http-proxy"
    install -m 644 README.md LICENSE "$root"
    install -m 644 assets/fonts/OFL.txt "$root/FONT-LICENSE.txt"
    printf 'version=%s\ncommit=%s\ntarget=%s\n' "$package_version" "$commit" "$target" > "$root/BUILD.txt"

    COPYFILE_DISABLE=1 tar -czf "dist/$archive" -C "$temporary" "$name"
    (cd dist && shasum -a 256 "$archive" > "$archive.sha256")
    printf 'dist/%s\n' "$archive"
}

smoke() {
    local binary archive checksum expected
    make_temp
    if [[ "$1" == --installed ]]; then
        binary="$2"
    else
        local archives=("$1"/*.tar.gz)
        [[ ${#archives[@]} -eq 1 && -f ${archives[0]} ]] ||
            fail "Expected one .tar.gz archive in $1"
        archive=${archives[0]}
        read -r expected _ < "$archive.sha256"
        checksum=$(shasum -a 256 "$archive")
        [[ ${checksum%% *} == "$expected" ]] || fail "Checksum mismatch: $archive"
        tar -xzf "$archive" -C "$temporary" --strip-components=1 "$(basename "$archive" .tar.gz)/http-proxy"
        binary="$temporary/http-proxy"
        printf 'Smoke testing %s\n' "$archive"
    fi
    [[ -f "$binary" && -x "$binary" && ! -L "$binary" ]] ||
        fail "Expected an executable regular file: $binary"
    rustc --edition=2024 -D warnings scripts/smoke-package.rs -o "$temporary/smoke-package"
    "$temporary/smoke-package" "$binary" "$temporary"
}

case "${1-}" in
    --validate)
        if [[ ${REF_TYPE-} == tag ]]; then
            package_version=$(version)
            validate_tag "$package_version"
            release_notes "$package_version" > /dev/null
        fi
        ;;
    --notes) release_notes "$2" ;;
    --smoke) shift; smoke "$@" ;;
    *) package "${1-}" ;;
esac
