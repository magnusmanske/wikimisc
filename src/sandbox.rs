//! Optional Landlock sandbox for the process.
//!
//! After start-up a tool usually needs only a few read-only paths, one or two
//! writable locations and a handful of TCP ports. Landlock lets the process
//! irrevocably give up everything else, without privileges. It is containment
//! for a bug or compromised dependency that achieves code execution or reads
//! arbitrary files; it does **not** protect against SQL injection, XSS, CSRF,
//! SSRF by host name, or secrets already in memory. It is cheap and worth
//! having, not a substitute for fixing those.
//!
//! ## Order of operations
//!
//! `landlock_restrict_self()` restricts the calling thread and threads created
//! afterwards; covering threads that already exist needs ABI 8 (Linux 7.0).
//! Apply the sandbox **before** building the Tokio runtime, or only the main
//! thread is restricted while worker threads keep full access. For that
//! reason `main` is synchronous and builds the runtime by hand:
//!
//! ```no_run
//! use wikimisc::sandbox::{self, Policy, SandboxMode};
//!
//! fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let mut policy = Policy::system();
//!     policy.add_read_only("public_html");
//!     policy.add_read_write(std::env::temp_dir());
//!     policy.connect_tcp.extend([80, 443, 3306]);
//!     // Apply the policy while the process is still single-threaded.
//!     let status = sandbox::enforce(SandboxMode::BestEffort, &policy)?;
//!     log::info!("sandbox status: {status}");
//!     // Build the runtime only after the restriction is in place.
//!     let runtime = tokio::runtime::Builder::new_multi_thread()
//!         .enable_all()
//!         .build()?;
//!     runtime.block_on(async {});
//!     Ok(())
//! }
//! ```
//!
//! ## Writing and testing a policy
//!
//! [`Policy`] is a plain value with no Linux types in it, and [`apply`] is a
//! no-op reporting [`SandboxStatus::NotEnforced`] elsewhere. Build the tool's
//! policy in a pure function (paths from the parsed config, ports from the
//! command and environment) and unit-test that function on any platform; then
//! run one Linux integration test against the real binary.
//!
//! Start from [`Policy::system()`] for the paths DNS, TLS, the dynamic loader,
//! process statistics and the allocator read. The helpers
//! [`Policy::add_read_only`] and [`Policy::add_read_write`] canonicalise,
//! skip missing paths and drop duplicates. The fields are public too, if a
//! tool learns paths after construction; `apply()` also skips and canonicalises
//! them.
//!
//! ## Pitfalls
//!
//! - **Single-file rules bind to an inode.** A file that is missing when the
//!   sandbox is applied cannot be granted later, and a file replaced by
//!   rename loses the rule. Create single-file state files empty before
//!   applying, and rewrite them in place; or put them in a dedicated state
//!   directory and grant the directory.
//! - **Do not grant all of `/proc`.** `/proc/self/environ` holds the
//!   environment, including credentials, and `/proc/self/cmdline`, maps and
//!   mounted files leak more. Grant only the individual files needed.
//! - **Under-granting system paths fails late.** DNS resolution loads NSS
//!   modules and reads `resolv.conf`/`hosts`/`nsswitch.conf` lazily, so the
//!   first error can appear minutes after start-up. Keep a real HTTPS request
//!   and a DNS lookup in the integration test.
//! - **Ports must be known at start-up.** If a listener is rebound after a
//!   server failure, that port must stay bindable. A URL parameter that can
//!   select any outgoing port cannot be allowed by a TCP allowlist; restrict
//!   it explicitly, and add configured ports (e.g. local SSH-tunnel ports or
//!   telemetry endpoints) to the policy. For tools that fetch arbitrary URLs,
//!   set [`Policy::connect_tcp_unrestricted`] instead — note that gives up
//!   outbound port filtering entirely.
//! - **Scopes (ABI 6)** additionally stop connections to abstract Unix sockets
//!   and signals to processes outside the sandbox; they are free and enabled
//!   when the kernel supports them.
//! - **UDP (ABI 10)** is deliberately not restricted here, so DNS over UDP
//!   keeps working on newer kernels.
//! - **`execve` is granted nowhere.** Reading shared objects only needs read
//!   access; programs cannot be executed, even from a writable directory.
//!
//! ## Reading the log line
//!
//! [`enforce`] logs one line at start-up:
//! `Sandbox (best-effort): fully enforced (Landlock: ABI 4)`. Grep for
//! `Sandbox`. A missing or partial ABI means filesystem rules only; `Landlock:
//! not available` means the kernel lacks `CONFIG_LSM=landlock` or the container
//! runtime's seccomp profile blocks the `landlock_*` syscalls. Under
//! `best-effort` the process still starts; under `require` it refuses to.
//!
//! | ABI | Linux | Adds |
//! | --- | --- | --- |
//! | 1 | 5.13 | filesystem rules |
//! | 2 | 5.19 | `Refer` |
//! | 3 | 6.2 | `Truncate` |
//! | 4 | 6.7 | TCP connect/bind by port |
//! | 5 | 6.10 | `IoctlDev` |
//! | 6 | 6.12 | scopes (abstract Unix sockets, signals) |
//! | 8 | 7.0 | restrictions cover existing threads |
//!
//! ## Migrating from a local `sandbox.rs`
//!
//! `listeria_rs` and `mixnmatch_rs` each carry a near-copy of this module.
//! The tool-independent items are here under the same names:
//!
//! - `Policy`, `SandboxMode`, `SandboxSupport`, `SandboxStatus`, `apply`,
//!   `status` and `mode_from` carry over. `Policy` gains `read_write` (and
//!   drops `send_udp`, since UDP is left unrestricted for now).
//! - `mode_from` now takes the configured string and the environment override
//!   separately: `mode_from(json["sandbox"].as_str(), env_override)`.
//! - `Policy::system()` replaces each tool's copy of the DNS/TLS/proc path
//!   list; callers add their own paths with `add_read_only()` /
//!   `add_read_write()`.
//! - `enforce()` replaces the mode logic in `listeria`'s `main`.
//! - `Command`, `Environment`, `policy()` and the tool's `extra_connect_ports`
//!   remain in the tool; they build a `Policy` and call `enforce()`.
//! - The tool's `tests/sandbox.rs` keeps working with `status()` and `apply()`;
//!   update only its imports.

