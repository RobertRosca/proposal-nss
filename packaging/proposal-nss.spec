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
# /etc/nsswitch.conf ("proposal") and
# /etc/sudoers.d/proposal-spawner (shipped as %%doc) are managed by Puppet,
# see docs/deployment.md (installed as %%doc).

%description
glibc NSS module (libnss_proposal.so.2) and an example sudoers rule that lets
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

%check
visudo -cf packaging/etc/sudoers.d/proposal-spawner

%files
%doc docs/deployment.md packaging/etc/sudoers.d/proposal-spawner
%{_libdir}/libnss_proposal.so.2

%changelog
* Thu Dec 10 2026 Robert Rosca <32569096+RobertRosca@users.noreply.github.com> - 0.1.3-1
- Build pw_dir under /data/exfel/.proposal-usr-home

* Wed Dec 02 2026 Robert Rosca <32569096+RobertRosca@users.noreply.github.com> - 0.1.2-1
- Drop the config file; one NSS service (proposal)
- Build pw_dir from the .by-proposal alias, with no filesystem access

* Fri Nov 27 2026 Robert Rosca <32569096+RobertRosca@users.noreply.github.com> - 0.1.1-1
- First release (the v0.1.0 tag is reserved by a deleted immutable release)

* Wed Nov 04 2026 Robert Rosca <32569096+RobertRosca@users.noreply.github.com> - 0.1.0-1
- Initial package
