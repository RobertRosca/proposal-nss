use crate::Fail;
use crate::id::id_of;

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

// .by-proposal/p{no} links to {instrument}/{cycle}/p{no}; see proposal-nss-54t for missing links.
pub(crate) fn home(no: u32) -> String {
    format!("/gpfs/exfel/exp/.by-proposal/p{no:06}/scratch/.exfl_prop_syn-home")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_is_alias_path() {
        assert_eq!(home(900_511), "/gpfs/exfel/exp/.by-proposal/p900511/scratch/.exfl_prop_syn-home");
    }
}
