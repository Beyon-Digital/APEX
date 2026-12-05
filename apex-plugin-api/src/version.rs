//! The version of the host API, which is also the version of the WIT package.

use semver::Version;

/// The host API this build implements.
pub const HOST_API: &str = "0.1.0";

pub fn host_api() -> Version {
    Version::parse(HOST_API).expect("HOST_API is a semantic version")
}

/// Whether a host implementing `host` can run a plugin built against `built`: the same major
/// number, a host that is not older, and before 1.0 the same minor number too. Pre-releases are
/// never compatible.
pub fn api_compatible(host: &Version, built: &Version) -> bool {
    let numbers = |v: &Version| (v.major, v.minor, v.patch);
    host.pre.is_empty()
        && built.pre.is_empty()
        && host.major == built.major
        && numbers(host) >= numbers(built)
        && (host.major != 0 || host.minor == built.minor)
}
