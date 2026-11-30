// Needs the module installed in nsswitch plus the external group fixtures; see tests/scripts/in-userns.sh and Dockerfile.
mod common;
use common::{fails, ok};
use rstest::rstest;

const U: &str = "600012342";
const N: &str = "euxfel-p001234";
const HOME: &str = ".exfl_prop_syn-home";

/// Points the module at a fake exp tree through PROPOSAL_NSS_EXP_DIR, read by the test-conf module
/// build. /etc is never written, so the nss tests run in parallel and never disturb other test binaries.
struct FakeExp(tempfile::TempDir);

impl FakeExp {
    fn new(dirs: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        for d in dirs {
            std::fs::create_dir_all(root.path().join(d)).unwrap();
        }
        // SAFETY: nextest runs each test in its own process and nothing else reads the env concurrently.
        unsafe { std::env::set_var("PROPOSAL_NSS_EXP_DIR", root.path()) };
        Self(root)
    }
    fn home(&self, rel: &str) -> String {
        format!("{}/{rel}/scratch/{HOME}", self.0.path().display())
    }
}

impl Drop for FakeExp {
    fn drop(&mut self) {
        // SAFETY: as in new().
        unsafe { std::env::remove_var("PROPOSAL_NSS_EXP_DIR") };
    }
}

// The fixture nsswitch.conf lists `proposal_nodir`; `proposal` (require the proposal dir) is selected per call.
fn svc(require: bool) -> &'static str {
    // A bare `getent -s <svc>` applies <svc> to every database, so the module's own getgrgid check of the
    // proposal gid would hit a service without group functions and the user would read as absent; `files` first avoids that.
    if require { "files proposal" } else { "files proposal_nodir" }
}

fn dir_of(key: &str, require: bool) -> String {
    ok("getent", &["-s", svc(require), "passwd", key])
        .trim()
        .split(':')
        .nth(5)
        .unwrap()
        .to_string()
}

#[test]
fn passwd_entry_by_uid_and_name() {
    let want = format!("{N}:*:{U}:15355:p001234 user:/:/sbin/nologin");
    assert_eq!(ok("getent", &["passwd", U]).trim(), want);
    assert_eq!(ok("getent", &["passwd", N]).trim(), want);
}

#[test]
fn id_has_primary_proposal_and_supplementary_groups() {
    let out = ok("id", &[N]);
    for part in [
        &format!("uid={U}({N})")[..],
        "gid=15355(exfel_prop_syn)",
        "600012342(60001234-part)",
        "3555(exfel)",
    ] {
        assert!(out.contains(part), "{part} missing from {out}");
    }
}

#[test]
fn no_proposal_group_means_no_user() {
    // 1235 has no external group; the rest are malformed or out of range
    for k in ["600012352", "euxfel-p001235", "599999999", "610000002", "600012341", "euxfel-p1234"] {
        fails("getent", &["passwd", k]);
    }
    fails("id", &["euxfel-p001235"]);
}

