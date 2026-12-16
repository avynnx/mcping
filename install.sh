#!/bin/sh
set -eu

REPO="avynnx/mcping"
BIN="mcping"

say() {
    printf '%s\n' "$*"
}

die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

fetch() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL "$1" -o "$2"
    elif command -v wget >/dev/null 2>&1; then
        wget -q "$1" -O "$2"
    else
        die "curl or wget is required"
    fi
}

detect_target() {
    os=$(uname -s)
    arch=$(uname -m)

    case "$arch" in
        x86_64 | amd64) arch="x86_64" ;;
        aarch64 | arm64) arch="aarch64" ;;
        *) die "unsupported CPU: $arch" ;;
    esac

    case "$os" in
        Linux) echo "$arch-unknown-linux-musl" ;;
        Darwin) echo "$arch-apple-darwin" ;;
        *) die "unsupported OS: $os (on Windows, run: irm avynnx.dev/mcping/install.ps1 | iex)" ;;
    esac
}

verify() {
    expected=$(cut -d ' ' -f 1 "$2")
    if command -v sha256sum >/dev/null 2>&1; then
        actual=$(sha256sum "$1" | cut -d ' ' -f 1)
    elif command -v shasum >/dev/null 2>&1; then
        actual=$(shasum -a 256 "$1" | cut -d ' ' -f 1)
    else
        say "warning: no sha256sum or shasum found, skipping checksum"
        return
    fi
    [ "$actual" = "$expected" ] || die "checksum mismatch, download may be corrupted"
}

# Set up tab completion for every shell that's installed. Older releases don't ship the scripts.
install_completions() {
    src="$1/completions"
    [ -d "$src" ] || return 0
    data="${XDG_DATA_HOME:-$HOME/.local/share}"
    config="${XDG_CONFIG_HOME:-$HOME/.config}"
    shells=""

    if command -v bash >/dev/null 2>&1; then
        mkdir -p "$data/bash-completion/completions"
        cp "$src/mcping.bash" "$data/bash-completion/completions/$BIN"
        shells="$shells bash"
    fi

    if command -v fish >/dev/null 2>&1; then
        mkdir -p "$config/fish/completions"
        cp "$src/mcping.fish" "$config/fish/completions/$BIN.fish"
        shells="$shells fish"
    fi

    zshrc="${ZDOTDIR:-$HOME}/.zshrc"
    if command -v zsh >/dev/null 2>&1 && { [ "${SHELL##*/}" = zsh ] || [ -f "$zshrc" ]; }; then
        file="$data/zsh/site-functions/_$BIN"
        mkdir -p "${file%/*}"
        cp "$src/_mcping" "$file"
        # zsh only looks in folders listed in its fpath, so load it from .zshrc instead
        if ! grep -qs "$file" "$zshrc"; then
            printf '\n# mcping tab completion\n[ -f "%s" ] && (( $+functions[compdef] )) && source "%s"\n' \
                "$file" "$file" >> "$zshrc"
        fi
        shells="$shells zsh"
    fi

    [ -z "$shells" ] || say "tab completion set up for:$shells (open a new terminal)"
}

main() {
    target=$(detect_target)
    version="${MCPING_VERSION:-latest}"
    dir="${MCPING_INSTALL_DIR:-$HOME/.local/bin}"

    if [ "$version" = "latest" ]; then
        base="https://github.com/$REPO/releases/latest/download"
    else
        base="https://github.com/$REPO/releases/download/$version"
    fi

    archive="$BIN-$target.tar.gz"
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT

    say "downloading $BIN ($target)..."
    fetch "$base/$archive" "$tmp/$archive" || die "download failed: $base/$archive"
    fetch "$base/$archive.sha256" "$tmp/$archive.sha256" || die "checksum download failed"
    verify "$tmp/$archive" "$tmp/$archive.sha256"

    tar -xzf "$tmp/$archive" -C "$tmp"
    mkdir -p "$dir"
    mv "$tmp/$BIN" "$dir/$BIN"
    chmod +x "$dir/$BIN"

    say "installed $BIN to $dir/$BIN"
    install_completions "$tmp"

    case ":$PATH:" in
        *":$dir:"*)
            say "run: $BIN mc.hypixel.net"
            ;;
        *)
            case "${SHELL:-}" in
                */zsh) rc="$HOME/.zshrc" ;;
                */bash) rc="$HOME/.bashrc" ;;
                */fish) rc="$HOME/.config/fish/config.fish" ;;
                *) rc="$HOME/.profile" ;;
            esac
            say ""
            say "$dir is not on your PATH. add it with:"
            if [ "${rc##*/}" = "config.fish" ]; then
                say "  fish_add_path $dir"
            else
                say "  echo 'export PATH=\"$dir:\$PATH\"' >> $rc && . $rc"
            fi
            say "then run: $BIN mc.hypixel.net"
            ;;
    esac
}

main "$@"
