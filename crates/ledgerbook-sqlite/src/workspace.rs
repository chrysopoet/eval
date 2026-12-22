//! Where the store of a project is: in ledgerbook's folder of the project's workspace, which workroom
//! gives (ADR tgwx).

use std::path::{Path, PathBuf};

use workroom::{Directories, Product, Registry, Workroom};

/// ledgerbook's folder in a workspace folder.
pub const PRODUCT: &str = "ledgerbook";

/// The store file in ledgerbook's data directory.
pub const FILE_NAME: &str = "ledgerbook.db";

/// The store file of a workspace, and ledgerbook's hold on the workspace. Keep it while the store is
/// used: while it lives, the workspace is not renamed or deleted.
#[derive(Debug)]
pub struct WorkspaceStore<H> {
    /// The store file. Its directory exists; the file is made when it is first opened.
    pub file: PathBuf,
    /// ledgerbook's hold on the workspace.
    pub hold: H,
}

/// Finds the workspace that `dir` belongs to, holds it for ledgerbook, and gives its store file.
/// `workroom::Error::NoWorkspace` when `dir` belongs to none.
pub fn locate_store<R: Registry, D: Directories>(
    room: &Workroom<R, D>,
    dir: &Path,
) -> Result<WorkspaceStore<R::Hold>, workroom::Error> {
    // Keep an unregistered lookup free of side effects, then resolve again under the lock.
    room.locate(dir)?;
    let product = Product::parse(PRODUCT)?;
    let opened = room.open(dir, &product)?;
    Ok(WorkspaceStore {
        file: opened.data_dir.join(FILE_NAME),
        hold: opened.hold,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_store_is_in_ledgerbooks_folder_of_the_workspace_and_it_is_held() {
        let base =
            std::env::temp_dir().join(format!("ledgerbook-sqlite-ws-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("home/project/src")).unwrap();
        let base = fs::canonicalize(&base).unwrap();
        let place = workroom_fs::Place {
            home: base.join("home"),
            real_home: base.join("home"),
            working_dir: base.join("home/project/src"),
        };
        let room = workroom_fs::workroom(&place);
        assert_eq!(
            locate_store(&room, &place.working_dir).map(|s| s.file),
            Err(workroom::Error::NoWorkspace)
        );
        room.create("anvil", &base.join("home/project"), false)
            .unwrap();
        let store = locate_store(&room, &place.working_dir).unwrap();
        assert_eq!(
            store.file,
            base.join("home/.chrysopoet/workspaces/anvil/ledgerbook/ledgerbook.db")
        );
        assert!(store.file.parent().unwrap().is_dir());
        assert!(matches!(
            room.delete("anvil"),
            Err(workroom::Error::InUse { .. })
        ));
        drop(store);
        room.delete("anvil").unwrap();
        let _ = fs::remove_dir_all(&base);
    }
}
