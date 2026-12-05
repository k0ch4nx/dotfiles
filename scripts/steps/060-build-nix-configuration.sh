#!/usr/bin/env bash

set -euo pipefail

[[ "${BASH_SOURCE[0]}" == "$0" && "${GITHUB_ACTIONS:-}" != 'true' ]] && exit 1

# shellcheck source=scripts/lib/dotfiles-flake.sh
source "${DOTFILES_DIR}/scripts/lib/dotfiles-flake.sh"

main() {
    [[ -n "${DOTFILES_DIR:-}" ]]
    [[ -n "${DOTFILES_HOST:-}" ]]

    local flake
    flake="$(dotfiles_flake_ref)"

    local cache_disable_file="${NIX_CACHE_DISABLE_FILE:-/tmp/dotfiles-disable-r2-cache}"
    local fallback_substituters=''

    if [[ -e "${cache_disable_file}" ]]; then
        fallback_substituters="$(
            DOTFILES_R2_CACHE_FILE="${DOTFILES_DIR}/nix/r2-cache.nix" \
                nix eval \
                --impure \
                --raw \
                --expr '
                    let
                      cache = import (
                        builtins.toPath (builtins.getEnv "DOTFILES_R2_CACHE_FILE")
                      );
                    in
                    builtins.concatStringsSep " " (
                      builtins.filter (url: builtins.substring 0 5 url != "s3://") cache.substituters
                    )
                '
        )"

        [[ -n "${fallback_substituters}" ]]
    fi

    local -a outputs=(system)
    local -a results=()
    if [[ "$(uname -s)" == 'Linux' ]]; then
        outputs+=(home)
    fi

    local output
    for output in "${outputs[@]}"; do
        local result

        if [[ -n "${fallback_substituters}" ]]; then
            result="$(
                nix build \
                    --option substituters "${fallback_substituters}" \
                    --accept-flake-config \
                    --impure \
                    --no-link \
                    --no-update-lock-file \
                    --print-out-paths \
                    "${flake}#configurationBuilds.${DOTFILES_HOST}.${output}"
            )"
        else
            result="$(
                nix build \
                    --accept-flake-config \
                    --impure \
                    --no-link \
                    --no-update-lock-file \
                    --print-out-paths \
                    "${flake}#configurationBuilds.${DOTFILES_HOST}.${output}"
            )"
        fi

        [[ "${result}" =~ ^/nix/store/[0-9a-z]{32}-[^/]+$ ]] || return 1

        results+=("${result}")
        export "DOTFILES_$(printf '%s' "${output}" | LC_ALL=C tr '[:lower:]' '[:upper:]')_RESULT=${result}"
    done

    if [[ -n "${NIX_CACHE_CLOSURE_FILE:-}" ]]; then
        local closure_directory
        local closure_file
        local closure_tmp

        closure_file="${NIX_CACHE_CLOSURE_FILE}"
        closure_directory="$(dirname "${closure_file}")"
        [[ -d "${closure_directory}" && -w "${closure_directory}" ]] || return 1

        closure_tmp="$(mktemp "${closure_directory}/.$(basename "${closure_file}").XXXXXX")"

        if ! nix path-info --recursive "${results[@]}" \
            | LC_ALL=C sort -u >"${closure_tmp}"; then
            rm -f -- "${closure_tmp}"
            return 1
        fi
        if [[ ! -s "${closure_tmp}" ]]; then
            rm -f -- "${closure_tmp}"
            return 1
        fi

        if ! mv -f "${closure_tmp}" "${closure_file}"; then
            rm -f -- "${closure_tmp}"
            return 1
        fi
    fi
}

main
