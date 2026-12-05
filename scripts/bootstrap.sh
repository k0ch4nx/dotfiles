#!/usr/bin/env bash

set -xeuo pipefail

function is_checkout() {
    local root="$1"

    [[ -e "${root}/.git" &&
        -f "${root}/flake.nix" &&
        -f "${root}/scripts/bootstrap.sh" ]]
}

function checkout_root() {
    local script="${BASH_SOURCE[0]:-}"

    [[ -n "${script}" && -f "${script}" ]] || return 1

    local root
    root="$(cd -P -- "$(dirname -- "${script}")/.." && pwd -P)" || return 1

    is_checkout "${root}" || return 1

    printf '%s' "${root}"
}

# Everything before the tool starts has side effects even with --dry-run or
# when the selection is cancelled: Nix may be installed, the checkout cloned
# and the tool built.

readonly NIX_FEATURES='extra-experimental-features = nix-command flakes'

# A fresh Nix install enables no experimental features, but the bootstrap and
# its steps use nix-command and flakes. NIX_CONFIG gets them for this run; the
# installer persists them through NIX_EXTRA_CONF (see install_nix). A caller's
# NIX_EXTRA_CONF is dropped so nothing else (an access token, say) is written
# to /etc/nix/nix.conf; the tool never passes NIX_EXTRA_CONF on, and passes
# NIX_CONFIG only to Nix itself. Tracing stays off so neither value is printed.
function enable_nix_features() {
    local restore_xtrace='false'
    if [[ "$-" == *x* ]]; then
        restore_xtrace='true'
        set +x
    fi

    if [[ -n "${NIX_EXTRA_CONF+x}" ]]; then
        printf 'Ignoring NIX_EXTRA_CONF; the installer only gets: %s\n' "${NIX_FEATURES}" >&2
        unset NIX_EXTRA_CONF
    fi

    if [[ -n "${NIX_CONFIG:-}" ]]; then
        NIX_CONFIG+=$'\n'
    fi
    NIX_CONFIG+="${NIX_FEATURES}"
    export NIX_CONFIG

    if [[ "${restore_xtrace}" == 'true' ]]; then
        set -x
    fi
}

# Installs Nix unless it is already available. Neither curl nor the
# installer sees the caller's NIX_CONFIG (it may hold access tokens); proxy
# and CA settings such as HTTPS_PROXY or SSL_CERT_FILE pass through.
function install_nix() {
    local profile='/nix/var/nix/profiles/default/etc/profile.d/nix-daemon.sh'

    if [[ -r "${profile}" ]]; then
        # shellcheck disable=SC1090
        source "${profile}"
    fi

    if command -v nix >/dev/null 2>&1; then
        return
    fi

    case "$(uname -s)" in
    Darwin)
        env -u NIX_CONFIG -u NIX_EXTRA_CONF curl --proto '=https' --tlsv1.2 -L https://nixos.org/nix/install |
            env -u NIX_CONFIG NIX_EXTRA_CONF="${NIX_FEATURES}" sh -s -- --yes
        ;;
    Linux)
        env -u NIX_CONFIG -u NIX_EXTRA_CONF curl --proto '=https' --tlsv1.2 -L https://nixos.org/nix/install |
            env -u NIX_CONFIG NIX_EXTRA_CONF="${NIX_FEATURES}" sh -s -- --daemon --yes
        ;;
    *)
        return 1
        ;;
    esac

    if [[ -r "${profile}" ]]; then
        # shellcheck disable=SC1090
        source "${profile}"
    fi

    if ! command -v nix >/dev/null 2>&1; then
        printf 'Nix was installed, but the nix command is unavailable\n' >&2
        return 1
    fi
}

