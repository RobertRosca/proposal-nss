use libc::uid_t;
use libnss::group::Group;
use libnss::initgroups::InitgroupsHooks;
use libnss::interop::Response;
use libnss::passwd::{Passwd, PasswdHooks};
use libnss::{libnss_initgroups_hooks, libnss_passwd_hooks};

mod id;
mod proposal;

use id::{id_of, id_to_no, name_to_no};
use proposal::{exists, exp_dir, home, proposal_dir};

const PRIMARY_GID: u32 = 15355; // exfel_prop_syn; unconfirmed in LDAP, tracked in proposal-nss-wok
const SUPP_GID: u32 = 3555; // exfel

// Why a lookup could not be answered; NotFound is reserved for "answered: absent", so Slurm holds
// a launch on a transient failure instead of treating the user as gone.
#[derive(Debug, PartialEq)]
pub(crate) enum Fail {
    TryAgain,
    Unavail,
}

// NSS service: `proposal` (Strict) or `proposal_nodir` (NoDir).
#[derive(Clone, Copy, PartialEq)]
enum Service {
    Strict,
    NoDir,
}

fn passwd(no: u32, dir: Option<std::path::PathBuf>) -> Passwd {
    let name = format!("euxfel-p{no:06}");
    Passwd {
        dir: home(dir),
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

// glibc hands the callers the errno left behind on TryAgain/Unavail, and libnss leaves errno
// untouched on non-success in passwd lookups (a stale one, e.g. EISDIR from our own read, was seen
// leaking), so set it here: EAGAIN for TryAgain (never ERANGE, which means "grow the buffer"), EIO
// for Unavail. initgroups overwrites it with ENOENT in the libnss glue (initgroups.rs:37,45).
fn found<T>(v: Result<Option<T>, Fail>) -> Response<T> {
    use nix::errno::Errno;
    match v {
        Ok(v) => v.map_or(Response::NotFound, Response::Success),
        Err(Fail::TryAgain) => {
            Errno::EAGAIN.set();
            Response::TryAgain
        }
        Err(Fail::Unavail) => {
            Errno::EIO.set();
            Response::Unavail
        }
    }
}

// Cheap id/name check first, so misses never touch the group or the exp tree; then the group.
// With Service::Strict (NSS service `proposal`, hosts that mount the exp tree) the proposal directory
// must exist too, so nobody can switch to a proposal user without one; `build` gets that dir.
// Service::NoDir (`proposal_nodir`, hosts without the tree) never reads the filesystem: the group decides
// and `build` gets None (pw_dir "/").
fn lookup<T>(no: Option<u32>, svc: Service, build: impl FnOnce(u32, Option<std::path::PathBuf>) -> T) -> Response<T> {
    found((|| {
        let Some(n) = no else { return Ok(None) };
        if !exists(n)? {
            return Ok(None);
        }
        if svc == Service::NoDir {
            return Ok(Some(build(n, None)));
        }
        Ok(proposal_dir(n, &exp_dir())?.map(|d| build(n, Some(d))))
    })())
}

// One .so, two NSS services: libnss names the _nss_<ident>_* symbols after the first macro argument,
// and the RPM symlinks libnss_proposal_nodir.so.2 to libnss_proposal.so.2.
macro_rules! service {
    ($ident:ident, $ty:ident) => {
        struct $ty;
        libnss_passwd_hooks!($ident, $ty);
        impl PasswdHooks for $ty {
            // no enumeration of 1M synthetic users
            fn get_all_entries() -> Response<Vec<Passwd>> {
                Response::Success(vec![])
            }
            fn get_entry_by_uid(uid: uid_t) -> Response<Passwd> {
                lookup(id_to_no(uid), Service::$ty, passwd)
            }
            fn get_entry_by_name(name: String) -> Response<Passwd> {
                lookup(name_to_no(&name), Service::$ty, passwd)
            }
        }
        libnss_initgroups_hooks!($ident, $ty);
        impl InitgroupsHooks for $ty {
            fn get_entries_by_user(user: String) -> Response<Vec<Group>> {
                lookup(name_to_no(&user), Service::$ty, |n, _| vec![member(id_of(n)), member(SUPP_GID)])
            }
        }
    };
}

// `proposal`: the proposal dir must exist (login/compute nodes). `proposal_nodir`: the group alone decides (slurm head nodes).
service!(proposal, Strict);
service!(proposal_nodir, NoDir);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwd_entry() {
        let p = passwd(900_511, None);
        assert_eq!((p.name.as_str(), p.uid, p.gid), ("euxfel-p900511", 609_005_112, 15355));
        assert_eq!(p.gecos, "p900511 user");
        assert_eq!(p.dir, "/"); // no proposal dir
        let d = std::path::PathBuf::from("/x/FXE/202201/p900511");
        assert_eq!(passwd(900_511, Some(d)).dir, "/x/FXE/202201/p900511/scratch/.exfl_prop_syn-home");
        assert_eq!(name_to_no(&p.name), Some(900_511));
    }

    #[test]
    fn failures_map_to_status() {
        assert_eq!(found(Ok(None::<u32>)), Response::NotFound);
        assert_eq!(found(Ok(Some(1))), Response::Success(1));
        use nix::errno::Errno;
        assert_eq!(found::<u32>(Err(Fail::Unavail)), Response::Unavail);
        assert_eq!(Errno::last(), Errno::EIO);
        assert_eq!(found::<u32>(Err(Fail::TryAgain)), Response::TryAgain);
        assert_eq!(Errno::last(), Errno::EAGAIN);
    }
}
