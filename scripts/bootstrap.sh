#!/usr/bin/env bash

set -xeuo pipefail

function is_checkout() {
    local root="$1"

    [[ -e "${root}/.git" &&
        -f "${root}/flake.nix" &&
        -f "${root}/scripts/steps/010-install-nix.sh" ]]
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

# A fresh Nix install enables no experimental features, but the bootstrap and
# its steps use nix-command and flakes. NIX_EXTRA_CONF makes the installer
# persist them in /etc/nix/nix.conf (also read by the root `nix` the steps run
# through sudo); NIX_CONFIG covers the user's commands on an existing install.
# Tracing stays off so values already present in either are not printed.
function enable_nix_features() {
    local restore_xtrace='false'
    if [[ "$-" == *x* ]]; then
        restore_xtrace='true'
        set +x
    fi

    local -r features='extra-experimental-features = nix-command flakes'

    if [[ -n "${NIX_EXTRA_CONF:-}" ]]; then
        NIX_EXTRA_CONF+=$'\n'
    fi
    NIX_EXTRA_CONF+="${features}"
    export NIX_EXTRA_CONF

    if [[ -n "${NIX_CONFIG:-}" ]]; then
        NIX_CONFIG+=$'\n'
    fi
    NIX_CONFIG+="${features}"
    export NIX_CONFIG

    if [[ "${restore_xtrace}" == 'true' ]]; then
        set -x
    fi
}

function main() {
    local -r repository_owner='k0ch4nx'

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

    if ! DOTFILES_DIR="$(checkout_root)"; then
        DOTFILES_DIR="${GHQ_ROOT}/github.com/${repository_owner}/dotfiles"
    fi
    readonly DOTFILES_DIR
    export DOTFILES_DIR

    enable_nix_features

    # Trust boundary: a local 010 is sourced before Git can be checked (git
    # may not exist until Nix does). Only the checkout containing this script
    # or the fixed ghq path is used, and is_checkout only looks at files, so
    # this trusts that directory as much as running this script from it. The
    # Git root check below happens afterwards and does not vouch for 010.
    if is_checkout "${DOTFILES_DIR}"; then
        source "${DOTFILES_DIR}/scripts/steps/010-install-nix.sh"
    else
        # Download completely before sourcing, so a failed download stops
        # here instead of sourcing an empty or partial script.
        local install_nix
        install_nix="$(curl -fsSL "https://github.com/${repository_owner}/dotfiles/raw/refs/heads/main/scripts/steps/010-install-nix.sh")"
        [[ -n "${install_nix}" ]] || return 1

        # shellcheck disable=SC1090
        source <(printf '%s\n' "${install_nix}")
    fi

    # Git comes from nixpkgs: a fresh macOS has only the Command Line Tools
    # stub at /usr/bin/git.
    if [[ ! -e "${DOTFILES_DIR}" ]]; then
        nix \
            shell \
            nixpkgs#ghq \
            nixpkgs#git \
            --command \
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
