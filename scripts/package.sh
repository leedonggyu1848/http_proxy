#!/usr/bin/env bash
set -euo pipefail

targets=(x86_64-unknown-linux-gnu aarch64-apple-darwin x86_64-apple-darwin)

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

package_identity() {
    local package_version="$1" commit="$2"
    if [[ ${REF_TYPE-} == tag ]]; then
        validate_tag "$package_version"
        printf '%s\n' "$REF_NAME"
    else
        printf 'v%s-%s\n' "$package_version" "$commit"
    fi
}

archive_name() {
    local identity="$1" target="$2" edition="$3"
    case "$edition" in
        gui) printf 'http-proxy-%s-%s\n' "$identity" "$target" ;;
        cli) printf 'http-proxy-%s-cli-%s\n' "$identity" "$target" ;;
        *) fail "Unsupported package edition: $edition" ;;
    esac
}

package_archive() {
    local name="$1" binary="$2" package_version="$3" commit="$4" target="$5"
    local root archive
    archive="$name.tar.gz"
    root="$temporary/$name"
    mkdir -p "$root" dist
    install -m 755 "$binary" "$root/http-proxy"
    install -m 644 README.md LICENSE "$root"
    install -m 644 assets/fonts/OFL.txt "$root/FONT-LICENSE.txt"
    printf 'version=%s\ncommit=%s\ntarget=%s\n' "$package_version" "$commit" "$target" > "$root/BUILD.txt"

    COPYFILE_DISABLE=1 tar -czf "dist/$archive" -C "$temporary" "$name"
    (cd dist && shasum -a 256 "$archive" > "$archive.sha256")
    printf 'dist/%s\n' "$archive"
}

package() {
    local target="$1" package_version commit identity
    [[ "$target" != *[[:space:]]* && " ${targets[*]} " == *" $target "* ]] ||
        fail "Unsupported distribution target: $target"
    package_version=$(version)
    commit=$(git rev-parse HEAD)
    identity=$(package_identity "$package_version" "$commit")
    make_temp
    package_archive "$(archive_name "$identity" "$target" gui)" \
        "target/$target/release/http-proxy" "$package_version" "$commit" "$target"
    package_archive "$(archive_name "$identity" "$target" cli)" \
        "target/cli/$target/release/http-proxy" "$package_version" "$commit" "$target"
}

verify_checksum() (
    local file="$1" name checksum
    cd "$(dirname "$file")"
    name=$(basename "$file")
    [[ -f "$name" && -f "$name.sha256" ]] || fail "Missing package or checksum: $file"
    checksum=$(shasum -a 256 "$name")
    [[ "$checksum" == "$(< "$name.sha256")" ]] || fail "Checksum mismatch: $file"
)

verify_dist() {
    local directory="$1" package_version commit identity target edition name
    local files=("$directory"/*) debs=("$directory"/*.deb)
    [[ ${#files[@]} -eq $((4 * ${#targets[@]} + 2)) ]] ||
        fail "Expected two archives per target, one Debian package and their checksums in $directory"
    [[ ${#debs[@]} -eq 1 && -f ${debs[0]} ]] || fail "Expected one Debian package in $directory"
    package_version=$(version)
    commit=$(git rev-parse HEAD)
    identity=$(package_identity "$package_version" "$commit")
    for target in "${targets[@]}"; do
        for edition in gui cli; do
            name=$(archive_name "$identity" "$target" "$edition")
            verify_checksum "$directory/$name.tar.gz"
        done
    done
    verify_checksum "${debs[0]}"
}

smoke() {
    local binary archive package_version commit identity name status=0 edition="${3-gui}"
    make_temp
    if [[ "$1" == --installed ]]; then
        binary="$2"
    else
        package_version=$(version)
        commit=$(git rev-parse HEAD)
        identity=$(package_identity "$package_version" "$commit")
        name=$(archive_name "$identity" "$2" "$edition")
        archive="$1/$name.tar.gz"
        verify_checksum "$archive"
        tar -xzf "$archive" -C "$temporary" --strip-components=1 "$name/http-proxy"
        binary="$temporary/http-proxy"
        printf 'Smoke testing %s\n' "$archive"
    fi
    [[ -f "$binary" && -x "$binary" && ! -L "$binary" ]] ||
        fail "Expected an executable regular file: $binary"
    if [[ "$edition" == cli ]]; then
        DISPLAY='' "$binary" > /dev/null 2> "$temporary/stderr" || status=$?
        [[ "$status" -eq 2 ]] || fail "Expected exit code 2 from $binary, got $status"
        grep -Fq 'does not include the GUI' "$temporary/stderr" ||
            fail "Expected a CLI-only binary: $binary"
        DISPLAY='' "$binary" schema | jq -e '.schema == 1' > /dev/null
        return
    fi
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
    --verify-dist) verify_dist "$2" ;;
    *) package "${1-}" ;;
esac
