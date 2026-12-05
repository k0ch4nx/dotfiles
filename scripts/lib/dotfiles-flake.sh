# shellcheck shell=bash

# Prints the flake reference of a dotfiles checkout (default: DOTFILES_DIR).
#
# `git+file://` makes Nix copy only Git-tracked files into the world-readable
# store: uncommitted changes to tracked files and `git add -N` files are
# included; untracked, ignored and `.git` contents are not. Nix fails when the
# directory is not the root of a Git checkout or worktree. Nix reads the
# repository itself, so no `git` command is needed. A `path:` reference (or a
# bare path outside Git) would copy the whole directory instead.
function dotfiles_flake_ref() {
    local directory="${1:-${DOTFILES_DIR:-}}"

    if [[ "${directory}" != /* ]]; then
        printf 'The dotfiles directory must be an absolute path: %s\n' "${directory}" >&2
        return 1
    fi

    # Characters such as spaces, `?` or `#` would change the meaning of the URL.
    if [[ ! "${directory}" =~ ^[A-Za-z0-9._/@+~-]+$ ]]; then
        printf 'The dotfiles directory contains unsupported characters: %s\n' "${directory}" >&2
        return 1
    fi

    printf 'git+file://%s' "${directory}"
}

# Accepts only flake installables whose source Nix fetches through Git:
# `git+file://` (tracked files only), `git+https://`, `git+ssh://` and
# `github:`. Everything else is refused, including `path:`, `file:`,
# tarballs, registry names such as `nixpkgs` (which may resolve to a path)
# and bare paths such as `.` (which become `path:` outside Git). The value is
# not printed, as a Git URL may carry credentials.
function dotfiles_check_flake_target() {
    local target="$1"
    local flake="${target%%#*}"

    if [[ -n "${target}" && "${target}" != *[[:space:]]* ]]; then
        case "${flake}" in
        git+file:///* | git+https://* | git+ssh://* | github:*/*)
            return 0
            ;;
        esac
    fi

    printf 'NIX_CACHE_TARGET must be a git+file://, git+https://, git+ssh:// or github: flake reference.\n' >&2
    return 1
}
