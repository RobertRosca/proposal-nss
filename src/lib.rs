use libc::uid_t;
use libnss::group::Group;
use libnss::initgroups::InitgroupsHooks;
use libnss::interop::Response;
use libnss::passwd::{Passwd, PasswdHooks};
use libnss::{libnss_initgroups_hooks, libnss_passwd_hooks};

const EXP_DIR: &str = "/gpfs/exfel/exp";
const PRIMARY_GID: u32 = 15355; // exfel_prop_syn; unconfirmed in LDAP, tracked in proposal-nss-wok
const SUPP_GID: u32 = 3555; // exfel

// Why a lookup could not be answered; NotFound is reserved for "answered: absent", so Slurm holds
// a launch on a transient failure instead of treating the user as gone.
#[derive(Debug, PartialEq)]
enum Fail {
    TryAgain,
    Unavail,
}

// Test builds (`--features test-conf`) let each test point the module at its own exp tree. Release
// builds have no environment lookup, so setuid callers (sudo) cannot redirect it.
fn exp_dir() -> String {
    #[cfg(feature = "test-conf")]
    if let Ok(p) = std::env::var("PROPOSAL_NSS_EXP_DIR") {
        return p;
    }
    EXP_DIR.into()
}

// uid == gid of the externally managed proposal group: `60{no:06}2`.
fn id_of(no: u32) -> u32 {
    600_000_002 + 10 * no
}

fn id_to_no(id: u32) -> Option<u32> {
    let d = id.checked_sub(600_000_002).filter(|d| d % 10 == 0)?;
    Some(d / 10).filter(|n| *n < 1_000_000)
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

// With Service::Strict (NSS service `proposal`, hosts that mount the exp tree) the proposal directory
// must exist too, so nobody can switch to a proposal user without one. Service `proposal_nodir`
// (Service::NoDir, hosts without the tree) skips that check.
// Returns the proposal dir found, scanned when Strict or `need_dirs` (the caller builds
// a passwd entry), so the exp tree is read once per lookup.
#[derive(Clone, Copy, PartialEq)]
enum Service {
    Strict,
    NoDir,
}

fn live(no: u32, svc: Service, need_dirs: bool) -> Result<Option<Option<std::path::PathBuf>>, Fail> {
    let require_prop_dir = svc == Service::Strict;
    if !exists(no)? {
        return Ok(None);
    }
    if !(require_prop_dir || need_dirs) {
        return Ok(Some(None));
    }
    match proposal_dir(no, &exp_dir()) {
        Ok(None) if require_prop_dir => Ok(None),
        Ok(d) => Ok(Some(d)),
        Err(e) if require_prop_dir => Err(e),
        Err(_) => Ok(Some(None)),
    }
}

fn name_to_no(name: &str) -> Option<u32> {
    let digits = name.strip_prefix("euxfel-p")?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

// Home = {exp_dir}/{instrument}/{cycle}/p{no:06}/scratch/.exfl_prop_syn-home. The uid only encodes
// the proposal number, so find instrument/cycle by scanning {exp_dir}/*/*/p{no:06} (one readdir
// per instrument; no caching, so new proposals appear immediately). The scan returns on the first
// match: a proposal in several cycles/instruments (none on Maxwell) gets whichever readdir lists
// first. No match, or any I/O error (GPFS unmounted, permissions): "/". With
// `proposal_nodir` the user is still returned (its existence is decided by the group, not
// the filesystem), and we never panic or block on anything but readdir/stat. With
// `proposal`, an I/O error other than ENOENT is Unavail rather than "no such proposal".
fn proposal_dir(no: u32, exp_dir: &str) -> Result<Option<std::path::PathBuf>, Fail> {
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
fn home(dir: Option<std::path::PathBuf>) -> String {
    dir.and_then(|d| d.join("scratch/.exfl_prop_syn-home").to_str().map(String::from))
        .unwrap_or_else(|| "/".into())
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

// Cheap id/name check first, so misses never touch the group or the exp tree; then liveness.
fn lookup<T>(no: Option<u32>, svc: Service, need_dirs: bool, build: impl FnOnce(u32, Option<std::path::PathBuf>) -> T) -> Response<T> {
    found((|| {
        let Some(n) = no else { return Ok(None) };
        Ok(live(n, svc, need_dirs)?.map(|d| build(n, d)))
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
                lookup(id_to_no(uid), Service::$ty, true, passwd)
            }
            fn get_entry_by_name(name: String) -> Response<Passwd> {
                lookup(name_to_no(&name), Service::$ty, true, passwd)
            }
        }
        libnss_initgroups_hooks!($ident, $ty);
        impl InitgroupsHooks for $ty {
            fn get_entries_by_user(user: String) -> Response<Vec<Group>> {
                lookup(name_to_no(&user), Service::$ty, false, |n, _| {
                    vec![member(id_of(n)), member(SUPP_GID)]
                })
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
    fn mapping() {
        assert_eq!(id_to_no(600_000_001), None);
        assert_eq!(id_to_no(600_000_002), Some(0));
        assert_eq!(id_to_no(609_005_112), Some(900_511));
        assert_eq!(id_to_no(609_005_111), None);
        assert_eq!(id_to_no(609_999_992), Some(999_999));
        assert_eq!(id_to_no(610_000_002), None);
        let p = passwd(900_511, None);
        assert_eq!((p.name.as_str(), p.uid, p.gid), ("euxfel-p900511", 609_005_112, 15355));
        assert_eq!(p.gecos, "p900511 user");
        assert_eq!(p.dir, "/"); // no proposal dir
        let d = std::path::PathBuf::from("/x/FXE/202201/p900511");
        assert_eq!(passwd(900_511, Some(d)).dir, "/x/FXE/202201/p900511/scratch/.exfl_prop_syn-home");
        assert_eq!(name_to_no(&p.name), Some(900_511));
        for bad in ["euxfel-p1234", "euxfel-p1000000", "euxfel-p+12345", "euxfel-p00123x", "root"] {
            assert_eq!(name_to_no(bad), None, "{bad}");
        }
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
