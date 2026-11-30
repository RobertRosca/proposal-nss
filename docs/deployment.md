# Deployment / configuration management

The package installs everything it can itself. A host manager (e.g. Puppet) only has to do the following.

Tested in the container image (`Dockerfile`, ci profile): AlmaLinux 9.8 (glibc 2.34), sudo 1.9.17p2,
Slurm 25.11.5 (built from the SchedMD tarball), MariaDB 10.5, nsswitch `files sss systemd proposal_nodir`
without a running sssd. The target runs RHEL 9.8 with the same glibc, sudo and Slurm versions.

## Must be provided by the site

| What | Why |
|------|-----|
| Groups `exfel` and `exfel_prop_syn`, user `xdamnprd` (directory service) | Proposal users get these as gids; sudoers rule names them. Package does not create them. |
| `/etc/nsswitch.conf` entries (below) | glibc NSS has no drop-in mechanism, so the package cannot edit it. |
| GIDs `exfel_prop_syn` = 15355 and `exfel` = 3555 | Compiled into the module, must match `getent group exfel_prop_syn` / `exfel`. 15355 is unconfirmed in LDAP. |
| `/etc/sudoers.d/proposal-spawner`, mode 0440, on hosts that spawn proposal jobs | Note that this rule is in the package only as a `%doc` example (`/usr/share/doc/proposal-nss/proposal-spawner`), it is not installed. Validate with `visudo -cf`. |

### nsswitch.conf

The package ships one module under two NSS service names. Append the one for the host role to the
existing `passwd` and `group` lines:

- `proposal`: the proposal directory must exist (login and compute nodes, which mount the exp tree).
- `proposal_nodir`: the proposal group alone decides (slurm head nodes, without the exp tree).

Head nodes:

```
passwd:     files sss systemd proposal_nodir
group:      files sss systemd proposal_nodir
```

Login and compute nodes:

```
passwd:     files sss systemd proposal
group:      files sss systemd proposal
```

Keep the service after the real sources so real users always win. The module has no group
lookups, only an initgroups hook, which glibc calls from the `group` sources. Do not add an
`initgroups:` line: it replaces the `group` sources for supplementary groups, so a line
without `sss` would strip LDAP users' groups.

If `/etc/nsswitch.conf` is owned by another Puppet module (e.g. `ldap::client`), make the
change there; a separate resource editing the file would be overwritten.

## Slurm partitions with AllowGroups

Proposal users are denied by `AllowGroups=exfel_prop_syn` or `AllowGroups=exfel` on their own.
slurmctld builds its allowed-uid list from group members and a passwd enumeration, neither of
which the module provides, and it never consults supplementary groups.

Append `exfel_prop_syn` to the existing `AllowGroups` of every partition proposal users must reach
(`upex`, `exfel`), keeping the current groups:

```
PartitionName=upex ... AllowGroups=<existing groups>,exfel_prop_syn
```

This works through slurmctld's fallback that compares the user's primary group name with
`AllowGroups` (`validate_group` in `partition_mgr.c`, identical in 24.11.5 and 25.11.5). It needs:

- at least one other listed group that resolves with members on the slurmctld host
  (`getent group <name>` there; an empty allowed-uid list denies immediately);
- `getent group exfel_prop_syn` resolving on the slurmctld host, so the passwd gid maps to a name.

`exfel_prop_syn` alone in `AllowGroups` always denies. The fallback is undocumented behaviour;
re-run `tests/slurm.rs` (`allowgroups_real_plus_synthetic_group_accepts_proposal_user`) against
each new Slurm release. `AllowAccounts` is the alternative if the access semantics may change.

Production runs `GroupUpdateTime=600` with `GroupUpdateForce=1`, so `AllowGroups` changes for proposal
users can take up to 10 minutes to apply.

Proposal users also need a Slurm association, see [association-provisioning.md](association-provisioning.md).

## Installed by the package (do not template, or use `noreplace`-safe overrides)

