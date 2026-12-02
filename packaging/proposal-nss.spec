# Version is overridden by the build target from Cargo.toml.
%{!?pkg_version:%global pkg_version 0.1.2}

Name:           proposal-nss
Version:        %{pkg_version}
Release:        1%{?dist}
Summary:        NSS module synthesising proposal users for sudo/Slurm
License:        LicenseRef-Proprietary
Source0:        %{name}-%{version}.tar.gz
# Output of `cargo vendor`; mock/rpmbuild chroots have no network.
Source1:        %{name}-%{version}-vendor.tar.gz

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  sudo
Requires:       sudo

# Site-provided: groups exfel/exfel_prop_syn and user xdamnprd come from the directory service.
# /etc/nsswitch.conf ("proposal" on login/compute nodes, "proposal_nodir" on head nodes) and
# /etc/sudoers.d/proposal-spawner (shipped as %%doc) are managed by Puppet,
# see docs/deployment.md (installed as %%doc).

%description
glibc NSS module (libnss_proposal.so.2, also as the NSS service proposal_nodir) and an example sudoers rule that lets
the spawner user switch to the synthetic proposal users.

%prep
%autosetup
tar xf %{SOURCE1}
mkdir -p .cargo
cat > .cargo/config.toml <<CFG
[source.crates-io]
replace-with = "vendored-sources"
[source.vendored-sources]
directory = "vendor"
CFG

%build
export RUSTFLAGS="%{?build_rustflags}"
cargo build --release --offline --frozen

%install
install -Dm755 target/release/libnss_proposal.so %{buildroot}%{_libdir}/libnss_proposal.so.2
# second NSS service (group decides, no proposal dir needed), same code
ln -s libnss_proposal.so.2 %{buildroot}%{_libdir}/libnss_proposal_nodir.so.2

%check
visudo -cf packaging/etc/sudoers.d/proposal-spawner
# the test-conf feature must never reach a release build: sudo would read a user-chosen exp tree
if grep -aq PROPOSAL_NSS_EXP_DIR target/release/libnss_proposal.so; then
  echo "release .so contains the PROPOSAL_NSS_EXP_DIR lookup (test-conf feature enabled)" >&2
  exit 1
fi

%files
%doc docs/deployment.md packaging/etc/sudoers.d/proposal-spawner
%{_libdir}/libnss_proposal.so.2
%{_libdir}/libnss_proposal_nodir.so.2

%changelog
* Wed Dec 02 2026 Robert Rosca <32569096+RobertRosca@users.noreply.github.com> - 0.1.2-1
- Drop the config file; select the variant by NSS service name (proposal, proposal_nodir)
- Use / as the fallback home; scan the exp tree with read_dir

* Fri Nov 27 2026 Robert Rosca <32569096+RobertRosca@users.noreply.github.com> - 0.1.1-1
- First release (the v0.1.0 tag is reserved by a deleted immutable release)

* Wed Nov 04 2026 Robert Rosca <32569096+RobertRosca@users.noreply.github.com> - 0.1.0-1
- Initial package