use serde::{Deserialize, Deserializer};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Failure modes of the sandbox helpers.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SandboxError {
    /// The configured sandbox mode is not one of `off`, `best-effort` or
    /// `require`.
    #[error("unknown sandbox mode {0:?}")]
    UnknownMode(String),
    /// The kernel has Landlock, but applying the ruleset failed.
    #[error("cannot apply the Landlock sandbox: {0}")]
    Apply(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// `require` was requested, but the kernel enforced only part of the
    /// policy or none of it.
    #[error("sandbox is required but {0}")]
    NotFullyEnforced(SandboxStatus),
}

/// What the process may access after start-up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Policy {
    /// Paths the process may read, but not write or execute.
    pub read_only: Vec<PathBuf>,
    /// Paths the process may read and write, but not execute.
    pub read_write: Vec<PathBuf>,
    /// TCP ports the process may connect to.
    pub connect_tcp: BTreeSet<u16>,
    /// TCP ports the process may listen on.
    pub bind_tcp: BTreeSet<u16>,
    /// When `true`, outgoing TCP is not restricted and `connect_tcp` is
    /// ignored; `bind_tcp` still applies. For tools that fetch arbitrary URLs
    /// whose ports cannot be listed at start-up.
    pub connect_tcp_unrestricted: bool,
}

/// Paths every process needs read access to: shared objects, the CA bundle,
/// DNS/NSS configuration, the allocator's and process statistics' files, and
/// the cgroup. Deliberately narrow: `/proc/self/environ` is not included.
const SYSTEM_READ_ONLY: &[&str] = &[
    "/usr",
    "/lib",
    "/lib64",
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
    "/etc/gai.conf",
    "/etc/ssl",
    "/etc/ca-certificates",
    "/etc/wmcs-project",
    "/etc/ld.so.cache",
    "/etc/hostname",
    "/dev/urandom",
    // wikimisc::process_stats, telemetry binary hash and host name
    "/proc/self/status",
    "/proc/self/stat",
    "/proc/self/cgroup",
    "/proc/self/fd",
    "/proc/self/exe",
    "/proc/sys/kernel/hostname",
    "/proc/sys/vm/overcommit_memory",
    "/sys/fs/cgroup",
    "/sys/devices/system/node",
];