| File | Notes |
|------|-------|
| `/usr/lib64/libnss_proposal.so.2` | The NSS module, service `proposal`. |
| `/usr/lib64/libnss_proposal_nodir.so.2` | Symlink to the same module, service `proposal_nodir`. |

## Puppet sketch

```puppet
package { 'proposal-nss': ensure => installed }

file { '/etc/sudoers.d/proposal-spawner':
  content      => "xdamnprd ALL=(%exfel_prop_syn) NOPASSWD: ALL\n",
  mode         => '0440',
  validate_cmd => '/usr/sbin/visudo -cf %',
}

# nsswitch.conf: append `proposal` (login/compute) or `proposal_nodir` (head) to passwd and group in the module that owns the file
```

### Home directory

`pw_dir` is `/gpfs/exfel/exp/{instrument}/{cycle}/p{no:06}/scratch/.exfl_prop_syn-home`. The uid only
encodes the proposal number, so the module scans `/gpfs/exfel/exp/*/*/p{no:06}` on every passwd lookup
(no cache; new proposals show up at once). The scan stops at the first match, so a proposal
present in several cycles gets whichever directory the filesystem lists first (none on Maxwell).
If none match (or the exp tree is unreadable, e.g. GPFS not
mounted) `pw_dir` is `/tmp/{user}`, e.g. `/tmp/euxfel-p001240`; the user itself stays
visible, since existence is decided by the proposal group (only with `proposal_nodir`). The
module never creates either directory; the Slurm prolog's `mkhomedir_helper` does.

If the fallback path already exists but is not a directory owned by the proposal user (a symlink,
another owner, or group/world-writable), `pw_dir` is `/` instead.

### Lookup failures

A failed `getgrgid_r` (sssd/LDAP `EAGAIN`/`EIO`, or `ERANGE` at the 1 MiB cap) returns `TRYAGAIN`, and
with `proposal` an I/O error on the exp tree other than `ENOENT` returns `UNAVAIL`, so callers
see an error and not an authoritative "no such user". passwd lookups set `errno` to `EAGAIN`
(`TRYAGAIN`) or `EIO` (`UNAVAIL`). A tree scan error counts only when no proposal directory was
found in any readable subtree. The libnss glue forces `ENOENT` on every non-success initgroups
result, so there the status is visible to glibc's source chain but not in `errno`.

Limitation: `getgrgid_r` reports the status of the last group service glibc called. With
`group: files sss systemd proposal` (or `proposal_nodir`) the module has no group functions, so `systemd` is last and
answers `NOTFOUND`; an `sss` `UNAVAIL` (sssd down or restarting) still gives rc=0 with no result,
and the module answers `NOTFOUND`. The `TRYAGAIN` mapping only applies when the failure survives to the return code.

### Require proposal directory

Service `proposal` is for hosts that mount the exp tree (login and compute nodes). A
proposal user is then visible, to passwd and initgroups lookups alike, only while `/gpfs/exfel/exp/*/*/p{no:06}` exists, so `sudo -u` and job launch fail for a proposal without a
directory and `pw_dir` is never the fallback home. Only that directory is required; the
`scratch/.exfl_prop_syn-home` home is created by `mkhomedir_helper`.

Use `proposal_nodir` only on the slurm head nodes, the only hosts without the tree. With `proposal` there,
every proposal user vanishes, so slurmctld and `sbatch` reject all jobs and the `AllowGroups` fallback above
fails. On a host using `proposal`, an unmounted exp tree hides all proposal users.

Observed with Slurm 24.11.5 and 25.11.5 (tests in `tests/slurm_conf.rs`):

- Directory missing at submit: `sbatch --uid` fails with `Invalid --uid specification` when
  submitting from a host using `proposal`; the prolog never runs, so no fallback home is created.
- Directory missing at launch (or vanishes while the job is queued): slurmd cannot resolve the user,
  slurmctld requeues the job and holds it (`Reason=launch_failed_requeued_held`); the node stays idle.
  A held job does not run again by itself, even once the directory is back: `scontrol release <id>` it,
  and it starts once the requeue delay has passed (`BeginTime`, `AuthInfo=cred_expire` + 1 s, default 121 s).
