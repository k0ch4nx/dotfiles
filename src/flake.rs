//! The flake reference of a dotfiles checkout.
//!
//! `git+file://` makes Nix copy only Git-tracked files into the
//! world-readable store: uncommitted changes to tracked files and `git add -N`
//! files are included; untracked, ignored and `.git` contents are not. Nix
//! fails when the directory is not the root of a Git checkout or worktree,
//! and reads the repository itself, so no `git` command is needed. A `path:`
//! reference (or a bare path outside Git) would copy the whole directory.

use std::path::Path;

pub fn reference(directory: &Path) -> Result<String, String> {
    let text = directory.to_str().ok_or_else(|| {
        format!(
            "The dotfiles directory is not valid UTF-8: {}",
            directory.display()
        )
    })?;

    if !text.starts_with('/') {
        return Err(format!(
            "The dotfiles directory must be an absolute path: {text}"
        ));
    }

    // Characters such as spaces, `?` or `#` would change the meaning of the URL.
    let safe = text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._/@+~-".contains(c));
    if !safe {
        return Err(format!(
            "The dotfiles directory contains unsupported characters: {text}"
        ));
    }

    Ok(format!("git+file://{text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_git_references_and_rejects_ambiguous_paths() {
        assert_eq!(
            reference(Path::new("/home/u/src/github.com/k0ch4nx/dotfiles")).unwrap(),
            "git+file:///home/u/src/github.com/k0ch4nx/dotfiles"
        );
        for invalid in ["relative", "/a b", "/a?b", "/a#b", "/a\nb", "/a:b", "/a%20"] {
            assert!(reference(Path::new(invalid)).is_err(), "{invalid:?}");
        }
    }
}
