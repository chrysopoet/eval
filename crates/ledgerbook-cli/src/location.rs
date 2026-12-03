//! Where the data files live: `~/.chrysopoet/ledgerbook/<workspace>/`, where the workspace is the
//! directory the command was run from.

use std::fmt;
use std::path::{Path, PathBuf};

/// The name of the measurement store inside a workspace's data directory.
pub const DATA_FILE: &str = "ledgerbook.db";

#[derive(Debug, Clone, PartialEq)]
pub enum LocationError {
    /// The user's home directory cannot be found.
    NoHome,
    /// The working directory has no name, such as a filesystem root.
    NoWorkspaceName,
}

impl fmt::Display for LocationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoHome => write!(f, "cannot find the home directory; use --db to say where the store is"),
            Self::NoWorkspaceName => write!(
                f,
                "the working directory has no name to use as the workspace; run from a named directory or use --db"
            ),
        }
    }
}

impl std::error::Error for LocationError {}

/// The data directory of a workspace: `<home>/.chrysopoet/ledgerbook/<workspace name>`.
pub fn data_dir(home: &Path, workspace: &Path) -> Result<PathBuf, LocationError> {
    let name = workspace
        .file_name()
        .ok_or(LocationError::NoWorkspaceName)?;
    Ok(home.join(".chrysopoet").join("ledgerbook").join(name))
}

/// The default store file for a workspace.
pub fn store_path(home: &Path, workspace: &Path) -> Result<PathBuf, LocationError> {
    Ok(data_dir(home, workspace)?.join(DATA_FILE))
}

/// The default store file for the current user and working directory.
pub fn default_store_path() -> Result<PathBuf, crate::error::CliError> {
    let home = std::env::home_dir().ok_or(LocationError::NoHome)?;
    let workspace = std::env::current_dir()?;
    Ok(store_path(&home, &workspace)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_store_is_under_the_home_in_a_directory_named_for_the_workspace() {
        let path = store_path(Path::new("/home/ada"), Path::new("/work/projects/anvil")).unwrap();
        assert_eq!(
            path,
            Path::new("/home/ada/.chrysopoet/ledgerbook/anvil/ledgerbook.db")
        );
    }

    #[test]
    fn only_the_last_directory_name_is_used() {
        let a = data_dir(Path::new("/h"), Path::new("/a/same")).unwrap();
        let b = data_dir(Path::new("/h"), Path::new("/b/same")).unwrap();
        assert_eq!(a, b, "two workspaces with one name share a data directory");
    }

    #[test]
    fn a_workspace_without_a_name_is_its_own_error() {
        assert_eq!(
            data_dir(Path::new("/h"), Path::new("/")),
            Err(LocationError::NoWorkspaceName)
        );
    }
}