function main() {
    local -r repository_owner='k0ch4nx'

    # --install-nix-only (only as the sole argument) stops after installing
    # Nix; CI uses it to prepare a fresh WSL distribution.
    local install_nix_only='false'
    if [[ "$#" -eq 1 && "$1" == '--install-nix-only' ]]; then
        install_nix_only='true'
        shift
    fi

    case "$(uname -s)" in
    Darwin)
        if [[ "$(uname -m)" != 'arm64' ]]; then
            printf 'Unsupported architecture: %s\n' "$(uname -m)" >&2
            exit 1
        fi

        readonly GHQ_ROOT="${HOME}/Developer"
        ;;
    Linux)
        # Only the ubuntu-wsl host exists for Linux. Stop before installing
        # Nix, cloning or building anything elsewhere.
        if [[ ! -r /proc/sys/kernel/osrelease ]] ||
            ! grep -qi microsoft /proc/sys/kernel/osrelease; then
            printf 'Unsupported Linux environment: only WSL is supported\n' >&2
            exit 1
        fi
        if [[ "$(uname -m)" != 'x86_64' ]]; then
            printf 'Unsupported architecture: %s\n' "$(uname -m)" >&2
            exit 1
        fi
        if ! grep -Eqx 'ID="?ubuntu"?' /etc/os-release 2>/dev/null; then
            printf 'Unsupported WSL distribution: Ubuntu is required\n' >&2
            exit 1
        fi
        if [[ ! -d /run/systemd/system ]]; then
            printf 'systemd is not running: enable it with [boot] systemd=true in /etc/wsl.conf\n' >&2
            exit 1
        fi

        readonly GHQ_ROOT="${HOME}/src"
        ;;
    *)
        exit 1
        ;;
    esac

    export GHQ_ROOT

    enable_nix_features
    install_nix

    if [[ "${install_nix_only}" == 'true' ]]; then
        return 0
    fi

    if ! DOTFILES_DIR="$(checkout_root)"; then
        DOTFILES_DIR="${GHQ_ROOT}/github.com/${repository_owner}/dotfiles"
    fi
    readonly DOTFILES_DIR
    export DOTFILES_DIR

    # Git comes from nixpkgs: a fresh macOS has only the Command Line Tools
    # stub at /usr/bin/git.
    if [[ ! -e "${DOTFILES_DIR}" ]]; then
        nix \
            shell \
            nixpkgs#ghq \
            nixpkgs#git \
            --command \
            env -u NIX_CONFIG \
            ghq \
            get \
            "https://github.com/${repository_owner}/dotfiles.git"
    fi

    local toplevel
    if ! toplevel="$(
        nix \
            shell \
            nixpkgs#git \
            --command \
            env -u NIX_CONFIG \
            git \
            -C "${DOTFILES_DIR}" \
            rev-parse \
            --show-toplevel
    )" || [[ "$(cd -P -- "${toplevel}" && pwd -P)" != "$(cd -P -- "${DOTFILES_DIR}" && pwd -P)" ]]; then
        printf '%s is not the root of a Git checkout\n' "${DOTFILES_DIR}" >&2
        return 1
    fi

    # An existing checkout is never updated automatically.
    if [[ ! -f "${DOTFILES_DIR}/nix/bootstrap/default.nix" ]]; then
        printf '%s predates the Rust bootstrap tool. Update it, for example with\n  git -C %q pull --ff-only\nand run the bootstrap again.\n' \
            "${DOTFILES_DIR}" "${DOTFILES_DIR}" >&2
        return 1
    fi

    # nix/bootstrap copies only the crate sources into the Nix store and pins
    # nixpkgs from flake.lock. It never evaluates the flake, so neither the
    # rest of the checkout nor the flake's nixConfig (private R2 cache) is
    # involved.
    local bootstrap
    bootstrap="$(
        nix \
            build \
            --no-link \
            --print-out-paths \
            --file "${DOTFILES_DIR}/nix/bootstrap"
    )"

    [[ "${bootstrap}" =~ ^/nix/store/[0-9a-z]{32}-[^/]+$ ]] || return 1

    exec "${bootstrap}/bin/bootstrap" --dotfiles-dir "${DOTFILES_DIR}" "$@"
}

main "$@"
