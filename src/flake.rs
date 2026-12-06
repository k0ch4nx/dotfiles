use std::path::Path;

use anyhow::{Result, bail};

pub fn reference(directory: &Path) -> Result<String> {
    let Some(text) = directory.to_str() else {
        bail!(
            "The dotfiles directory is not valid UTF-8: {}",
            directory.display()
        );
    };

    if !text.starts_with('/') {
        bail!("The dotfiles directory must be an absolute path: {text}");
    }

    let safe = text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._/@+~-".contains(c));
    if !safe {
        bail!("The dotfiles directory contains unsupported characters: {text}");
    }

    Ok(format!("git+file://{text}"))
}
