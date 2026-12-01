use crate::Fail;
use crate::id::id_of;

const EXP_DIR: &str = "/gpfs/exfel/exp";

// Test builds (`--features test-conf`) let each test point the module at its own exp tree. Release
// builds have no environment lookup, so setuid callers (sudo) cannot redirect it.
pub(crate) fn exp_dir() -> String {
    #[cfg(feature = "test-conf")]
    if let Ok(p) = std::env::var("PROPOSAL_NSS_EXP_DIR") {
        return p;
    }
    EXP_DIR.into()
}

// The proposal group is managed elsewhere (LDAP); a user exists only if it does.
// We expose no groups, so this lookup cannot recurse into this module.
// A getgrgid_r failure (sssd/LDAP EAGAIN/EIO, ERANGE at the cap) is TryAgain; POSIX also lets
// ENOENT/ESRCH/EBADF/EPERM mean "no such group".
pub(crate) fn exists(no: u32) -> Result<bool, Fail> {
    use nix::errno::Errno::{EBADF, ENOENT, EPERM, ESRCH};
    match nix::unistd::Group::from_gid(id_of(no).into()) {
        Ok(g) => Ok(g.is_some()),
        Err(ENOENT | ESRCH | EBADF | EPERM) => Ok(false),
        Err(_) => Err(Fail::TryAgain),
    }
}

// Home = {exp_dir}/{instrument}/{cycle}/p{no:06}/scratch/.exfl_prop_syn-home. The uid only encodes
// the proposal number, so find instrument/cycle by scanning {exp_dir}/*/*/p{no:06} (one readdir
// per instrument; no caching, so new proposals appear immediately). Proposals are unique, so the
// scan returns on the first match. Only service `proposal` scans. No match, or ENOENT/ENOTDIR on the
// way, is "no such proposal"; any other I/O error with no match is Unavail. `proposal_nodir` never
// calls this. We never panic or block on anything but readdir/stat.
pub(crate) fn proposal_dir(no: u32, exp_dir: &str) -> Result<Option<std::path::PathBuf>, Fail> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    // ENOTDIR: a file where a dir is expected. A symlink loop (ELOOP) is neither, so it is an error.
    let absent = |e: &std::io::Error| matches!(e.kind(), NotFound | NotADirectory);
    // Errors do not abort the scan (one unreadable sibling must not hide a readable proposal); they
    // are remembered and only matter when nothing matched.
    let err = std::cell::Cell::new(false);
    let note = |e: &std::io::Error| err.set(err.get() | !absent(e));
    let children = |dir: &std::path::Path| -> Vec<std::path::PathBuf> {
        match std::fs::read_dir(dir) {
            Ok(r) => r
                .filter_map(|e| match e {
                    Ok(e) => Some(e.path()),
                    Err(e) => {
                        note(&e);
                        None
                    }
                })
                .collect(),
            Err(e) => {
                note(&e);
                vec![]
            }
        }
    };
    let p = format!("p{no:06}");
    let mut found = None;
    'scan: for inst in children(exp_dir.as_ref()) {
        for cycle in children(&inst) {
            let d = cycle.join(&p);
            match std::fs::metadata(&d) {
                Ok(m) if m.is_dir() => {
                    found = Some(d);
                    break 'scan;
                }
                Ok(_) => {}
                Err(e) => note(&e),
            }
        }
    }
    if found.is_none() && err.get() { Err(Fail::Unavail) } else { Ok(found) }
}

// Like nobody on RHEL: "/" is root-owned and always present, so mkhomedir_helper leaves it alone.
pub(crate) fn home(dir: Option<std::path::PathBuf>) -> String {
    dir.and_then(|d| d.join("scratch/.exfl_prop_syn-home").to_str().map(String::from))
        .unwrap_or_else(|| "/".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_joins_scratch_or_falls_back() {
        assert_eq!(home(None), "/"); // no proposal dir
        let d = std::path::PathBuf::from("/x/FXE/202201/p900511");
        assert_eq!(home(Some(d)), "/x/FXE/202201/p900511/scratch/.exfl_prop_syn-home");
    }

    #[test]
    fn proposal_dir_distinguishes_absent_from_error() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        std::fs::create_dir_all(t.join("FXE/202230/p001234")).unwrap();
        let root = t.to_str().unwrap();
        assert_eq!(proposal_dir(1234, root).unwrap(), Some(t.join("FXE/202230/p001234")));
        assert_eq!(proposal_dir(1235, root).unwrap(), None);
        assert_eq!(proposal_dir(1234, t.join("absent").to_str().unwrap()).unwrap(), None);
        // a symlink loop is an error, not absence
        std::os::unix::fs::symlink(t.join("loop"), t.join("loop")).unwrap();
        assert_eq!(proposal_dir(1235, root), Err(Fail::Unavail));
        assert_eq!(proposal_dir(1234, root).unwrap(), Some(t.join("FXE/202230/p001234"))); // ELOOP sibling does not hide a match
    }
}