impl Policy {
    /// The system paths DNS, TLS, the dynamic loader, process statistics and
    /// the allocator need, `/dev/null` read-write (programs open it for
    /// writing), plus `$SSL_CERT_FILE` and `$SSL_CERT_DIR` when set. Missing
    /// paths are skipped and duplicates removed, so this is safe to use on
    /// any platform.
    #[must_use]
    pub fn system() -> Self {
        let mut policy = Self::default();
        for path in SYSTEM_READ_ONLY {
            policy.add_read_only(path);
        }
        policy.add_read_write("/dev/null");
        for variable in ["SSL_CERT_FILE", "SSL_CERT_DIR"] {
            if let Some(path) = std::env::var_os(variable) {
                policy.add_read_only(path);
            }
        }
        policy
    }

    /// Allow reading `path`. Does nothing if it does not exist; resolves
    /// symlinks and drops duplicates.
    pub fn add_read_only(&mut self, path: impl AsRef<Path>) -> &mut Self {
        push_existing(&mut self.read_only, path.as_ref());
        self
    }

    /// Allow reading and writing `path`. Does nothing if it does not exist;
    /// resolves symlinks and drops duplicates.
    pub fn add_read_write(&mut self, path: impl AsRef<Path>) -> &mut Self {
        push_existing(&mut self.read_write, path.as_ref());
        self
    }
}

/// Canonicalises and appends `path` if it exists and is not already listed.
fn push_existing(paths: &mut Vec<PathBuf>, path: &Path) {
    if let Ok(path) = path.canonicalize() {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
}

/// How strictly the sandbox is enforced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SandboxMode {
    /// Do not apply a sandbox; still probe and log Landlock support.
    Off,
    /// Apply what the kernel supports; log the result and continue on error.
    #[default]
    BestEffort,
    /// Refuse to start unless the sandbox is fully enforced.
    Require,
}

impl std::str::FromStr for SandboxMode {
    type Err = SandboxError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" => Ok(Self::Off),
            "best-effort" | "best_effort" => Ok(Self::BestEffort),
            "require" => Ok(Self::Require),
            _ => Err(SandboxError::UnknownMode(value.to_string())),
        }
    }
}

impl std::fmt::Display for SandboxMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Off => "off",
            Self::BestEffort => "best-effort",
            Self::Require => "require",
        })
    }
}

impl<'de> Deserialize<'de> for SandboxMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        value.parse().map_err(serde::de::Error::custom)
    }
}

/// Resolves the sandbox mode from the configured value and an environment
/// override. The override wins when set and non-empty. An unknown value is
/// logged and treated as [`SandboxMode::BestEffort`]; the default is
/// [`SandboxMode::BestEffort`].
#[must_use]
pub fn mode_from(configured: Option<&str>, env_override: Option<&str>) -> SandboxMode {
    let value = env_override
        .filter(|value| !value.trim().is_empty())
        .or_else(|| configured.filter(|value| !value.trim().is_empty()));
    match value {
        None => SandboxMode::BestEffort,
        Some(value) => value.parse().unwrap_or_else(|_| {
            log::warn!("Unknown sandbox mode {value:?}, using best-effort");
            SandboxMode::BestEffort
        }),
    }
}

/// What Landlock support the running system offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxSupport {
    /// Landlock works; the ABI the kernel agreed to, and optionally the
    /// higher ABI it advertised.
    Available {
        /// Effective Landlock ABI.
        effective_abi: u8,
        /// Kernel ABI, when higher than the effective one.
        kernel_abi: Option<u8>,
    },
    /// Landlock is not enabled in the kernel.
    NotEnabled,
    /// Landlock is not implemented by the kernel.
    NotImplemented,
    /// Not Linux: Landlock does not exist here.
    UnsupportedPlatform,
    /// The probe failed for another reason.
    Failed,
}

