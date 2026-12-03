use libc::uid_t;
use libnss::group::Group;
use libnss::initgroups::InitgroupsHooks;
use libnss::interop::Response;
use libnss::passwd::{Passwd, PasswdHooks};
use libnss::{libnss_initgroups_hooks, libnss_passwd_hooks};

mod id;

use id::{id_of, id_to_no, name_to_no};

const PRIMARY_GID: u32 = 15355; // exfel_prop_syn; unconfirmed in LDAP, tracked in proposal-nss-wok
const SUPP_GID: u32 = 3555; // exfel
const HOME_PREFIX: &str = "/gpfs/exfel/exp/.by-proposal";

// Why a lookup could not be answered; NotFound is reserved for "answered: absent", so Slurm holds
// a launch on a transient failure instead of treating the user as gone.
#[derive(Debug, PartialEq)]
pub(crate) enum Fail {
    TryAgain,
}

// The proposal group is managed elsewhere (LDAP); a user exists only if it does.
// We expose no groups, so this lookup cannot recurse into this module.
// A getgrgid_r failure (sssd/LDAP EAGAIN/EIO, ERANGE at the cap) is TryAgain; POSIX also lets
// ENOENT/ESRCH/EBADF/EPERM mean "no such group".
fn exists(no: u32) -> Result<bool, Fail> {
    use nix::errno::Errno::{EBADF, ENOENT, EPERM, ESRCH};
    match nix::unistd::Group::from_gid(id_of(no).into()) {
        Ok(g) => Ok(g.is_some()),
        Err(ENOENT | ESRCH | EBADF | EPERM) => Ok(false),
        Err(_) => Err(Fail::TryAgain),
    }
}

// .by-proposal/p{no} links to {instrument}/{cycle}/p{no}; see proposal-nss-54t for missing links.
fn home(no: u32) -> String {
    format!("{HOME_PREFIX}/p{no:06}/scratch/.exfl_prop_syn-home")
}

fn passwd(no: u32) -> Passwd {
    let name = format!("euxfel-p{no:06}");
    Passwd {
        dir: home(no),
        name,
        passwd: "*".into(), // locked; "x" makes pam_unix look up a shadow entry we don't provide
        uid: id_of(no),
        gid: PRIMARY_GID,
        gecos: format!("p{no:06} user"),
        shell: "/sbin/nologin".into(),
    }
}

// initgroups only reads the gid; the real entries live in other NSS sources.
fn member(gid: u32) -> Group {
    Group {
        name: String::new(),
        passwd: "x".into(),
        gid,
        members: vec![],
    }
}

// glibc reports the errno left on TryAgain and libnss leaves it stale, so set EAGAIN (never ERANGE,
// which means "grow the buffer"); the libnss initgroups glue overwrites it with ENOENT.
fn found<T>(v: Result<Option<T>, Fail>) -> Response<T> {
    match v {
        Ok(v) => v.map_or(Response::NotFound, Response::Success),
        Err(Fail::TryAgain) => {
            nix::errno::Errno::EAGAIN.set();
            Response::TryAgain
        }
    }
}

// Cheap id/name check first, so misses never touch the group; then the group decides.
fn lookup<T>(no: Option<u32>, build: impl FnOnce(u32) -> T) -> Response<T> {
    found(no.map_or(Ok(None), |n| Ok(exists(n)?.then(|| build(n)))))
}

struct Proposal;
libnss_passwd_hooks!(proposal, Proposal);
impl PasswdHooks for Proposal {
    // no enumeration of 1M synthetic users
    fn get_all_entries() -> Response<Vec<Passwd>> {
        Response::Success(vec![])
    }
    fn get_entry_by_uid(uid: uid_t) -> Response<Passwd> {
        lookup(id_to_no(uid), passwd)
    }
    fn get_entry_by_name(name: String) -> Response<Passwd> {
        lookup(name_to_no(&name), passwd)
    }
}
libnss_initgroups_hooks!(proposal, Proposal);
impl InitgroupsHooks for Proposal {
    fn get_entries_by_user(user: String) -> Response<Vec<Group>> {
        lookup(name_to_no(&user), |n| vec![member(id_of(n)), member(SUPP_GID)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwd_entry() {
        let p = passwd(900_511);
        assert_eq!((p.name.as_str(), p.uid, p.gid), ("euxfel-p900511", 609_005_112, 15355));
        assert_eq!(p.gecos, "p900511 user");
        assert_eq!(p.dir, "/gpfs/exfel/exp/.by-proposal/p900511/scratch/.exfl_prop_syn-home");
        assert_eq!(name_to_no(&p.name), Some(900_511));
    }

    #[test]
    fn failures_map_to_status() {
        assert_eq!(found(Ok(None::<u32>)), Response::NotFound);
        assert_eq!(found(Ok(Some(1))), Response::Success(1));
        use nix::errno::Errno;
        assert_eq!(found::<u32>(Err(Fail::TryAgain)), Response::TryAgain);
        assert_eq!(Errno::last(), Errno::EAGAIN);
    }
}