enum Want {
    Home(&'static str),
    Fallback,
    Absent,
}

// `require` selects the NSS service `proposal` over `proposal_nodir`. Proposal 1235 has no external group.
#[rstest]
// other proposals' dirs and plain files must not confuse the glob
#[case::home_from_instrument_and_cycle(&["FXE/202230/p001234", "FXE/202230/p001235", "SPB/202230/p009999"], true, 1234, Want::Home("FXE/202230/p001234"))]
#[case::nodir_never_scans_so_home_is_root_even_with_dir(&["FXE/202230/p001234"], false, 1234, Want::Fallback)]
#[case::nodir_with_unrelated_dir_is_root(&["FXE/202230/p001235"], false, 1234, Want::Fallback)]
#[case::require_hides_user_without_dir(&["FXE/202230/p001235"], true, 1234, Want::Absent)]
#[case::require_keeps_user_with_dir(&["FXE/202230/p001234"], true, 1234, Want::Home("FXE/202230/p001234"))]
#[case::require_still_needs_group(&["FXE/202230/p001235"], true, 1235, Want::Absent)]
fn home_dir(#[case] dirs: &[&str], #[case] require: bool, #[case] no: u32, #[case] want: Want) {
    let t = FakeExp::new(dirs);
    std::fs::create_dir_all(t.0.path().join("FXE")).unwrap();
    std::fs::write(t.0.path().join("FXE/stray"), "").unwrap();
    let name = format!("euxfel-p{no:06}");
    for k in [format!("60{no:06}2"), name.clone()] {
        match &want {
            Want::Home(rel) => assert_eq!(dir_of(&k, require), t.home(rel)),
            Want::Fallback => assert_eq!(dir_of(&k, require), "/"),
            Want::Absent => fails("getent", &["-s", svc(require), "passwd", &k]),
        }
    }
    // getent prints the user and the gids getgrouplist found; it succeeds even for an absent user
    let out = ok("getent", &["-s", svc(require), "initgroups", &name]);
    let id = format!("60{no:06}2");
    let want_ids: &[&str] = match want {
        Want::Absent => &[],
        _ => &[&id, "3555"],
    };
    assert_eq!(out.split_whitespace().skip(1).collect::<Vec<_>>(), want_ids, "{out}");
}

unsafe extern "C" {
    // <nss.h>, what `getent -s` uses: sets the services for one database in this process.
    fn __nss_configure_lookup(db: *const libc::c_char, services: *const libc::c_char) -> libc::c_int;
}

/// getpwnam_r and getpwuid_r through `files <svc>`, as sudo and slurmd call them: each gives the
/// return value (0, or the module's errno) and whether an entry was found. getent cannot tell
/// NOTFOUND from UNAVAIL (exit 2 for both); getpwnam_r returns 0 for NOTFOUND and errno for UNAVAIL.
fn getpw(svc: &str, no: u32) -> [(i32, bool); 2] {
    use std::ffi::CString;
    let services = CString::new(format!("files {svc}")).unwrap();
    let name = CString::new(format!("euxfel-p{no:06}")).unwrap();
    // SAFETY: C strings and buffers outlive the calls; nextest runs each test in its own process.
    unsafe {
        assert_eq!(__nss_configure_lookup(c"passwd".as_ptr(), services.as_ptr()), 0);
        let (mut pw, mut buf, mut res) = (std::mem::zeroed::<libc::passwd>(), [0 as libc::c_char; 1024], std::ptr::null_mut());
        let a = libc::getpwnam_r(name.as_ptr(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut res);
        let a = (a, !res.is_null());
        let b = libc::getpwuid_r(600_000_002 + 10 * no, &mut pw, buf.as_mut_ptr(), buf.len(), &mut res);
        [a, (b, !res.is_null())]
    }
}

#[test]
fn scan_error_is_eio_and_empty_tree_is_absent() {
    let t = FakeExp::new(&[]);
    // an empty tree is an authoritative absence
    assert_eq!(getpw("proposal", 1234), [(0, false); 2]);
    // a symlink loop makes read_dir fail with ELOOP, which is neither NotFound nor NotADirectory and fires as root
    std::os::unix::fs::symlink("loop", t.0.path().join("loop")).unwrap();
    // SAFETY: as in FakeExp::new.
    unsafe { std::env::set_var("PROPOSAL_NSS_EXP_DIR", t.0.path().join("loop")) };
    assert_eq!(getpw("proposal", 1234), [(libc::EIO, false); 2]);
    assert_eq!(
        ok("getent", &["-s", "proposal", "initgroups", "euxfel-p001234"])
            .split_whitespace()
            .count(),
        1
    ); // no gids on a scan error
    // the group decides first: no proposal group, no scan, no error
    assert_eq!(getpw("proposal", 1235), [(0, false); 2]);
    // proposal_nodir never touches the filesystem
    assert_eq!(getpw("proposal_nodir", 1234), [(0, true); 2]);
}