impl SandboxSupport {
    /// The effective Landlock ABI, or 0 when unavailable.
    #[must_use]
    pub const fn abi(self) -> u8 {
        match self {
            Self::Available { effective_abi, .. } => effective_abi,
            Self::NotEnabled | Self::NotImplemented | Self::UnsupportedPlatform | Self::Failed => 0,
        }
    }
}

impl std::fmt::Display for SandboxSupport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Available {
                effective_abi,
                kernel_abi: Some(kernel_abi),
            } if kernel_abi != effective_abi => {
                write!(f, "Landlock: ABI {effective_abi} (kernel ABI {kernel_abi})")
            }
            Self::Available { effective_abi, .. } => write!(f, "Landlock: ABI {effective_abi}"),
            Self::NotEnabled => write!(f, "Landlock: not available (not enabled in the kernel)"),
            Self::NotImplemented => write!(f, "Landlock: not available (not implemented)"),
            Self::UnsupportedPlatform => {
                f.write_str("Landlock: not available (unsupported platform)")
            }
            Self::Failed => f.write_str("Landlock: not available (probe failed)"),
        }
    }
}

/// Whether Landlock can be used on this system, without restricting the
/// calling thread.
#[cfg(target_os = "linux")]
#[must_use]
pub fn support() -> SandboxSupport {
    use landlock::{
        Access, AccessFs, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, ABI,
    };

    let Ok(probe) = std::thread::Builder::new()
        .name("landlock-probe".to_string())
        .spawn(
            || -> Result<landlock::LandlockStatus, Box<dyn std::error::Error + Send + Sync>> {
                let access = AccessFs::from_all(ABI::V1);
                let status = Ruleset::default()
                    .handle_access(access)?
                    .create()?
                    .add_rule(PathBeneath::new(PathFd::new("/")?, access))?
                    .restrict_self()?;
                Ok(status.landlock)
            },
        )
    else {
        return SandboxSupport::Failed;
    };
    match probe.join() {
        Ok(Ok(landlock::LandlockStatus::Available {
            effective_abi,
            kernel_abi,
        })) => SandboxSupport::Available {
            effective_abi: effective_abi as u8,
            kernel_abi: kernel_abi.and_then(|abi| u8::try_from(abi).ok()),
        },
        Ok(Ok(landlock::LandlockStatus::NotEnabled)) => SandboxSupport::NotEnabled,
        Ok(Ok(landlock::LandlockStatus::NotImplemented)) => SandboxSupport::NotImplemented,
        Ok(Err(_)) | Err(_) => SandboxSupport::Failed,
    }
}

/// Whether Landlock can be used on this system; see [`support`].
#[cfg(not(target_os = "linux"))]
#[must_use]
pub const fn support() -> SandboxSupport {
    SandboxSupport::UnsupportedPlatform
}

/// Alias of [`support`], kept for callers migrating from a local module.
#[must_use]
pub fn status() -> SandboxSupport {
    support()
}

/// How fully the requested sandbox was enforced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxStatus {
    /// Every requested right was enforced.
    FullyEnforced,
    /// Some requested rights were unavailable on this kernel.
    PartiallyEnforced,
    /// Nothing was enforced (or the sandbox is off/unsupported).
    NotEnforced,
}

impl std::fmt::Display for SandboxStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::FullyEnforced => "fully enforced",
            Self::PartiallyEnforced => "partially enforced",
            Self::NotEnforced => "not enforced",
        })
    }
}

#[cfg(target_os = "linux")]
fn apply_error<E: std::error::Error + Send + Sync + 'static>(error: E) -> SandboxError {
    SandboxError::Apply(Box::new(error))
}

