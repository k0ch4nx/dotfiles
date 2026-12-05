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