/// Applies the policy to the calling thread. Best effort: rights the running
/// kernel does not support are left unrestricted and reported as partial.
/// Paths that no longer exist are skipped with a warning.
#[cfg(target_os = "linux")]
pub fn apply(policy: &Policy) -> Result<SandboxStatus, SandboxError> {
    use landlock::{
        Access, AccessFs, AccessNet, BitFlags, NetPort, PathBeneath, PathFd, Ruleset, RulesetAttr,
        RulesetCreatedAttr, RulesetStatus, Scope, ABI,
    };

    let (abi, abi_number) = match support() {
        SandboxSupport::Available { effective_abi, .. } => {
            (ABI::from(i32::from(effective_abi)), effective_abi)
        }
        SandboxSupport::NotEnabled
        | SandboxSupport::NotImplemented
        | SandboxSupport::UnsupportedPlatform
        | SandboxSupport::Failed => return Ok(SandboxStatus::NotEnforced),
    };
    if abi == ABI::Unsupported {
        return Ok(SandboxStatus::NotEnforced);
    }

    let mut ruleset = Ruleset::default()
        .handle_access(AccessFs::from_all(abi))
        .map_err(apply_error)?;
    if abi >= ABI::V4 {
        // Only the TCP rights; UDP stays unrestricted (DNS needs it).
        let net: BitFlags<AccessNet> = match policy.connect_tcp_unrestricted {
            true => AccessNet::BindTcp.into(),
            false => AccessNet::ConnectTcp | AccessNet::BindTcp,
        };
        ruleset = ruleset.handle_access(net).map_err(apply_error)?;
    }
    if abi >= ABI::V6 {
        ruleset = ruleset
            .scope(Scope::from_all(ABI::V6))
            .map_err(apply_error)?;
    }
    let mut ruleset = ruleset.create().map_err(apply_error)?;

    let add_path = |ruleset: landlock::RulesetCreated, path: &Path, rights: BitFlags<AccessFs>| {
        let canonical = match path.canonicalize() {
            Ok(path) => path,
            Err(error) => {
                log::warn!("Sandbox: skipping {}: {error}", path.display());
                return Ok(ruleset);
            }
        };
        let fd = match PathFd::new(&canonical) {
            Ok(fd) => fd,
            Err(error) => {
                log::warn!("Sandbox: skipping {}: {error}", canonical.display());
                return Ok(ruleset);
            }
        };
        ruleset
            .add_rule(PathBeneath::new(fd, rights))
            .map_err(apply_error)
    };

    for path in &policy.read_only {
        let canonical = path.canonicalize().ok();
        let rights: BitFlags<AccessFs> = match canonical.as_deref().is_some_and(Path::is_dir) {
            true => AccessFs::ReadFile | AccessFs::ReadDir,
            false => AccessFs::ReadFile.into(),
        };
        ruleset = add_path(ruleset, path, rights)?;
    }
    for path in &policy.read_write {
        let mut rights: BitFlags<AccessFs> =
            (AccessFs::from_read(abi) | AccessFs::from_write(abi)) & !AccessFs::Execute;
        if path
            .canonicalize()
            .as_deref()
            .is_ok_and(|path| !path.is_dir())
        {
            rights &= AccessFs::from_file(abi);
        }
        ruleset = add_path(ruleset, path, rights)?;
    }

    if abi >= ABI::V4 {
        if !policy.connect_tcp_unrestricted {
            for port in &policy.connect_tcp {
                ruleset = ruleset
                    .add_rule(NetPort::new(*port, AccessNet::ConnectTcp))
                    .map_err(apply_error)?;
            }
        }
        for port in &policy.bind_tcp {
            ruleset = ruleset
                .add_rule(NetPort::new(*port, AccessNet::BindTcp))
                .map_err(apply_error)?;
        }
    }

    let status = ruleset
        .no_new_privs(true)
        .restrict_self()
        .map_err(apply_error)?;
    let status = match status.ruleset {
        RulesetStatus::FullyEnforced => SandboxStatus::FullyEnforced,
        RulesetStatus::PartiallyEnforced => SandboxStatus::PartiallyEnforced,
        RulesetStatus::NotEnforced => SandboxStatus::NotEnforced,
    };
    Ok(status_for_abi(status, abi_number, policy))
}

/// Landlock restrictions on TCP need ABI 4; before that a policy asking for
/// them is only partially enforced, even though the kernel reports the
/// filesystem rules as fully enforced.
#[cfg(any(target_os = "linux", test))]
fn status_for_abi(status: SandboxStatus, abi: u8, policy: &Policy) -> SandboxStatus {
    let tcp_requested = !policy.connect_tcp_unrestricted || !policy.bind_tcp.is_empty();
    if status == SandboxStatus::FullyEnforced && abi < 4 && tcp_requested {
        SandboxStatus::PartiallyEnforced
    } else {
        status
    }
}

/// Applies the policy; Landlock is Linux-only.
#[cfg(not(target_os = "linux"))]
pub const fn apply(_policy: &Policy) -> Result<SandboxStatus, SandboxError> {
    Ok(SandboxStatus::NotEnforced)
}

/// Applies `policy` according to `mode`, logging one start-up line with the
/// mode, enforcement status and Landlock support.
///
/// [`SandboxMode::BestEffort`] logs a failure and returns
/// [`SandboxStatus::NotEnforced`]; [`SandboxMode::Require`] returns an error
/// unless the policy is [`SandboxStatus::FullyEnforced`].
pub fn enforce(mode: SandboxMode, policy: &Policy) -> Result<SandboxStatus, SandboxError> {
    let support = support();
    match mode {
        SandboxMode::Off => {
            log::info!("Sandbox (off): {} ({support})", SandboxStatus::NotEnforced);
            Ok(SandboxStatus::NotEnforced)
        }
        SandboxMode::BestEffort => match apply(policy) {
            Ok(status) => {
                log::info!("Sandbox (best-effort): {status} ({support})");
                Ok(status)
            }
            Err(error) => {
                log::warn!(
                    "Sandbox (best-effort): {}: {error} ({support})",
                    SandboxStatus::NotEnforced
                );
                Ok(SandboxStatus::NotEnforced)
            }
        },
        SandboxMode::Require => {
            let status = apply(policy)?;
            log::info!("Sandbox (require): {status} ({support})");
            if status != SandboxStatus::FullyEnforced {
                return Err(SandboxError::NotFullyEnforced(status));
            }
            Ok(status)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_parses_and_has_a_display_form() {
        assert_eq!("off".parse::<SandboxMode>().unwrap(), SandboxMode::Off);
        assert_eq!(
            "best-effort".parse::<SandboxMode>().unwrap(),
            SandboxMode::BestEffort
        );
        assert_eq!(
            " BESt_Effort ".parse::<SandboxMode>().unwrap(),
            SandboxMode::BestEffort
        );
        assert_eq!(
            "require".parse::<SandboxMode>().unwrap(),
            SandboxMode::Require
        );
        assert!(matches!(
            "bogus".parse::<SandboxMode>(),
            Err(SandboxError::UnknownMode(_))
        ));
        assert_eq!(SandboxMode::Off.to_string(), "off");
        assert_eq!(SandboxMode::BestEffort.to_string(), "best-effort");
        assert_eq!(SandboxMode::Require.to_string(), "require");
        assert_eq!(SandboxMode::default(), SandboxMode::BestEffort);
    }

    #[test]
    fn mode_deserializes_from_its_names() {
        let mode: SandboxMode = serde_json::from_str(r#""require""#).unwrap();
        assert_eq!(mode, SandboxMode::Require);
        assert!(serde_json::from_str::<SandboxMode>(r#""bogus""#).is_err());
        assert!(serde_json::from_str::<SandboxMode>(r#"42"#).is_err());
    }

    #[test]
    fn mode_override_wins_and_default_is_best_effort() {
        assert_eq!(mode_from(None, None), SandboxMode::BestEffort);
        assert_eq!(mode_from(Some("require"), None), SandboxMode::Require);
        assert_eq!(mode_from(Some("require"), Some("off")), SandboxMode::Off);
        assert_eq!(mode_from(Some("require"), Some("")), SandboxMode::Require);
        assert_eq!(mode_from(Some("bogus"), None), SandboxMode::BestEffort);
    }

    #[test]
    fn policy_helpers_skip_missing_canonicalise_and_deduplicate() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "x").unwrap();
        let missing = dir.path().join("missing");
        let mut policy = Policy::default();
        policy
            .add_read_only(&file)
            .add_read_only(&file)
            .add_read_only(&missing);
        assert_eq!(policy.read_only, vec![file.canonicalize().unwrap()]);
        policy.add_read_write(&missing);
        assert!(policy.read_write.is_empty());
    }

    #[test]
    fn system_policy_leaves_connect_tcp_unrestricted_false() {
        assert!(!Policy::system().connect_tcp_unrestricted);
        assert!(!Policy::default().connect_tcp_unrestricted);
    }

    #[test]
    fn system_policy_never_exposes_proc_environ() {
        let policy = Policy::system();
        assert!(!policy
            .read_only
            .iter()
            .any(|path| path.ends_with("environ")));
        assert!(!policy
            .read_only
            .iter()
            .any(|path| path.ends_with("cmdline")));
        assert!(!policy.read_only.contains(&PathBuf::from("/")));
        assert!(!policy.read_only.contains(&PathBuf::from("/proc")));
        assert!(!policy.read_only.contains(&PathBuf::from("/dev/null")));
        // `/dev/null` is writable; nothing else is.
        assert!(policy
            .read_write
            .iter()
            .all(|path| path == Path::new("/dev/null")));
        assert!(policy.connect_tcp.is_empty());
        assert!(policy.bind_tcp.is_empty());
    }

    #[test]
    fn tcp_policy_below_abi4_is_only_partially_enforced() {
        let restricted = Policy::default();
        let unrestricted = Policy {
            connect_tcp_unrestricted: true,
            ..Policy::default()
        };
        assert_eq!(
            status_for_abi(SandboxStatus::FullyEnforced, 3, &restricted),
            SandboxStatus::PartiallyEnforced
        );
        assert_eq!(
            status_for_abi(SandboxStatus::FullyEnforced, 4, &restricted),
            SandboxStatus::FullyEnforced
        );
        assert_eq!(
            status_for_abi(SandboxStatus::FullyEnforced, 3, &unrestricted),
            SandboxStatus::FullyEnforced
        );
        let mut with_bind = unrestricted.clone();
        with_bind.bind_tcp.insert(8080);
        assert_eq!(
            status_for_abi(SandboxStatus::FullyEnforced, 3, &with_bind),
            SandboxStatus::PartiallyEnforced
        );
    }

    #[test]
    fn sandbox_support_values() {
        let available = SandboxSupport::Available {
            effective_abi: 4,
            kernel_abi: None,
        };
        assert_eq!(available.abi(), 4);
        assert_eq!(available.to_string(), "Landlock: ABI 4");
        assert_eq!(
            SandboxSupport::Available {
                effective_abi: 10,
                kernel_abi: Some(11),
            }
            .to_string(),
            "Landlock: ABI 10 (kernel ABI 11)"
        );
        assert_eq!(SandboxSupport::NotEnabled.abi(), 0);
        assert_eq!(
            SandboxSupport::NotImplemented.to_string(),
            "Landlock: not available (not implemented)"
        );
        assert_eq!(
            SandboxSupport::Failed.to_string(),
            "Landlock: not available (probe failed)"
        );
        assert_eq!(SandboxStatus::FullyEnforced.to_string(), "fully enforced");
        assert_eq!(
            SandboxStatus::PartiallyEnforced.to_string(),
            "partially enforced"
        );
        assert_eq!(SandboxStatus::NotEnforced.to_string(), "not enforced");
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn status_and_apply_are_stubs_on_other_systems() {
        assert_eq!(support(), SandboxSupport::UnsupportedPlatform);
        assert_eq!(support(), status());
        assert_eq!(support().abi(), 0);
        assert_eq!(
            support().to_string(),
            "Landlock: not available (unsupported platform)"
        );
        assert_eq!(
            apply(&Policy::default()).expect("stub cannot fail"),
            SandboxStatus::NotEnforced
        );
        assert!(matches!(
            enforce(SandboxMode::Require, &Policy::default()),
            Err(SandboxError::NotFullyEnforced(SandboxStatus::NotEnforced))
        ));
    }
}
