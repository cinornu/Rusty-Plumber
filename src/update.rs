use crate::{ffi, paths};
use ring::signature;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf, Prefix},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

const CURRENT: &str = crate::app_version();
pub(crate) const MAX_SEMVER_BYTES: usize = 128;
const DEFAULT_CHANNEL: &str = "stable";
const DEFAULT_STABLE_MANIFEST_URL: &str =
    "https://github.com/cinornu/Rusty-Plumber/releases/latest/download/release-manifest.json";
const DEFAULT_BETA_MANIFEST_URL: &str =
    "https://github.com/cinornu/Rusty-Plumber/releases/download/beta/release-manifest.json";
const FORMAT: &str = "portable-zip";

pub fn default_channel() -> &'static str {
    match option_env!("RP_UPDATE_CHANNEL") {
        Some("beta") => "beta",
        _ => DEFAULT_CHANNEL,
    }
}
const MANIFEST_LIMIT: u64 = 128 * 1024;
const SIG_LIMIT: u64 = 512;
const PACKAGE_LIMIT: u64 = 256 * 1024 * 1024;
const EXPANDED_LIMIT: u64 = 1024 * 1024 * 1024;
const STAGED_LIMIT: u64 = 8 * MANIFEST_LIMIT + 1024;
const JOURNAL_LIMIT: u64 = 4 * 1024 * 1024;
const JOURNAL_PHASE_SLACK: u64 = 256;
const FAILED_VERSION_LIMIT: u64 = 4 * 1024;
const MAX_PACKAGE_FILES: usize = 8_192;
const LEGACY_DYNAMIC_QT_FILES: &[&str] = &[
    "Qt6Core.dll",
    "Qt6Gui.dll",
    "Qt6Widgets.dll",
    "Qt6OpenGL.dll",
    "Qt6OpenGLWidgets.dll",
    "platforms/qwindows.dll",
    "translations/qtbase_ko.qm",
];
const NOTES_LIMIT: usize = 16 * 1024;
const RELEASE_BODY_LIMIT: u64 = 64 * 1024;
const CHECK_INTERVAL_DAILY: i64 = 86_400;
const CHECK_INTERVAL_WEEKLY: i64 = 7 * 86_400;
const FUTURE_CLOCK_SKEW_SECS: i64 = 300;
const MAX_REDIRECTS: usize = 5;
const GITHUB_REPO: &str = "https://github.com/cinornu/Rusty-Plumber/";
const GITHUB_RELEASE_API: &str =
    "https://api.github.com/repos/cinornu/Rusty-Plumber/releases/tags/";
const GITHUB_ASSETS: &str = "https://github.com/cinornu/Rusty-Plumber/releases/download/";
const UNCONFIGURED: &str = "Release update channel is not configured in this development build.";
const UNSUPPORTED_INSTALL: &str =
    "Automatic install is unavailable for this deployment; download manually from GitHub Releases.";
const NO_PLATFORM_PACKAGE: &str = "A newer version is available, but no self-installable package is published for this platform. Download manually from GitHub Releases.";

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Staged,
    Error,
}

impl State {
    fn busy(self) -> bool {
        matches!(self, Self::Checking | Self::Downloading)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum StageOrigin {
    Manual,
    Auto,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn unix_timestamp(at: SystemTime) -> io::Result<i64> {
    at.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|t| i64::try_from(t.as_secs()).ok())
        .filter(|&now| now > 0)
        .ok_or_else(|| invalid("System clock cannot be trusted for updates"))
}

fn now_unix() -> io::Result<i64> {
    unix_timestamp(SystemTime::now())
}

fn decode_hex<const N: usize>(bytes: &[u8]) -> Option<[u8; N]> {
    if bytes.len() != 2 * N || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut output = [0; N];
    for (i, bytes) in bytes.chunks_exact(2).enumerate() {
        output[i] = u8::from_str_radix(std::str::from_utf8(bytes).ok()?, 16).ok()?;
    }
    Some(output)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_file(path: &Path) -> io::Result<String> {
    paths::check_entry(path)?;
    let mut f = File::open(path)?;
    if !f.metadata()?.is_file() {
        return Err(invalid("Expected regular file for hash"));
    }
    let mut hasher = Sha256::new();
    io::copy(&mut f, &mut hasher)?;
    Ok(hex(&hasher.finalize()))
}

#[derive(Eq, PartialEq)]
struct SemVer<'a> {
    core: [u64; 3],
    prerelease: Option<&'a str>,
}

impl Ord for SemVer<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.core.cmp(&other.core).then_with(|| {
            let (Some(left), Some(right)) = (self.prerelease, other.prerelease) else {
                return self.prerelease.is_none().cmp(&other.prerelease.is_none());
            };
            let mut left = left.split('.');
            let mut right = right.split('.');
            loop {
                match (left.next(), right.next()) {
                    (Some(a), Some(b)) => {
                        let numeric = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
                        let order = match (numeric(a), numeric(b)) {
                            (true, true) => a.len().cmp(&b.len()).then_with(|| a.cmp(b)),
                            (true, false) => std::cmp::Ordering::Less,
                            (false, true) => std::cmp::Ordering::Greater,
                            (false, false) => a.cmp(b),
                        };
                        if !order.is_eq() {
                            return order;
                        }
                    }
                    (a, b) => return a.is_some().cmp(&b.is_some()),
                }
            }
        })
    }
}

impl PartialOrd for SemVer<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_semver(value: &str) -> Option<SemVer<'_>> {
    if value.len() > MAX_SEMVER_BYTES {
        return None;
    }
    let valid_identifier =
        |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let numeric = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let (version, build) = value.split_once('+').unwrap_or((value, ""));
    if value.contains('+') && !build.split('.').all(valid_identifier) {
        return None;
    }
    let (version, prerelease) = match version.split_once('-') {
        Some((core, pre)) => {
            if !pre
                .split('.')
                .all(|s| valid_identifier(s) && !(numeric(s) && s.len() > 1 && s.starts_with('0')))
            {
                return None;
            }
            (core, Some(pre))
        }
        None => (version, None),
    };
    let mut parts = version.split('.');
    let mut core = [0; 3];
    for part in &mut core {
        let s = parts.next()?;
        if !numeric(s) || (s.len() > 1 && s.starts_with('0')) {
            return None;
        }
        *part = s.parse().ok()?;
    }
    parts
        .next()
        .is_none()
        .then_some(SemVer { core, prerelease })
}

fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

/// Strict RFC 3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ`) -> Unix epoch seconds.
fn parse_utc_timestamp(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return None;
    }
    let parse_range = |r: std::ops::Range<usize>| -> Option<i64> {
        let slice = &s[r];
        if !slice.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        slice.parse().ok()
    };
    let year = parse_range(0..4)?;
    let month = parse_range(5..7)?;
    let day = parse_range(8..10)?;
    let hour = parse_range(11..13)?;
    let minute = parse_range(14..16)?;
    let second = parse_range(17..19)?;
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
    {
        return None;
    }
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => return None,
    };
    if !(1..=max_day).contains(&day) {
        return None;
    }
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = month;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days.checked_mul(86_400)?
        .checked_add(hour * 3600 + minute * 60 + second)
}

fn valid_channel_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn valid_work_dir_name(name: &str) -> bool {
    name.starts_with(".update-")
        && name.len() > ".update-".len()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
        && safe_component(name)
}

fn https_host(url: &str) -> Option<&str> {
    if url.len() > 4096
        || !url.bytes().all(|b| (b'!'..=b'~').contains(&b))
        || url.contains(['\\', '#'])
    {
        return None;
    }
    let (host, path_and_query) = url.strip_prefix("https://")?.split_once('/')?;
    if host.len() > 253
        || !host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        || path_and_query.is_empty()
        || path_and_query.starts_with('/')
    {
        return None;
    }
    // Validate pathname and query separately so signed CDN query parameters (e.g. %2F, %3D) work.
    let pathname = path_and_query.split('?').next()?;
    if pathname.is_empty() || pathname.split('/').any(|c| matches!(c, "." | "..")) {
        return None;
    }
    let mut bytes = pathname.as_bytes().iter();
    while let Some(&byte) = bytes.next() {
        if byte == b'%' {
            let [decoded] = decode_hex::<1>(&[*bytes.next()?, *bytes.next()?])?;
            if decoded.is_ascii_control() || b"%/\\.?#".contains(&decoded) {
                return None;
            }
        }
    }
    Some(host)
}

#[derive(Clone)]
struct Channel {
    manifest_url: String,
    pubkey: [u8; 32],
    channel: String,
}

impl Channel {
    fn from_env(manifest: Option<&str>, key: Option<&str>, channel: Option<&str>) -> Option<Self> {
        let url = manifest?;
        https_host(url)?;
        if url.contains('?') || url.ends_with('/') || url.len() > 4092 {
            return None;
        }
        let chan = channel.unwrap_or(DEFAULT_CHANNEL);
        if !valid_channel_name(chan) {
            return None;
        }
        Some(Self {
            manifest_url: url.into(),
            pubkey: decode_hex(key?.as_bytes())?,
            channel: chan.into(),
        })
    }

    fn trusts_package(&self, url: &str) -> bool {
        https_host(url).is_some_and(|host| {
            url.starts_with(GITHUB_ASSETS)
                || (host.eq_ignore_ascii_case(https_host(&self.manifest_url).unwrap())
                    && (!host.eq_ignore_ascii_case("github.com") || url.starts_with(GITHUB_ASSETS)))
        })
    }

    /// Strict per-hop HTTPS redirect allowlist (M1).
    fn trusts_redirect(&self, url: &str) -> bool {
        let Some(host) = https_host(url) else {
            return false;
        };
        if url.starts_with(GITHUB_ASSETS)
            || url == self.manifest_url
            || url == format!("{}.sig", self.manifest_url)
        {
            return true;
        }
        if host.eq_ignore_ascii_case("objects.githubusercontent.com")
            || host.eq_ignore_ascii_case("release-assets.githubusercontent.com")
            || host.eq_ignore_ascii_case("raw.githubusercontent.com")
        {
            return true;
        }
        let manifest_host = https_host(&self.manifest_url).unwrap_or("");
        !manifest_host.eq_ignore_ascii_case("github.com")
            && host.eq_ignore_ascii_case(manifest_host)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    channel: String,
    version: String,
    published_at: String,
    expires_at: String,
    notes: String,
    packages: Vec<PackageEntry>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackageEntry {
    os: String,
    arch: String,
    format: String,
    filename: String,
    url: String,
    sha256: String,
    size: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SignedManifest {
    manifest: String,
    signature: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StagedRecord {
    signed: SignedManifest,
    origin: StageOrigin,
    files: Vec<String>,
}

/// Crash-recovery journal storing ONLY a validated relative `work_name` (never arbitrary absolute paths).
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateJournal {
    version: String,
    previous_version: String,
    work_name: String,
    phase: String, // "replacing" | "verifying" | "rollback_required" | "pending_boot"
    replaced_files: Vec<String>,
    replaced_file_hashes: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    replaced_new_file_hashes: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    boot_attempted: bool,
    added_file_hashes: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    removed_file_hashes: HashMap<String, String>,
}

/// Ownership marker stored inside `<app>/<work_name>/transaction.json` to bind a work dir to its journal.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkMarker {
    version: String,
    previous_version: String,
    work_name: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FailedVersion {
    version: String,
    reason: String,
}

#[derive(Clone)]
struct Release {
    signed: SignedManifest,
    package: Option<PackageEntry>,
    version: String,
    notes: String,
}

#[derive(Clone, Copy)]
struct Target<'a> {
    os: &'a str,
    arch: &'a str,
    format: &'a str,
}

const TARGET: Target<'static> = Target {
    os: std::env::consts::OS,
    arch: std::env::consts::ARCH,
    format: FORMAT,
};

fn signature_bytes(raw: &[u8]) -> io::Result<[u8; 64]> {
    raw.try_into()
        .ok()
        .or_else(|| {
            let value = std::str::from_utf8(raw).ok()?.trim_ascii();
            decode_hex(value.as_bytes())
        })
        .ok_or_else(|| invalid("Invalid detached update signature"))
}

fn validate_release(
    channel: &Channel,
    signed: SignedManifest,
    current: &str,
    target: Target<'_>,
    now: i64,
) -> io::Result<Option<Release>> {
    let bytes = signed.manifest.as_bytes();
    if bytes.len() as u64 > MANIFEST_LIMIT {
        return Err(invalid("Release manifest is too large"));
    }
    signature::UnparsedPublicKey::new(&signature::ED25519, &channel.pubkey)
        .verify(bytes, &signature_bytes(signed.signature.as_bytes())?)
        .map_err(|_| invalid("Release manifest signature verification failed"))?;
    let manifest: Manifest = serde_json::from_slice(bytes)?;
    if manifest.schema != 1
        || !valid_channel_name(&manifest.channel)
        || manifest.channel != channel.channel
        || manifest.notes.len() > NOTES_LIMIT
        || manifest.packages.is_empty()
    {
        return Err(invalid(
            "Invalid release manifest fields or channel mismatch",
        ));
    }
    let published = parse_utc_timestamp(&manifest.published_at)
        .ok_or_else(|| invalid("Invalid release manifest published_at timestamp"))?;
    let expires = parse_utc_timestamp(&manifest.expires_at)
        .ok_or_else(|| invalid("Invalid release manifest expires_at timestamp"))?;
    if expires <= published {
        return Err(invalid(
            "Release manifest expires_at must be after published_at",
        ));
    }
    if now <= 0 {
        return Err(invalid("System clock cannot be trusted for updates"));
    }
    if published > now.saturating_add(FUTURE_CLOCK_SKEW_SECS) {
        return Err(invalid(
            "Release manifest published_at is too far in the future",
        ));
    }
    if now >= expires {
        return Err(invalid("Release manifest has expired"));
    }
    let candidate =
        parse_semver(&manifest.version).ok_or_else(|| invalid("Invalid release version"))?;
    let current = parse_semver(current).ok_or_else(|| invalid("Invalid current version"))?;
    let mut matching = None;
    for package in manifest.packages {
        if [&package.os, &package.arch, &package.format]
            .into_iter()
            .any(|field| {
                field.is_empty()
                    || field.len() > 32
                    || !field
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
            || !safe_component(&package.filename)
            || !channel.trusts_package(&package.url)
            || decode_hex::<32>(package.sha256.as_bytes()).is_none()
            || !(1..=PACKAGE_LIMIT).contains(&package.size)
        {
            return Err(invalid("Invalid or untrusted release package"));
        }
        if package.os == target.os
            && package.arch == target.arch
            && package.format == target.format
            && matches!((target.os, target.arch), ("windows" | "linux", "x86_64"))
        {
            if matching.is_some() || !package.filename.to_ascii_lowercase().ends_with(".zip") {
                return Err(invalid("Invalid or ambiguous Portable ZIP package"));
            }
            matching = Some(package);
        }
    }
    if candidate < current {
        return Err(invalid("Release manifest advertises an older version"));
    }
    if candidate == current {
        return Ok(None);
    }
    // Even if no self-installable package exists for this OS/arch, still report the newer version
    // as Available for manual download instead of failing with an error (M3 / ⑩).
    Ok(Some(Release {
        signed,
        package: matching,
        version: manifest.version,
        notes: manifest
            .notes
            .chars()
            .filter(|&c| !c.is_control() || c == '\n')
            .collect(),
    }))
}

trait UpdateTransport: Send + Sync {
    fn fetch_bytes(
        &self,
        channel: &Channel,
        url: &str,
        max_bytes: u64,
        cancel: &AtomicBool,
    ) -> io::Result<Vec<u8>>;
    fn download_to_file(
        &self,
        channel: &Channel,
        url: &str,
        dest: &Path,
        max_bytes: u64,
        cancel: &AtomicBool,
    ) -> io::Result<u64>;
}

struct NoopTransport;

impl UpdateTransport for NoopTransport {
    fn fetch_bytes(&self, _: &Channel, _: &str, _: u64, _: &AtomicBool) -> io::Result<Vec<u8>> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Network disabled in self-test",
        ))
    }

    fn download_to_file(
        &self,
        _: &Channel,
        _: &str,
        _: &Path,
        _: u64,
        _: &AtomicBool,
    ) -> io::Result<u64> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Network disabled in self-test",
        ))
    }
}

fn parse_http_headers(raw: &[u8]) -> (Option<u16>, Option<String>) {
    let text = String::from_utf8_lossy(raw);
    let mut status = None;
    let mut location = None;
    for line in text.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.starts_with("HTTP/") {
            status = trimmed
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse::<u16>().ok());
            location = None;
        } else if let Some((k, v)) = trimmed.split_once(':')
            && k.trim().eq_ignore_ascii_case("location")
        {
            location = Some(v.trim().to_owned());
        }
    }
    (status, location)
}

struct CurlTransport;

impl CurlTransport {
    fn single_hop(
        url: &str,
        dest: &Path,
        max_bytes: u64,
        cancel: &AtomicBool,
        max_time: &str,
    ) -> io::Result<(u16, Option<String>, u64)> {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Update transfer cancelled",
            ));
        }
        #[cfg(windows)]
        let mut command = {
            use std::os::windows::process::CommandExt;
            let mut command = Command::new(system32()?.join("curl.exe"));
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
            command
        };
        #[cfg(not(windows))]
        let mut command = Command::new("curl");

        let header_tmp = tempfile::NamedTempFile::new()?;
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(dest)?;
        let mut child = command
            .args([
                "--disable",
                "--globoff",
                "--proto",
                "=https",
                "--tlsv1.2",
                "--silent",
                "--show-error",
                "--max-time",
                max_time,
                "--max-filesize",
            ])
            .arg(max_bytes.to_string())
            .arg("--dump-header")
            .arg(header_tmp.path())
            .args(["--output", "-", "--", url])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;

        let mut stdout = child.stdout.take().unwrap();
        let mut buf = [0u8; 16 * 1024];
        let mut total: u64 = 0;
        let copy_res: io::Result<u64> = loop {
            if cancel.load(Ordering::Relaxed) {
                break Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Update transfer cancelled",
                ));
            }
            match stdout.read(&mut buf) {
                Ok(0) => break Ok(total),
                Ok(n) => {
                    total = total.saturating_add(n as u64);
                    if total > max_bytes {
                        break Err(invalid("Update transfer exceeded its size limit"));
                    }
                    if let Err(e) = output.write_all(&buf[..n]) {
                        break Err(e);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => break Err(e),
            }
        };
        if copy_res.is_err() {
            let _ = child.kill();
        }
        let status = child.wait()?;
        let count = copy_res?;
        if !status.success() {
            return Err(io::Error::other(format!(
                "HTTPS update request failed ({status})"
            )));
        }
        output.sync_all()?;
        let headers = read_limited(header_tmp.path(), 64 * 1024)?;
        let (code, location) = parse_http_headers(&headers);
        let code = code.ok_or_else(|| io::Error::other("Missing HTTP status line"))?;
        Ok((code, location, count))
    }
}

impl UpdateTransport for CurlTransport {
    fn fetch_bytes(
        &self,
        channel: &Channel,
        url: &str,
        max_bytes: u64,
        cancel: &AtomicBool,
    ) -> io::Result<Vec<u8>> {
        let tmp = tempfile::NamedTempFile::new()?;
        self.download_to_file(channel, url, tmp.path(), max_bytes, cancel)?;
        read_limited(tmp.path(), max_bytes)
    }

    fn download_to_file(
        &self,
        channel: &Channel,
        url: &str,
        dest: &Path,
        max_bytes: u64,
        cancel: &AtomicBool,
    ) -> io::Result<u64> {
        let mut current_url = url.to_owned();
        // Display-only release notes must not delay update checks like a package transfer.
        let max_time = if url.starts_with(GITHUB_RELEASE_API) {
            "5"
        } else {
            "60"
        };
        for _ in 0..=MAX_REDIRECTS {
            if !channel.trusts_redirect(&current_url) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Blocked untrusted HTTPS redirect destination",
                ));
            }
            let (code, location, count) =
                Self::single_hop(&current_url, dest, max_bytes, cancel, max_time)?;
            match code {
                200 => return Ok(count),
                301 | 302 | 303 | 307 | 308 => {
                    let next = location
                        .ok_or_else(|| invalid("HTTPS redirect missing Location header"))?;
                    if !channel.trusts_redirect(&next) {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            "Blocked untrusted HTTPS redirect destination",
                        ));
                    }
                    current_url = next;
                }
                _ => {
                    return Err(io::Error::other(format!(
                        "HTTPS update request returned HTTP {code}"
                    )));
                }
            }
        }
        Err(io::Error::other("Too many HTTPS redirects during update"))
    }
}

fn read_limited(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    paths::check_entry(path)?;
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("Expected a regular update file"));
    }
    let mut data = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut data)?;
    if data.len() as u64 > max_bytes {
        return Err(invalid("Update file exceeded its size limit"));
    }
    Ok(data)
}

fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| invalid("Invalid metadata file path"))?;
    paths::ensure_directory(parent)?;
    paths::check_entry(path)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    atomic_write_bytes(path, &bytes)
}

fn serialize_journal_checked(journal: &UpdateJournal) -> io::Result<Vec<u8>> {
    validate_journal(journal)?;
    let bytes = serde_json::to_vec(journal)?;
    let max_bytes = if journal.phase == "rollback_required" {
        JOURNAL_LIMIT
    } else if journal.boot_attempted {
        JOURNAL_LIMIT - 64
    } else {
        JOURNAL_LIMIT - JOURNAL_PHASE_SLACK
    };
    if bytes.len() as u64 > max_bytes {
        return Err(invalid("Update journal exceeds size limit"));
    }
    Ok(bytes)
}

fn write_journal_atomic(path: &Path, journal: &UpdateJournal) -> io::Result<()> {
    let bytes = serialize_journal_checked(journal)?;
    atomic_write_bytes(path, &bytes)
}

fn write_last_error(dir: &Path, message: &str) {
    if paths::ensure_directory(dir).is_ok() {
        let path = dir.join("last-error.txt");
        if paths::check_entry(&path).is_ok()
            && let Ok(mut tmp) = tempfile::NamedTempFile::new_in(dir)
        {
            let truncated: String = message.chars().take(1024).collect();
            if tmp.write_all(truncated.as_bytes()).is_ok() && tmp.as_file().sync_all().is_ok() {
                let _ = tmp.persist(&path);
            }
        }
    }
}

fn read_failed_version(dir: &Path) -> io::Result<Option<FailedVersion>> {
    let bytes = match read_limited(&dir.join("failed-version.json"), FAILED_VERSION_LIMIT) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let record: FailedVersion = serde_json::from_slice(&bytes)?;
    if parse_semver(&record.version).is_none() {
        return Err(invalid("Invalid version in failed update record"));
    }
    Ok(Some(record))
}

fn check_failed_version(root: &Path, version: &str) -> io::Result<Option<FailedVersion>> {
    update_dir(root)
        .and_then(|dir| read_failed_version(&dir))
        .map(|record| record.filter(|r| r.version == version))
        .map_err(|e| {
            invalid(&format!(
                "Cannot read failed update record; automatic installation is disabled: {e}"
            ))
        })
}

fn write_failed_version(dir: &Path, version: &str, reason: &str) -> io::Result<()> {
    paths::check_directory(dir)?;
    let rec = FailedVersion {
        version: version.to_owned(),
        reason: reason.chars().take(512).collect(),
    };
    let bytes = serde_json::to_vec(&rec)?;
    if bytes.len() as u64 > FAILED_VERSION_LIMIT {
        return Err(invalid("Failed update record exceeds size limit"));
    }
    atomic_write_bytes(&dir.join("failed-version.json"), &bytes)
}

fn clear_failed_version_if_matches(dir: &Path, version: &str) {
    if matches!(read_failed_version(dir), Ok(Some(f)) if f.version == version) {
        let p = dir.join("failed-version.json");
        if paths::check_entry(&p).is_ok() {
            let _ = fs::remove_file(p);
        }
    }
}

struct AppUpdateLock(File);

impl Drop for AppUpdateLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn acquire_app_update_lock(app_dir: &Path) -> io::Result<AppUpdateLock> {
    acquire_app_lock(app_dir, ".update-lock")
}

fn acquire_app_lock(app_dir: &Path, name: &str) -> io::Result<AppUpdateLock> {
    paths::check_directory(app_dir)?;
    let lock_path = app_dir.join(name);
    paths::check_entry(&lock_path)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)?;
    file.try_lock()?;
    Ok(AppUpdateLock(file))
}

fn download_manifest(
    transport: &dyn UpdateTransport,
    channel: &Channel,
    cancel: &AtomicBool,
) -> io::Result<SignedManifest> {
    let raw = transport.fetch_bytes(channel, &channel.manifest_url, MANIFEST_LIMIT, cancel)?;
    let sig = transport.fetch_bytes(
        channel,
        &format!("{}.sig", channel.manifest_url),
        SIG_LIMIT,
        cancel,
    )?;
    if raw.len() as u64 > MANIFEST_LIMIT || sig.len() as u64 > SIG_LIMIT {
        return Err(invalid("Release metadata exceeded its size limit"));
    }
    Ok(SignedManifest {
        manifest: String::from_utf8(raw).map_err(|_| invalid("Release manifest is not UTF-8"))?,
        signature: hex(&signature_bytes(&sig)?),
    })
}

fn fetch_release_notes(
    transport: &dyn UpdateTransport,
    channel: &Channel,
    version: &str,
    cancel: &AtomicBool,
) -> Option<String> {
    if !channel.manifest_url.starts_with(GITHUB_REPO) {
        return None;
    }
    // Keep the API host scoped to this display-only request, not package validation or transport.
    let mut notes_channel = channel.clone();
    notes_channel.manifest_url = format!("{GITHUB_RELEASE_API}v{version}");
    let json = transport
        .fetch_bytes(
            &notes_channel,
            &notes_channel.manifest_url,
            RELEASE_BODY_LIMIT,
            cancel,
        )
        .ok()?;
    if json.len() as u64 > RELEASE_BODY_LIMIT {
        return None;
    }
    #[derive(Deserialize)]
    struct ReleaseBody {
        body: String,
    }
    let ReleaseBody { body } = serde_json::from_slice(&json).ok()?;
    let mut notes: String = body
        .replace("\r\n", "\n")
        .chars()
        .filter(|&c| {
            (!c.is_control() || c == '\n')
                && !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}')
        })
        .collect();
    let mut offset = 0;
    for line in notes.split_inclusive('\n') {
        if line
            .trim()
            .eq_ignore_ascii_case("### GPLv3 Corresponding Source")
        {
            let mut summary = notes[..offset].trim_end();
            let last_line = summary.rfind('\n').map_or(0, |i| i + 1);
            if matches!(summary[last_line..].trim(), "---" | "***" | "___") {
                summary = summary[..last_line].trim_end();
            }
            notes.truncate(summary.len());
            break;
        }
        offset += line.len();
    }
    notes.truncate(notes.floor_char_boundary(NOTES_LIMIT));
    (!notes.trim().is_empty()).then_some(notes)
}

fn update_dir(root: &Path) -> io::Result<PathBuf> {
    let dir = paths::data_dir(&paths::normalize_root(root)?).join("update");
    paths::check_directory(&dir)?;
    Ok(dir)
}

fn stage_release_committed(
    root: &Path,
    channel: &Channel,
    release: &Release,
    origin: StageOrigin,
    transport: &dyn UpdateTransport,
    state: &Arc<Mutex<UpdateState>>,
    my_job_id: u64,
    cancel: &AtomicBool,
) -> io::Result<Option<Vec<String>>> {
    let Some(package) = release.package.as_ref() else {
        return Err(invalid(NO_PLATFORM_PACKAGE));
    };
    if journal_exists(root) {
        return Err(invalid(
            "Pending update journal requires recovery before downloading updates",
        ));
    }
    let parent = update_dir(root)?;
    paths::ensure_directory(&parent)?;
    let temp = tempfile::tempdir_in(&parent)?;
    let zip = temp.path().join("package.zip");
    if transport.download_to_file(channel, &package.url, &zip, package.size, cancel)?
        != package.size
    {
        return Err(invalid("Update download size does not match its manifest"));
    }
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let files = verify_zip(&zip, package)?;
    let record = StagedRecord {
        signed: release.signed.clone(),
        origin,
        files: files.clone(),
    };
    let record_bytes = serde_json::to_vec(&record)?;
    if record_bytes.len() as u64 > STAGED_LIMIT {
        return Err(invalid("Staged update metadata exceeds size limit"));
    }
    let mut metadata = File::create_new(temp.path().join("staged.json"))?;
    metadata.write_all(&record_bytes)?;
    metadata.sync_all()?;
    drop(metadata);

    // Hold UpdateState mutex across the job_id check and atomic rename so a cancelled older
    // worker can NEVER delete or overwrite a newer job's staged directory (⑦).
    let mut guard = state.lock().unwrap();
    if guard.job_id != my_job_id
        || cancel.load(Ordering::Relaxed)
        || (origin == StageOrigin::Auto && guard.settings_readonly)
    {
        return Ok(None);
    }
    if guard.recovery_blocked || journal_exists(root) {
        guard.recovery_blocked = true;
        guard.active_origin = None;
        guard.phase = State::Error;
        guard.detail = "Pending update journal requires recovery before staging updates.".into();
        return Ok(None);
    }
    let staged = parent.join("staged");
    if staged.symlink_metadata().is_ok() {
        if now_unix()
            .and_then(|now| read_staged(root, channel, now, true))
            .is_err()
        {
            paths::check_directory(&staged)?;
            fs::remove_dir_all(&staged)?;
        } else {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "An update is already staged",
            ));
        }
    }
    fs::rename(temp.path(), &staged)?;
    guard.active_origin = None;
    guard.phase = State::Staged;
    guard.staged_origin = Some(origin);
    guard.staged_files = files.clone();
    Ok(Some(files))
}

fn read_staged(
    root: &Path,
    channel: &Channel,
    now: i64,
    verify_archive: bool,
) -> io::Result<Option<(Release, StageOrigin, Vec<String>)>> {
    let staged = update_dir(root)?.join("staged");
    paths::check_directory(&staged)?;
    let bytes = match read_limited(&staged.join("staged.json"), STAGED_LIMIT) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound && !staged.exists() => return Ok(None),
        Err(e) => return Err(e),
    };
    let record: StagedRecord = serde_json::from_slice(&bytes)?;
    if record.files.is_empty() || record.files.len() > MAX_PACKAGE_FILES {
        return Err(invalid("Staged update file list is invalid"));
    }
    for rel in &record.files {
        validate_relative_file_path(rel)?;
    }
    let release = validate_release(channel, record.signed, CURRENT, TARGET, now)?
        .ok_or_else(|| invalid("Staged release is not newer"))?;
    let package = release
        .package
        .as_ref()
        .ok_or_else(|| invalid(NO_PLATFORM_PACKAGE))?;
    let zip = staged.join("package.zip");
    paths::check_entry(&zip)?;
    let meta = fs::metadata(&zip)?;
    if !meta.is_file() || meta.len() != package.size {
        return Err(invalid("Staged update archive size changed or is missing"));
    }
    if verify_archive {
        // ⑩: On startup, verify full SHA-256 and ZIP structure so corrupt ZIPs are quarantined immediately.
        let actual_files = verify_zip(&zip, package)?;
        if actual_files != record.files {
            return Err(invalid("Staged ZIP entries do not match staged metadata"));
        }
    }
    Ok(Some((release, record.origin, record.files)))
}

fn validate_relative_file_path(rel: &str) -> io::Result<()> {
    if rel.is_empty() || rel.starts_with('/') || rel.ends_with('/') || rel.contains('\\') {
        return Err(zip_error());
    }
    for part in rel.split('/') {
        if !safe_component(part) || protected(part) {
            return Err(zip_error());
        }
    }
    Ok(())
}

fn verify_zip(path: &Path, package: &PackageEntry) -> io::Result<Vec<String>> {
    paths::check_entry(path)?;
    let mut file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != package.size || metadata.len() > PACKAGE_LIMIT {
        return Err(invalid("Update package size does not match its manifest"));
    }
    let mut digest = Sha256::new();
    let size = io::copy(&mut (&mut file).take(package.size + 1), &mut digest)?;
    if size != package.size
        || decode_hex::<32>(package.sha256.as_bytes()) != Some(digest.finalize().into())
    {
        return Err(invalid("Update package SHA-256 verification failed"));
    }
    validate_zip(&mut file, size, &package.os)
}

fn safe_component(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !name.is_empty()
        && name.len() <= 255
        && !name.ends_with(['.', ' '])
        && name.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|', '~'])
        && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_digit())
        })
}

fn protected(name: &str) -> bool {
    name.eq_ignore_ascii_case("userdata") || name.to_ascii_lowercase().starts_with(".update-")
}

fn zip_error() -> io::Error {
    invalid("Unsafe or malformed Portable ZIP")
}

fn zi16(bytes: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(bytes[i..i + 2].try_into().unwrap())
}

fn zi32(bytes: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap())
}

fn zip_read(file: &mut File, offset: u64, bytes: &mut [u8], limit: u64) -> io::Result<()> {
    if offset > limit || bytes.len() as u64 > limit - offset {
        return Err(zip_error());
    }
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(bytes)
}

fn zip_extra(mut extra: &[u8]) -> io::Result<()> {
    while !extra.is_empty() {
        if extra.len() < 4 {
            return Err(zip_error());
        }
        if !matches!(zi16(extra, 0), 0x000a | 0x5455) {
            return Err(zip_error());
        }
        extra = extra
            .get(4 + usize::from(zi16(extra, 2))..)
            .ok_or_else(zip_error)?;
    }
    Ok(())
}

fn zip_local(
    file: &mut File,
    offset: u64,
    central: &[u8; 46],
    name: &[u8],
    limit: u64,
) -> io::Result<u64> {
    let mut header = [0; 30];
    zip_read(file, offset, &mut header, limit)?;
    let extra_len = usize::from(zi16(&header, 28));
    if zi32(&header, 0) != 0x04034b50
        || header[6..10] != central[8..12]
        || header[14..26] != central[16..28]
        || usize::from(zi16(&header, 26)) != name.len()
    {
        return Err(zip_error());
    }
    let mut variable = vec![0; name.len() + extra_len];
    zip_read(file, offset + 30, &mut variable, limit)?;
    if &variable[..name.len()] != name {
        return Err(zip_error());
    }
    zip_extra(&variable[name.len()..])?;
    let end = offset
        .checked_add(30)
        .and_then(|v| v.checked_add(variable.len() as u64))
        .and_then(|v| v.checked_add(u64::from(zi32(central, 20))))
        .ok_or_else(zip_error)?;
    if end > limit {
        return Err(zip_error());
    }
    Ok(end)
}

fn validate_zip(file: &mut File, size: u64, os: &str) -> io::Result<Vec<String>> {
    if size < 22 || size > u64::from(u32::MAX) {
        return Err(zip_error());
    }
    let tail_size = size.min(65_557) as usize;
    let tail_start = size - tail_size as u64;
    let mut tail = vec![0; tail_size];
    zip_read(file, tail_start, &mut tail, size)?;
    let index = (0..=tail_size - 22)
        .rev()
        .find(|&i| {
            zi32(&tail, i) == 0x06054b50 && i + 22 + usize::from(zi16(&tail, i + 20)) == tail_size
        })
        .ok_or_else(zip_error)?;
    let eocd = &tail[index..];
    let count = zi16(eocd, 10);
    let start = u64::from(zi32(eocd, 16));
    let limit = tail_start + index as u64;
    if zi32(eocd, 4) != 0
        || count == 0
        || count == u16::MAX
        || zi16(eocd, 8) != count
        || start + u64::from(zi32(eocd, 12)) != limit
    {
        return Err(zip_error());
    }
    let mut pos = start;
    let mut expanded = 0;
    let mut entry_paths = HashMap::new();
    let mut extents = Vec::with_capacity(usize::from(count));
    let mut executable = false;
    let exe = if os == "windows" {
        "rusty-plumber.exe"
    } else {
        "rusty-plumber"
    };
    for _ in 0..count {
        let mut header = [0; 46];
        zip_read(file, pos, &mut header, limit)?;
        let flags = zi16(&header, 8);
        let method = zi16(&header, 10);
        let compressed = zi32(&header, 20);
        let uncompressed = zi32(&header, 24);
        let attrs = zi32(&header, 38);
        let kind = (attrs >> 16) & 0o170000;
        if zi32(&header, 0) != 0x02014b50
            || zi16(&header, 34) != 0
            || flags & !0x080e != 0
            || !matches!(method, 0 | 8)
            || (method == 0 && compressed != uncompressed)
            || attrs & 0x400 != 0
            || !matches!(kind, 0 | 0o100000 | 0o040000)
        {
            return Err(zip_error());
        }
        let name_len = usize::from(zi16(&header, 28));
        let extra_len = usize::from(zi16(&header, 30));
        if name_len == 0 || name_len > 1024 {
            return Err(zip_error());
        }
        let mut variable = vec![0; name_len + extra_len];
        zip_read(file, pos + 46, &mut variable, limit)?;
        pos += 46 + variable.len() as u64 + u64::from(zi16(&header, 32));
        zip_extra(&variable[name_len..])?;
        let raw_name = &variable[..name_len];
        let name = std::str::from_utf8(raw_name).map_err(|_| zip_error())?;
        let dir = name.ends_with('/');
        if (dir && (uncompressed != 0 || kind == 0o100000))
            || (!dir && (kind == 0o040000 || attrs & 0x10 != 0))
        {
            return Err(zip_error());
        }
        let path = name.strip_suffix('/').unwrap_or(name);
        for (end, part) in path.split('/').scan(0, |end, part| {
            *end += part.len() + 1;
            Some((*end - 1, part))
        }) {
            if !safe_component(part) || protected(part) {
                return Err(zip_error());
            }
            let prefix = &path[..end];
            let explicit = end == path.len();
            let directory = dir || !explicit;
            let entry = entry_paths
                .entry(prefix.to_ascii_lowercase())
                .or_insert_with(|| (prefix.to_owned(), directory, false));
            if entry.0 != prefix || entry.1 != directory || (explicit && entry.2) {
                return Err(zip_error());
            }
            entry.2 |= explicit;
            if entry_paths.len() > 65_535 {
                return Err(zip_error());
            }
        }
        executable |= !dir && uncompressed > 0 && name == exe;
        expanded += u64::from(uncompressed);
        if expanded > EXPANDED_LIMIT {
            return Err(zip_error());
        }
        let local = u64::from(zi32(&header, 42));
        extents.push((local, zip_local(file, local, &header, raw_name, start)?));
    }
    extents.sort_unstable();
    let mut end = 0;
    for (a, b) in extents {
        if a != end {
            return Err(zip_error());
        }
        end = b;
    }
    if !executable || pos != limit || end != start {
        return Err(zip_error());
    }
    let mut files: Vec<String> = entry_paths
        .into_values()
        .filter(|(_, is_dir, _)| !*is_dir)
        .map(|(p, _, _)| p)
        .collect();
    if files.len() > MAX_PACKAGE_FILES {
        return Err(zip_error());
    }
    files.sort();
    Ok(files)
}

fn windows_prefix_eq(a: Prefix<'_>, b: Prefix<'_>) -> bool {
    use Prefix::*;
    match (a, b) {
        (Disk(a) | VerbatimDisk(a), Disk(b) | VerbatimDisk(b)) => a.eq_ignore_ascii_case(&b),
        (
            UNC(a_server, a_share) | VerbatimUNC(a_server, a_share),
            UNC(b_server, b_share) | VerbatimUNC(b_server, b_share),
        ) => a_server.eq_ignore_ascii_case(b_server) && a_share.eq_ignore_ascii_case(b_share),
        (Verbatim(a), Verbatim(b)) | (DeviceNS(a), DeviceNS(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

fn component_eq(
    a: std::path::Component<'_>,
    b: std::path::Component<'_>,
    ignore_ascii_case: bool,
) -> bool {
    if !ignore_ascii_case {
        return a == b;
    }
    use std::path::Component;
    match (a, b) {
        (Component::Prefix(pa), Component::Prefix(pb)) => windows_prefix_eq(pa.kind(), pb.kind()),
        (Component::RootDir, Component::RootDir)
        | (Component::CurDir, Component::CurDir)
        | (Component::ParentDir, Component::ParentDir) => true,
        (Component::Normal(na), Component::Normal(nb)) => na
            .to_string_lossy()
            .trim_end_matches(['.', ' '])
            .eq_ignore_ascii_case(nb.to_string_lossy().trim_end_matches(['.', ' '])),
        _ => false,
    }
}

fn strip_prefix_components(path: &Path, base: &Path, ignore_ascii_case: bool) -> Option<PathBuf> {
    let mut path_iter = path.components();
    for base_comp in base.components() {
        let path_comp = path_iter.next()?;
        if !component_eq(path_comp, base_comp, ignore_ascii_case) {
            return None;
        }
    }
    Some(path_iter.collect())
}

#[cfg(any(windows, test))]
fn path_components_eq(a: &Path, b: &Path) -> bool {
    strip_prefix_components(a, b, cfg!(windows)).is_some_and(|rest| rest.as_os_str().is_empty())
}

#[cfg(any(windows, test))]
fn is_standard_portable_userdata(app_canon: &Path, root: &Path) -> io::Result<bool> {
    let norm = paths::normalize_root(root)?;
    let Some(parent) = norm.parent() else {
        return Ok(false);
    };
    let Some(name) = norm.file_name() else {
        return Ok(false);
    };
    let name_matches = if cfg!(windows) {
        name.to_string_lossy().eq_ignore_ascii_case("userdata")
    } else {
        name == "userdata"
    };
    if !name_matches {
        return Ok(false);
    }
    let Ok(parent_canon) = fs::canonicalize(parent) else {
        return Ok(false);
    };
    Ok(path_components_eq(&parent_canon, app_canon))
}

fn canonicalize_with_tail(path: &Path) -> io::Result<PathBuf> {
    use std::path::Component;

    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }

    let mut ancestor = path;
    let mut tail = Vec::new();
    loop {
        let candidate = if ancestor.as_os_str().is_empty() {
            Path::new(".")
        } else {
            ancestor
        };
        match fs::canonicalize(candidate) {
            Ok(mut resolved) => {
                for part in tail.into_iter().rev() {
                    match part {
                        Component::Normal(name) => resolved.push(name),
                        Component::ParentDir => {
                            resolved.pop();
                        }
                        _ => {}
                    }
                }
                return Ok(resolved);
            }
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => return Err(e),
            Err(_) => {}
        }
        let Some(parent) = ancestor.parent() else {
            return std::path::absolute(path);
        };
        tail.extend(ancestor.components().next_back());
        ancestor = parent;
    }
}

fn check_no_log_dir_collision(app_dir: &Path, log_dir: &str, files: &[String]) -> io::Result<()> {
    let trimmed = log_dir.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let log_path = canonicalize_with_tail(Path::new(trimmed))?;
    let app_canon = fs::canonicalize(app_dir)?;
    // Component-based prefix check (UTF-8 safe and case-insensitive on Windows — M1).
    let Some(rel_log) = strip_prefix_components(&log_path, &app_canon, cfg!(windows)) else {
        return Ok(());
    };
    for f in files {
        let f_path = Path::new(f);
        if rel_log.as_os_str().is_empty()
            || strip_prefix_components(f_path, &rel_log, cfg!(windows)).is_some()
            || strip_prefix_components(&rel_log, f_path, cfg!(windows)).is_some()
        {
            return Err(invalid(
                "Update file collides with user-configured log folder",
            ));
        }
    }
    Ok(())
}

fn resolve_app_dir_for_journal(root: &Path) -> io::Result<PathBuf> {
    #[cfg(windows)]
    {
        check_install_target(root)
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        let exe = std::env::current_exe()?;
        let app = exe
            .parent()
            .ok_or_else(|| invalid("Missing application directory"))?;
        paths::check_directory(app)?;
        fs::canonicalize(app)
    }
}

fn detect_can_self_install(root: &Path) -> bool {
    #[cfg(windows)]
    {
        check_install_target(root).is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        false
    }
}

fn check_existing_directory(dir: &Path) -> io::Result<()> {
    paths::check_directory(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(invalid("Expected existing non-symlink directory"));
    }
    Ok(())
}

fn check_ancestors_under(base: &Path, rel: &str) -> io::Result<()> {
    validate_relative_file_path(rel)?;
    let mut cur = base.to_path_buf();
    let parts: Vec<&str> = rel.split('/').collect();
    for part in &parts[..parts.len().saturating_sub(1)] {
        cur.push(part);
        paths::check_entry(&cur)?;
        match fs::symlink_metadata(&cur) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(invalid("Expected directory in update ancestor path")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn is_allowlisted_legacy_qt_removal(rel: &str) -> bool {
    rel == "qt.conf" || LEGACY_DYNAMIC_QT_FILES.contains(&rel)
}

fn is_deployed_qt_conf(path: &Path) -> io::Result<bool> {
    paths::check_entry(path)?;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > 64 {
        return Ok(false);
    }
    let bytes = read_limited(path, 64)?;
    Ok(matches!(
        bytes.as_slice(),
        b"[Paths]\nPrefix=."
            | b"[Paths]\nPrefix=.\n"
            | b"[Paths]\r\nPrefix=."
            | b"[Paths]\r\nPrefix=.\r\n"
    ))
}

fn collect_legacy_dynamic_qt_removals(
    app: &Path,
    expected_sorted: &[String],
) -> io::Result<HashMap<String, String>> {
    // Only clean legacy dynamic-Qt runtime files when installing a static-Qt package
    // (incoming package ships neither Qt6Core.dll nor platforms/qwindows.dll).
    let incoming_dynamic_qt = expected_sorted.iter().any(|p| {
        p.eq_ignore_ascii_case("Qt6Core.dll") || p.eq_ignore_ascii_case("platforms/qwindows.dll")
    });
    if incoming_dynamic_qt {
        return Ok(HashMap::new());
    }
    let expected_lower: HashSet<String> = expected_sorted
        .iter()
        .map(|p| p.to_ascii_lowercase())
        .collect();
    let mut removed = HashMap::new();
    for &rel in LEGACY_DYNAMIC_QT_FILES {
        if expected_lower.contains(&rel.to_ascii_lowercase()) {
            continue;
        }
        check_ancestors_under(app, rel)?;
        let old = app.join(rel);
        match old.symlink_metadata() {
            Ok(meta) => {
                paths::check_entry(&old)?;
                if meta.is_file() {
                    removed.insert(rel.to_owned(), sha256_file(&old)?);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    if !expected_lower.contains("qt.conf") {
        let old = app.join("qt.conf");
        match old.symlink_metadata() {
            Ok(meta) => {
                paths::check_entry(&old)?;
                if meta.is_file() && is_deployed_qt_conf(&old)? {
                    removed.insert("qt.conf".to_owned(), sha256_file(&old)?);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(removed)
}

fn validate_journal(journal: &UpdateJournal) -> io::Result<()> {
    if !valid_work_dir_name(&journal.work_name) {
        return Err(invalid("Invalid update journal work directory name"));
    }
    if parse_semver(&journal.version).is_none() || parse_semver(&journal.previous_version).is_none()
    {
        return Err(invalid("Invalid version in update journal"));
    }
    if !matches!(
        journal.phase.as_str(),
        "replacing" | "verifying" | "rollback_required" | "pending_boot"
    ) {
        return Err(invalid("Invalid phase in update journal"));
    }
    let total_files = journal
        .replaced_files
        .len()
        .saturating_add(journal.added_file_hashes.len())
        .saturating_add(journal.removed_file_hashes.len());
    if total_files == 0 || total_files > MAX_PACKAGE_FILES {
        return Err(invalid("Invalid file entry count in update journal"));
    }
    let mut seen = HashSet::with_capacity(journal.replaced_files.len());
    for rel in &journal.replaced_files {
        validate_relative_file_path(rel)?;
        if !seen.insert(rel.to_ascii_lowercase()) {
            return Err(invalid("Duplicate file entry in update journal"));
        }
    }
    if journal.replaced_file_hashes.len() != journal.replaced_files.len() {
        return Err(invalid(
            "Missing or mismatched original SHA-256 hashes for replaced files in update journal",
        ));
    }
    let mut hash_seen = HashSet::with_capacity(journal.replaced_file_hashes.len());
    for (rel, hash) in &journal.replaced_file_hashes {
        validate_relative_file_path(rel)?;
        if decode_hex::<32>(hash.as_bytes()).is_none() {
            return Err(invalid("Invalid original SHA-256 hash in update journal"));
        }
        if !hash_seen.insert(rel.to_ascii_lowercase()) || !seen.contains(&rel.to_ascii_lowercase())
        {
            return Err(invalid(
                "Orphan or duplicate original SHA-256 entry in update journal",
            ));
        }
    }
    for rel in &journal.replaced_files {
        if !journal.replaced_file_hashes.contains_key(rel) {
            return Err(invalid(
                "Missing original SHA-256 hash for replaced file in update journal",
            ));
        }
    }
    if !journal.replaced_new_file_hashes.is_empty()
        && (journal.replaced_new_file_hashes.len() != journal.replaced_files.len()
            || journal.replaced_new_file_hashes.iter().any(|(rel, hash)| {
                !journal.replaced_file_hashes.contains_key(rel)
                    || decode_hex::<32>(hash.as_bytes()).is_none()
            }))
    {
        return Err(invalid(
            "Missing or invalid new SHA-256 hashes for replaced files",
        ));
    }
    for (rel, hash) in &journal.added_file_hashes {
        validate_relative_file_path(rel)?;
        if decode_hex::<32>(hash.as_bytes()).is_none() {
            return Err(invalid("Invalid SHA-256 hash in update journal"));
        }
        if !seen.insert(rel.to_ascii_lowercase()) {
            return Err(invalid("Conflicting file entry in update journal"));
        }
    }
    for (rel, hash) in &journal.removed_file_hashes {
        validate_relative_file_path(rel)?;
        if !is_allowlisted_legacy_qt_removal(rel) {
            return Err(invalid("Disallowed removed file entry in update journal"));
        }
        if decode_hex::<32>(hash.as_bytes()).is_none() {
            return Err(invalid("Invalid removed SHA-256 hash in update journal"));
        }
        if !seen.insert(rel.to_ascii_lowercase()) {
            return Err(invalid("Conflicting file entry in update journal"));
        }
    }
    Ok(())
}

/// Validate a journal and verify `work`, `transaction.json` ownership marker, and `backup` exist under `app_dir` (①, H1).
fn resolve_journal_work_paths(
    app_dir: &Path,
    journal: &UpdateJournal,
) -> io::Result<(PathBuf, PathBuf, PathBuf)> {
    validate_journal(journal)?;
    check_existing_directory(app_dir)?;
    let app = fs::canonicalize(app_dir)?;
    let work = app.join(&journal.work_name);
    check_existing_directory(&work)?;
    if work.parent() != Some(app.as_path()) {
        return Err(invalid(
            "Update work directory escaped application directory",
        ));
    }
    let marker_bytes = read_limited(&work.join("transaction.json"), 4096)?;
    let marker: WorkMarker = serde_json::from_slice(&marker_bytes)?;
    if marker.work_name != journal.work_name
        || marker.version != journal.version
        || marker.previous_version != journal.previous_version
    {
        return Err(invalid("Update work directory ownership marker mismatch"));
    }
    let backup = work.join("backup");
    check_existing_directory(&backup)?;
    if backup.parent() != Some(work.as_path()) {
        return Err(invalid("Update backup directory escaped work directory"));
    }
    Ok((app, work, backup))
}

#[derive(Debug, PartialEq, Eq)]
enum JournalStartup {
    None,
    PendingBoot,
    Recovered(String),
    Blocked(String),
}

fn journal_exists(root: &Path) -> bool {
    match update_dir(root) {
        Ok(dir) => match dir.join("journal.json").symlink_metadata() {
            Ok(_) => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(_) => true,
        },
        Err(_) => true,
    }
}

/// Inspect journal at startup: acquire `.update-lock` BEFORE deciding whether to recover or hold
/// `pending_boot`, and never record `failed-version.json` on lock contention (High 1, ②, M1, M2).
fn inspect_journal_on_startup(
    root: &Path,
    app_dir_override: Option<&Path>,
    current_version: &str,
) -> JournalStartup {
    inspect_journal_on_startup_with_policy(root, app_dir_override, current_version, !cfg!(windows))
}

fn inspect_journal_on_startup_with_policy(
    root: &Path,
    app_dir_override: Option<&Path>,
    current_version: &str,
    allow_in_process_recovery: bool,
) -> JournalStartup {
    let dir = match update_dir(root) {
        Ok(d) => d,
        Err(e) => {
            return JournalStartup::Blocked(format!("Update metadata directory check failed: {e}"));
        }
    };
    let journal_path = dir.join("journal.json");
    match journal_path.symlink_metadata() {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return JournalStartup::None,
        Err(e) => {
            return JournalStartup::Blocked(format!("Could not inspect update journal: {e}"));
        }
    }
    let app_dir = match app_dir_override {
        Some(p) => p.to_path_buf(),
        None => match resolve_app_dir_for_journal(root) {
            Ok(p) => p,
            Err(e) => {
                let msg =
                    format!("Could not resolve application directory for update recovery: {e}");
                write_last_error(&dir, &msg);
                return JournalStartup::Blocked(msg);
            }
        },
    };
    // Acquire lock BEFORE reading journal or deciding recovery; on contention, block without
    // writing failed-version.json or clobbering last-error.txt (High 1).
    let _lock = match acquire_app_update_lock(&app_dir) {
        Ok(lock) => lock,
        Err(e) => {
            return JournalStartup::Blocked(format!(
                "Another update operation is in progress ({e}); updates are paused until it finishes."
            ));
        }
    };
    let dir = match update_dir(root) {
        Ok(d) => d,
        Err(e) => {
            return JournalStartup::Blocked(format!("Update metadata directory check failed: {e}"));
        }
    };
    let journal_path = dir.join("journal.json");
    let bytes = match read_limited(&journal_path, JOURNAL_LIMIT) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return JournalStartup::None,
        Err(e) => {
            let msg = format!("Could not read update journal: {e}");
            write_last_error(&dir, &msg);
            return JournalStartup::Blocked(msg);
        }
    };
    let journal: UpdateJournal = match serde_json::from_slice(&bytes) {
        Ok(j) => j,
        Err(e) => {
            let msg = format!("Corrupt update journal: {e}");
            write_last_error(&dir, &msg);
            return JournalStartup::Blocked(msg);
        }
    };
    if let Err(e) = validate_journal(&journal) {
        let msg = format!("Invalid update journal: {e} (journal preserved for manual inspection)");
        write_last_error(&dir, &msg);
        return JournalStartup::Blocked(msg);
    }
    // Re-evaluate pending_boot vs recovery strictly INSIDE the lock so a concurrent helper
    // completing `verifying` -> `pending_boot` is never rolled back (High 1).
    // A corrupt `failed-version.json` must not block confirmation of an already-installed version (O3-M1).
    if journal.phase == "pending_boot"
        && journal.version == current_version
        && !matches!(read_failed_version(&dir), Ok(Some(r)) if r.version == current_version)
    {
        return JournalStartup::PendingBoot;
    }
    if !allow_in_process_recovery {
        let msg = format!(
            "Interrupted update to v{} requires external recovery before updates can resume.",
            journal.version
        );
        write_last_error(&dir, &msg);
        return JournalStartup::Blocked(msg);
    }
    let recovered_msg = format!(
        "Recovered previous version after interrupted or failed update to v{}. Auto-reinstall of v{} is blocked.",
        journal.version, journal.version
    );
    match recover_from_journal_locked(&app_dir, &dir, &journal, &recovered_msg) {
        Ok(()) => {
            write_last_error(&dir, &recovered_msg);
            JournalStartup::Recovered(recovered_msg)
        }
        Err(e) => {
            let msg = format!(
                "Update recovery for v{} was incomplete: {e} (journal preserved for manual recovery)",
                journal.version
            );
            let _ = write_failed_version(&dir, &journal.version, &msg);
            write_last_error(&dir, &msg);
            JournalStartup::Blocked(msg)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum BootConfirmation {
    NotPending,
    Confirmed { cleanup_warning: Option<String> },
}

fn confirm_journal_boot(
    root: &Path,
    app_dir_override: Option<&Path>,
    current_version: &str,
) -> io::Result<BootConfirmation> {
    let dir = update_dir(root)?;
    let journal_path = dir.join("journal.json");
    match journal_path.symlink_metadata() {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BootConfirmation::NotPending),
        Err(e) => return Err(e),
    }
    let app_dir = match app_dir_override {
        Some(p) => p.to_path_buf(),
        None => resolve_app_dir_for_journal(root)?,
    };
    let _lock = acquire_app_update_lock(&app_dir)?;
    let dir = update_dir(root)?;
    let journal_path = dir.join("journal.json");
    match journal_path.symlink_metadata() {
        Ok(_) => paths::check_entry(&journal_path)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BootConfirmation::NotPending),
        Err(e) => return Err(e),
    }
    let bytes = read_limited(&journal_path, JOURNAL_LIMIT)?;
    let journal: UpdateJournal = serde_json::from_slice(&bytes)?;
    validate_journal(&journal)?;
    let failed_matches_current =
        matches!(read_failed_version(&dir), Ok(Some(r)) if r.version == current_version);
    if journal.phase != "pending_boot"
        || journal.version != current_version
        || failed_matches_current
    {
        return Ok(BootConfirmation::NotPending);
    }
    let (_, work, _) = resolve_journal_work_paths(&app_dir, &journal)?;
    // Remove journal BEFORE removing backup/work so a journal deletion failure never orphans a live journal (M2).
    paths::check_directory(&dir)?;
    paths::check_entry(&journal_path)?;
    fs::remove_file(&journal_path)?;
    // The removed journal commits this boot. Cleanup cannot turn confirmation into rollback.
    let mut cleanup_issue = None;
    for path in [dir.join("recover-update.ps1"), dir.join("last-error.txt")] {
        match paths::check_entry(&path).and_then(|()| fs::remove_file(&path)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                cleanup_issue.get_or_insert_with(|| format!("{}: {e}", path.display()));
            }
        }
    }
    let staged = dir.join("staged");
    match staged.symlink_metadata() {
        Ok(_) => {
            if let Err(e) =
                paths::check_directory(&staged).and_then(|()| fs::remove_dir_all(&staged))
            {
                cleanup_issue.get_or_insert_with(|| format!("{}: {e}", staged.display()));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            cleanup_issue.get_or_insert_with(|| format!("{}: {e}", staged.display()));
        }
    }
    if let Err(e) = fs::remove_dir_all(&work)
        && e.kind() != io::ErrorKind::NotFound
    {
        cleanup_issue.get_or_insert_with(|| format!("{}: {e}", work.display()));
    }
    if !journal.removed_file_hashes.is_empty() {
        for sub_name in ["platforms", "translations"] {
            let prefix = format!("{sub_name}/");
            if journal
                .removed_file_hashes
                .keys()
                .any(|k| k.starts_with(&prefix))
            {
                let sub = app_dir.join(sub_name);
                if sub.symlink_metadata().is_ok_and(|meta| meta.is_dir())
                    && paths::check_entry(&sub).is_ok()
                {
                    let _ = fs::remove_dir(&sub);
                }
            }
        }
    }
    clear_failed_version_if_matches(&dir, current_version);
    let cleanup_warning = cleanup_issue.map(|issue| {
        let warning = format!("Update installed successfully; leftover update files could not be cleaned up ({issue}).");
        write_last_error(&dir, &warning);
        warning
    });
    Ok(BootConfirmation::Confirmed { cleanup_warning })
}

#[cfg(any(not(windows), test))]
fn recover_from_journal(
    app_dir: &Path,
    data_update_dir: &Path,
    journal: &UpdateJournal,
    failed_reason: &str,
) -> io::Result<()> {
    paths::check_directory(data_update_dir)?;
    let _lock = acquire_app_update_lock(app_dir)?;
    recover_from_journal_locked(app_dir, data_update_dir, journal, failed_reason)
}

fn recover_from_journal_locked(
    app_dir: &Path,
    data_update_dir: &Path,
    expected_journal: &UpdateJournal,
    failed_reason: &str,
) -> io::Result<()> {
    paths::check_directory(data_update_dir)?;
    let journal_path = data_update_dir.join("journal.json");
    let bytes = read_limited(&journal_path, JOURNAL_LIMIT)?;
    let journal: UpdateJournal = serde_json::from_slice(&bytes)?;
    validate_journal(&journal)?;
    if journal.work_name != expected_journal.work_name
        || journal.version != expected_journal.version
        || journal.previous_version != expected_journal.previous_version
        || (expected_journal.phase != "pending_boot" && journal.phase == "pending_boot")
    {
        return Err(invalid(
            "Update journal changed before recovery lock was acquired",
        ));
    }
    let (app, work, backup) = resolve_journal_work_paths(app_dir, &journal)?;
    // Persist rollback_required BEFORE touching any app/backup file so an interrupted recovery
    // can never be mistaken for pending_boot on next GUI launch (High 2).
    if journal.phase != "rollback_required" {
        paths::check_directory(data_update_dir)?;
        let mut persisted = journal.clone();
        persisted.phase = "rollback_required".into();
        write_journal_atomic(&journal_path, &persisted)?;
    }

    let mut first_err: Option<io::Error> = None;
    for (rel, expected_hash) in &journal.added_file_hashes {
        let step = (|| {
            check_ancestors_under(&app, rel)?;
            let dst = app.join(rel);
            match dst.symlink_metadata() {
                Ok(_) => {
                    paths::check_entry(&dst)?;
                    let actual = sha256_file(&dst)?;
                    if !actual.eq_ignore_ascii_case(expected_hash) {
                        return Err(invalid(&format!("Changed added file preserved: {rel}")));
                    }
                    fs::remove_file(&dst)
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
            }
        })();
        if let Err(e) = step {
            first_err.get_or_insert(e);
        }
    }
    for rel in &journal.replaced_files {
        let step = (|| {
            check_ancestors_under(&backup, rel)?;
            check_ancestors_under(&app, rel)?;
            let Some(orig_hash) = journal.replaced_file_hashes.get(rel) else {
                return Err(invalid(
                    "Missing original SHA-256 hash for replaced file during recovery",
                ));
            };
            let src = backup.join(rel);
            let dst = app.join(rel);
            match src.symlink_metadata() {
                Ok(src_meta) => {
                    paths::check_entry(&src)?;
                    if !src_meta.is_file() {
                        return Err(invalid("Backup file entry is not a regular file"));
                    }
                    let actual_bak = sha256_file(&src)?;
                    if !actual_bak.eq_ignore_ascii_case(orig_hash) {
                        return Err(invalid("Backup file SHA-256 does not match original hash"));
                    }
                    if let Some(parent) = dst.parent() {
                        paths::ensure_directory(parent)?;
                    }
                    check_ancestors_under(&app, rel)?;
                    match dst.symlink_metadata() {
                        Ok(meta) => {
                            paths::check_entry(&dst)?;
                            if !meta.is_file() {
                                return Err(invalid("Replaced file target is not a regular file"));
                            }
                            let actual = sha256_file(&dst)?;
                            if actual.eq_ignore_ascii_case(orig_hash) {
                                return Ok(());
                            }
                            if !journal
                                .replaced_new_file_hashes
                                .get(rel)
                                .is_some_and(|hash| actual.eq_ignore_ascii_case(hash))
                            {
                                return Err(invalid(&format!(
                                    "Changed or unverifiable replaced file preserved: {rel}"
                                )));
                            }
                            fs::remove_file(&dst)?;
                        }
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => return Err(e),
                    }
                    fs::rename(&src, &dst)
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => match dst.symlink_metadata() {
                    Ok(meta) => {
                        paths::check_entry(&dst)?;
                        if !meta.is_file() {
                            return Err(invalid("Replaced file target is not a regular file"));
                        }
                        let actual = sha256_file(&dst)?;
                        if !actual.eq_ignore_ascii_case(orig_hash) {
                            return Err(invalid(
                                "Backup file is missing and target does not match original SHA-256",
                            ));
                        }
                        Ok(())
                    }
                    Err(dst_err) if dst_err.kind() == io::ErrorKind::NotFound => Err(invalid(
                        "Both backup and target file are missing during recovery",
                    )),
                    Err(dst_err) => Err(dst_err),
                },
                Err(e) => Err(e),
            }
        })();
        if let Err(e) = step {
            first_err.get_or_insert(e);
        }
    }
    let mut removed_keys: Vec<&String> = journal.removed_file_hashes.keys().collect();
    removed_keys.sort();
    for rel in removed_keys {
        let orig_hash = &journal.removed_file_hashes[rel];
        let step = (|| {
            check_ancestors_under(&backup, rel)?;
            check_ancestors_under(&app, rel)?;
            let src = backup.join(rel);
            let dst = app.join(rel);
            match src.symlink_metadata() {
                Ok(src_meta) => {
                    paths::check_entry(&src)?;
                    if !src_meta.is_file() {
                        return Err(invalid("Backup removed file entry is not a regular file"));
                    }
                    let actual_bak = sha256_file(&src)?;
                    if !actual_bak.eq_ignore_ascii_case(orig_hash) {
                        return Err(invalid(
                            "Backup removed file SHA-256 does not match original hash",
                        ));
                    }
                    if let Some(parent) = dst.parent() {
                        paths::ensure_directory(parent)?;
                    }
                    check_ancestors_under(&app, rel)?;
                    match dst.symlink_metadata() {
                        Ok(meta) => {
                            paths::check_entry(&dst)?;
                            if !meta.is_file() {
                                return Err(invalid(
                                    "Removed file restore target is not a regular file",
                                ));
                            }
                            let actual = sha256_file(&dst)?;
                            if actual.eq_ignore_ascii_case(orig_hash) {
                                return Ok(());
                            }
                            return Err(invalid(&format!(
                                "Unexpected file preserved at removed path: {rel}"
                            )));
                        }
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => return Err(e),
                    }
                    fs::rename(&src, &dst)
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => match dst.symlink_metadata() {
                    Ok(meta) => {
                        paths::check_entry(&dst)?;
                        if !meta.is_file() {
                            return Err(invalid(
                                "Removed file restore target is not a regular file",
                            ));
                        }
                        let actual = sha256_file(&dst)?;
                        if !actual.eq_ignore_ascii_case(orig_hash) {
                            return Err(invalid(
                                "Backup removed file is missing and target does not match original SHA-256",
                            ));
                        }
                        Ok(())
                    }
                    Err(dst_err) if dst_err.kind() == io::ErrorKind::NotFound => Err(invalid(
                        "Both backup and target removed file are missing during recovery",
                    )),
                    Err(dst_err) => Err(dst_err),
                },
                Err(e) => Err(e),
            }
        })();
        if let Err(e) = step {
            first_err.get_or_insert(e);
        }
    }
    // Only remove journal & work dir if rollback, failed-version persistence, and journal removal all succeed (H1, M2).
    if let Some(e) = first_err {
        return Err(e);
    }
    paths::check_directory(data_update_dir)?;
    write_failed_version(data_update_dir, &journal.version, failed_reason)?;
    match journal_path.symlink_metadata() {
        Ok(_) => {
            paths::check_entry(&journal_path)?;
            fs::remove_file(&journal_path)?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let staged = data_update_dir.join("staged");
    if staged.symlink_metadata().is_ok() && paths::check_directory(&staged).is_ok() {
        let _ = fs::remove_dir_all(&staged);
    }
    let recover_ps = data_update_dir.join("recover-update.ps1");
    if recover_ps.symlink_metadata().is_ok() && paths::check_entry(&recover_ps).is_ok() {
        let _ = fs::remove_file(&recover_ps);
    }
    if work.symlink_metadata().is_ok() && paths::check_directory(&work).is_ok() {
        let _ = fs::remove_dir_all(&work);
    }
    Ok(())
}

#[cfg(windows)]
fn launch_recovery_helper(
    app_dir: &Path,
    dir: &Path,
    boot_work: Option<&str>,
    expected_work: &str,
) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    // Windows cannot safely replace a running executable or its loaded DLLs. Stream the
    // built-in script directly rather than executing the on-disk manual recovery copy.
    let mut command = Command::new(system32()?.join("WindowsPowerShell/v1.0/powershell.exe"));
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))",
        ])
        .creation_flags(0x00000008 | 0x00000200)
        .current_dir(app_dir)
        .env("RP_UPDATE_DATA", dir)
        .env("RP_UPDATE_WAIT_PID", std::process::id().to_string())
        .env("RP_UPDATE_EXPECTED_WORK", expected_work)
        .env_remove("RP_UPDATE_BOOT_WORK")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(work) = boot_work {
        command.env("RP_UPDATE_BOOT_WORK", work);
    }
    let mut child = command.spawn()?;
    if let Err(error) = child
        .stdin
        .take()
        .unwrap()
        .write_all(WINDOWS_RECOVERY_SCRIPT.as_bytes())
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(())
}

struct GuiBootAttempt {
    _boot_lock: AppUpdateLock,
    #[cfg(any(not(windows), test))]
    journal: UpdateJournal,
    was_attempted: bool,
}

enum GuiBootDecision {
    Continue,
    PendingBoot(GuiBootAttempt),
    ExternalRecovery,
}

#[cfg(test)]
fn begin_gui_boot(
    app_dir: &Path,
    dir: &Path,
    current_version: &str,
    start_watcher: impl FnOnce(&UpdateJournal) -> io::Result<()>,
) -> io::Result<Option<GuiBootAttempt>> {
    match begin_gui_boot_with_policy(app_dir, dir, current_version, false, start_watcher, |_| {
        Ok(())
    })? {
        GuiBootDecision::PendingBoot(attempt) => Ok(Some(attempt)),
        GuiBootDecision::Continue | GuiBootDecision::ExternalRecovery => Ok(None),
    }
}

fn begin_gui_boot_with_policy(
    app_dir: &Path,
    dir: &Path,
    current_version: &str,
    external_interrupted_recovery: bool,
    start_watcher: impl FnOnce(&UpdateJournal) -> io::Result<()>,
    start_external_recovery: impl FnOnce(&UpdateJournal) -> io::Result<()>,
) -> io::Result<GuiBootDecision> {
    let _lock = acquire_app_update_lock(app_dir)?;
    let journal_path = dir.join("journal.json");
    let bytes = match read_limited(&journal_path, JOURNAL_LIMIT) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(GuiBootDecision::Continue),
        Err(e) => {
            eprintln!("Rusty Plumber: ignoring unreadable update journal before GUI startup: {e}");
            return Ok(GuiBootDecision::Continue);
        }
    };
    let Ok(mut journal) = serde_json::from_slice::<UpdateJournal>(&bytes) else {
        eprintln!("Rusty Plumber: ignoring corrupt update journal before GUI startup.");
        return Ok(GuiBootDecision::Continue);
    };
    if let Err(e) = resolve_journal_work_paths(app_dir, &journal) {
        eprintln!(
            "Rusty Plumber: ignoring invalid or orphaned update journal before GUI startup: {e}"
        );
        return Ok(GuiBootDecision::Continue);
    }
    let failed_matches_current =
        matches!(read_failed_version(dir), Ok(Some(r)) if r.version == current_version);
    if journal.phase != "pending_boot"
        || journal.version != current_version
        || failed_matches_current
    {
        if external_interrupted_recovery {
            start_external_recovery(&journal)?;
            return Ok(GuiBootDecision::ExternalRecovery);
        }
        return Ok(GuiBootDecision::Continue);
    }
    // Separate from the transaction lock so Qt can still confirm after showing the window.
    // A second process may recover a stale attempt, but cannot claim an in-flight attempt.
    let boot_lock = acquire_app_lock(app_dir, ".update-boot-lock")?;
    let was_attempted = journal.boot_attempted;
    // Arm the watcher first: a process death after the durable write must be observable.
    start_watcher(&journal)?;
    if !was_attempted {
        journal.boot_attempted = true;
        write_journal_atomic(&journal_path, &journal)?;
    }
    Ok(GuiBootDecision::PendingBoot(GuiBootAttempt {
        _boot_lock: boot_lock,
        #[cfg(any(not(windows), test))]
        journal,
        was_attempted,
    }))
}

fn run_gui_startup_with_paths(
    app_dir: &Path,
    dir: &Path,
    current_version: &str,
    external_interrupted_recovery: bool,
    start_watcher: impl FnOnce(&UpdateJournal) -> io::Result<()>,
    start_external_recovery: impl FnOnce(&UpdateJournal) -> io::Result<()>,
    run_gui: impl FnOnce() -> i32,
) -> i32 {
    match begin_gui_boot_with_policy(
        app_dir,
        dir,
        current_version,
        external_interrupted_recovery,
        start_watcher,
        start_external_recovery,
    ) {
        Ok(GuiBootDecision::Continue) => run_gui(),
        Ok(GuiBootDecision::ExternalRecovery) => {
            eprintln!("Rusty Plumber: delegated interrupted update recovery to external helper.");
            1
        }
        Ok(GuiBootDecision::PendingBoot(attempt)) => {
            let status = if attempt.was_attempted { 1 } else { run_gui() };
            // On Windows, the watcher waits for our process to exit before replacing loaded files.
            #[cfg(not(windows))]
            if !external_interrupted_recovery {
                match recover_unconfirmed_gui_boot(app_dir, dir, &attempt) {
                    Ok(true) => return if status == 0 { 1 } else { status },
                    Ok(false) => {}
                    Err(error) => {
                        eprintln!("Rusty Plumber: update startup recovery failed: {error}");
                        return 1;
                    }
                }
            }
            status
        }
        Err(error) => {
            eprintln!("Rusty Plumber: update startup check failed: {error}");
            1
        }
    }
}

#[cfg(any(not(windows), test))]
fn recover_unconfirmed_gui_boot(
    app_dir: &Path,
    dir: &Path,
    attempt: &GuiBootAttempt,
) -> io::Result<bool> {
    let _lock = acquire_app_update_lock(app_dir)?;
    let bytes = match read_limited(&dir.join("journal.json"), JOURNAL_LIMIT) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let journal: UpdateJournal = serde_json::from_slice(&bytes)?;
    if journal.work_name != attempt.journal.work_name
        || journal.version != attempt.journal.version
        || journal.phase != "pending_boot"
        || !journal.boot_attempted
    {
        return Ok(false);
    }
    let reason = format!(
        "Recovered previous version after unconfirmed GUI startup of v{}.",
        journal.version
    );
    if let Err(e) = recover_from_journal_locked(app_dir, dir, &attempt.journal, &reason) {
        let message =
            format!("Update recovery was incomplete: {e} (journal preserved for manual recovery)");
        let _ = write_failed_version(dir, &journal.version, &message);
        write_last_error(dir, &message);
        return Err(e);
    }
    write_last_error(dir, &reason);
    Ok(true)
}

/// Run before Qt constructs the application or loads settings, but never for headless probes.
pub(crate) fn run_gui_startup(root: &Path, run_gui: impl FnOnce() -> i32) -> i32 {
    if configured_channel().is_none() {
        return run_gui();
    }
    let dir = match update_dir(root) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("Rusty Plumber: update metadata directory check failed: {error}");
            return run_gui();
        }
    };
    match dir.join("journal.json").symlink_metadata() {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return run_gui(),
        Err(error) => {
            eprintln!(
                "Rusty Plumber: could not inspect update journal before GUI startup: {error}"
            );
            return run_gui();
        }
    }
    let app_dir = match resolve_app_dir_for_journal(root) {
        Ok(app_dir) => app_dir,
        Err(error) => {
            eprintln!(
                "Rusty Plumber: could not resolve application directory for update check: {error}"
            );
            return run_gui();
        }
    };
    run_gui_startup_with_paths(
        &app_dir,
        &dir,
        CURRENT,
        cfg!(windows),
        |_journal| {
            #[cfg(windows)]
            launch_recovery_helper(
                &app_dir,
                &dir,
                Some(&_journal.work_name),
                &_journal.work_name,
            )?;
            Ok(())
        },
        |_journal| {
            #[cfg(windows)]
            launch_recovery_helper(&app_dir, &dir, None, &_journal.work_name)?;
            Ok(())
        },
        run_gui,
    )
}

pub(crate) fn recover_update_cli(root: &Path) -> io::Result<i32> {
    let dir = update_dir(root)?;
    let journal_path = dir.join("journal.json");
    match journal_path.symlink_metadata() {
        Ok(_) => paths::check_entry(&journal_path)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            eprintln!("Rusty Plumber: no pending update journal to recover.");
            return Ok(0);
        }
        Err(e) => return Err(e),
    }
    let bytes = read_limited(&journal_path, JOURNAL_LIMIT)?;
    let journal: UpdateJournal = serde_json::from_slice(&bytes)?;
    let app_dir = resolve_app_dir_for_journal(root)?;
    resolve_journal_work_paths(&app_dir, &journal)?;

    #[cfg(windows)]
    {
        launch_recovery_helper(&app_dir, &dir, None, &journal.work_name)?;
        eprintln!(
            "Rusty Plumber: delegated update recovery for v{} to built-in recovery helper.",
            journal.version
        );
        return Ok(0);
    }

    #[cfg(not(windows))]
    {
        let msg = format!(
            "Manually recovered previous version after update v{} journal.",
            journal.version
        );
        recover_from_journal(&app_dir, &dir, &journal, &msg)?;
        write_last_error(&dir, &msg);
        eprintln!("Rusty Plumber: {msg}");
        Ok(0)
    }
}

struct UpdateState {
    mode: u8,
    selected_channel: String,
    last_check: i64,
    last_attempt: i64,
    complete: bool,
    settings_readonly: bool,
    recovery_blocked: bool,
    cleanup_warning: Option<String>,
    log_dir: String,
    phase: State,
    release: Option<Release>,
    active_origin: Option<StageOrigin>,
    staged_origin: Option<StageOrigin>,
    staged_files: Vec<String>,
    job_id: u64,
    cancel_flag: Arc<AtomicBool>,
    detail: String,
}

pub struct UpdateHub {
    root: PathBuf,
    app_dir_override: Option<PathBuf>,
    channel: Option<Channel>,
    stable_channel: Option<Channel>,
    beta_channel: Option<Channel>,
    can_self_install: bool,
    transport: Arc<dyn UpdateTransport>,
    state: Arc<Mutex<UpdateState>>,
    exit_apply_attempted: AtomicBool,
}

impl Drop for UpdateHub {
    fn drop(&mut self) {
        if let Ok(st) = self.state.lock() {
            st.cancel_flag.store(true, Ordering::Relaxed);
        }
    }
}

fn configured_channel() -> Option<Channel> {
    Channel::from_env(
        option_env!("RP_UPDATE_MANIFEST_URL"),
        option_env!("RP_UPDATE_PUBKEY_HEX"),
        option_env!("RP_UPDATE_CHANNEL"),
    )
}

fn configured_channels() -> (Option<Channel>, Option<Channel>, Option<Channel>) {
    let primary = configured_channel();
    let Some(pubkey) = option_env!("RP_UPDATE_PUBKEY_HEX") else {
        return (None, None, None);
    };
    let stable_url = option_env!("RP_UPDATE_STABLE_MANIFEST_URL")
        .or_else(|| {
            if default_channel() == "stable" {
                option_env!("RP_UPDATE_MANIFEST_URL")
            } else {
                None
            }
        })
        .unwrap_or(DEFAULT_STABLE_MANIFEST_URL);
    let beta_url = option_env!("RP_UPDATE_BETA_MANIFEST_URL")
        .or_else(|| {
            if default_channel() == "beta" {
                option_env!("RP_UPDATE_MANIFEST_URL")
            } else {
                None
            }
        })
        .unwrap_or(DEFAULT_BETA_MANIFEST_URL);
    let stable = Channel::from_env(Some(stable_url), Some(pubkey), Some("stable"));
    let beta = Channel::from_env(Some(beta_url), Some(pubkey), Some("beta"));
    (primary, stable, beta)
}

pub fn new_update_hub(root: String, selected: String) -> Box<UpdateHub> {
    let root_path = PathBuf::from(root);
    let can_install = detect_can_self_install(&root_path);
    let (primary, stable, beta) = configured_channels();
    let primary = match selected.as_str() {
        "stable" => stable.clone().or(primary),
        "beta" => beta.clone().or(primary),
        _ => primary,
    };
    Box::new(UpdateHub::new_with_channels(
        root_path,
        None,
        primary,
        stable,
        beta,
        can_install,
        Arc::new(CurlTransport),
    ))
}

/// Self-test update hub: isolated from build-time channel config and network (H1).
pub fn new_test_update_hub(root: String) -> Box<UpdateHub> {
    Box::new(UpdateHub::new_with_install(
        PathBuf::from(root),
        None,
        false,
        Arc::new(NoopTransport),
    ))
}

impl UpdateHub {
    fn new_with_install(
        root: PathBuf,
        channel: Option<Channel>,
        can_self_install: bool,
        transport: Arc<dyn UpdateTransport>,
    ) -> Self {
        Self::new_with_app_dir(root, None, channel, can_self_install, transport)
    }

    fn new_with_app_dir(
        root: PathBuf,
        app_dir_override: Option<PathBuf>,
        channel: Option<Channel>,
        can_self_install: bool,
        transport: Arc<dyn UpdateTransport>,
    ) -> Self {
        let stable = channel.as_ref().filter(|c| c.channel == "stable").cloned();
        let beta = channel.as_ref().filter(|c| c.channel == "beta").cloned();
        Self::new_with_channels(
            root,
            app_dir_override,
            channel,
            stable,
            beta,
            can_self_install,
            transport,
        )
    }

    fn new_with_channels(
        root: PathBuf,
        app_dir_override: Option<PathBuf>,
        channel: Option<Channel>,
        stable_channel: Option<Channel>,
        beta_channel: Option<Channel>,
        can_self_install: bool,
        transport: Arc<dyn UpdateTransport>,
    ) -> Self {
        let initial_channel = channel
            .as_ref()
            .map(|c| c.channel.clone())
            .unwrap_or_else(|| default_channel().into());
        let mut state = UpdateState {
            mode: 1,
            selected_channel: initial_channel,
            last_check: 0,
            last_attempt: 0,
            complete: false,
            settings_readonly: false,
            recovery_blocked: false,
            cleanup_warning: None,
            log_dir: String::new(),
            phase: State::Idle,
            release: None,
            active_origin: None,
            staged_origin: None,
            staged_files: Vec::new(),
            job_id: 0,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            detail: String::new(),
        };
        if let Some(channel) = &channel {
            // ① / M2: Only reconcile update journal on configured builds (never unconfigured dev builds).
            match inspect_journal_on_startup(&root, app_dir_override.as_deref(), CURRENT) {
                JournalStartup::None => {}
                JournalStartup::PendingBoot => {
                    state.recovery_blocked = true;
                }
                JournalStartup::Recovered(recovery_msg) => {
                    state.phase = State::Error;
                    state.detail = recovery_msg;
                }
                JournalStartup::Blocked(recovery_msg) => {
                    state.phase = State::Error;
                    state.detail = recovery_msg;
                    state.recovery_blocked = true;
                }
            }
            if state.phase != State::Error {
                match now_unix().and_then(|now| read_staged(&root, channel, now, true)) {
                    Ok(Some((release, origin, files))) => {
                        let failed = if origin == StageOrigin::Auto {
                            check_failed_version(&root, &release.version)
                        } else {
                            Ok(None)
                        };
                        let blocked_detail = match failed {
                            Ok(Some(failed_rec)) => {
                                // Quarantine a known failed auto-stage; unreadable records leave it untouched.
                                if let Ok(dir) = update_dir(&root) {
                                    let staged = dir.join("staged");
                                    if paths::check_directory(&staged).is_ok() {
                                        let _ = fs::remove_dir_all(&staged);
                                    }
                                }
                                Some(format!(
                                    "Version v{} previously failed to install ({}); automatic re-install is blocked.",
                                    failed_rec.version, failed_rec.reason
                                ))
                            }
                            Err(error) => Some(error.to_string()),
                            Ok(None) => None,
                        };
                        if let Some(detail) = blocked_detail {
                            state.detail = detail;
                            state.phase = State::Available;
                            state.release = Some(release);
                        } else if can_self_install {
                            state.phase = State::Staged;
                            state.release = Some(release);
                            state.staged_origin = Some(origin);
                            state.staged_files = files;
                        } else {
                            if let Ok(dir) = update_dir(&root) {
                                let staged = dir.join("staged");
                                if paths::check_directory(&staged).is_ok() {
                                    let _ = fs::remove_dir_all(&staged);
                                }
                            }
                            state.phase = State::Available;
                            state.release = Some(release);
                            state.detail = UNSUPPORTED_INSTALL.into();
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        if error.kind() == io::ErrorKind::InvalidData
                            && error.to_string() == "Staged release is not newer"
                            && !state.recovery_blocked
                            && !journal_exists(&root)
                        {
                            if let Ok(dir) = update_dir(&root) {
                                let staged = dir.join("staged");
                                if paths::check_directory(&staged).is_ok() {
                                    let _ = fs::remove_dir_all(&staged);
                                }
                            }
                        } else {
                            record_error(&mut state, error);
                        }
                    }
                }
            }
            if state.detail.is_empty()
                && let Ok(dir) = update_dir(&root)
                && paths::check_directory(&dir).is_ok()
                && let Ok(error) = read_limited(&dir.join("last-error.txt"), 4096)
            {
                let text = String::from_utf8_lossy(&error).trim().to_owned();
                if !text.is_empty() {
                    state.detail = text;
                }
            }
        } else {
            state.detail = UNCONFIGURED.into();
        }
        Self {
            root,
            app_dir_override,
            channel,
            stable_channel,
            beta_channel,
            can_self_install,
            transport,
            state: Arc::new(Mutex::new(state)),
            exit_apply_attempted: AtomicBool::new(false),
        }
    }

    fn active_channel(&self, selected: &str) -> Option<Channel> {
        match selected {
            "beta" => self.beta_channel.clone().or_else(|| {
                self.channel
                    .as_ref()
                    .filter(|c| c.channel == "beta")
                    .cloned()
            }),
            "stable" => self.stable_channel.clone().or_else(|| {
                self.channel
                    .as_ref()
                    .filter(|c| c.channel == "stable")
                    .cloned()
            }),
            _ => self.channel.clone(),
        }
    }

    fn has_any_channel(&self) -> bool {
        self.channel.is_some() || self.stable_channel.is_some() || self.beta_channel.is_some()
    }

    pub fn cancel_update_check(&self) {
        let mut state = self.state.lock().unwrap();
        if state.phase == State::Checking && state.active_origin == Some(StageOrigin::Manual) {
            state.job_id = state.job_id.wrapping_add(1);
            state.cancel_flag.store(true, Ordering::Relaxed);
            state.active_origin = None;
            state.phase = State::Idle;
            drop(state);
            ffi::wake();
        }
    }

    pub fn set_channel(&self, channel: String) {
        if !matches!(channel.as_str(), "stable" | "beta") {
            return;
        }
        let mut state = self.state.lock().unwrap();
        if state.selected_channel == channel {
            return;
        }
        state.selected_channel = channel;
        if !self.has_any_channel() {
            return;
        }
        state.job_id = state.job_id.wrapping_add(1);
        state.cancel_flag.store(true, Ordering::Relaxed);
        state.active_origin = None;
        if state.phase == State::Staged && !state.recovery_blocked && !journal_exists(&self.root) {
            if let Ok(dir) = update_dir(&self.root) {
                let staged = dir.join("staged");
                if paths::check_directory(&staged).is_ok() {
                    let _ = fs::remove_dir_all(&staged);
                }
            }
            state.staged_origin = None;
            state.staged_files.clear();
        }
        if !state.recovery_blocked {
            state.phase = State::Idle;
            state.release = None;
            state.detail = if self.active_channel(&state.selected_channel).is_none() {
                UNCONFIGURED.into()
            } else {
                String::new()
            };
        }
        drop(state);
        ffi::wake();
    }

    /// Called by Qt UI AFTER settings load, account init, and main window display succeed (②, M1).
    pub fn confirm_healthy_startup(&self) {
        if !self.has_any_channel() {
            return;
        }
        let mut state = self.state.lock().unwrap();
        match confirm_journal_boot(&self.root, self.app_dir_override.as_deref(), CURRENT) {
            Ok(BootConfirmation::Confirmed { cleanup_warning }) => {
                state.recovery_blocked = false;
                if state.phase == State::Error {
                    state.phase = State::Idle;
                    state.detail.clear();
                }
                state.cleanup_warning = cleanup_warning;
            }
            Ok(BootConfirmation::NotPending) => {
                if journal_exists(&self.root) {
                    state.recovery_blocked = true;
                } else if state.recovery_blocked {
                    state.recovery_blocked = false;
                }
            }
            Err(error) => {
                let msg = format!(
                    "Could not finalize update boot confirmation ({error}); manual recovery required."
                );
                if error.kind() != io::ErrorKind::WouldBlock
                    && let Ok(dir) = update_dir(&self.root)
                {
                    write_last_error(&dir, &msg);
                }
                state.recovery_blocked = true;
                state.phase = State::Error;
                state.detail = msg;
            }
        }
    }

    pub fn set_config(&self, mode: u8, last_check: i64, last_attempt: i64) {
        if mode > 2 || last_check < 0 || last_attempt < 0 {
            return;
        }
        let future_limit = now_unix()
            .ok()
            .map(|now| now.saturating_add(FUTURE_CLOCK_SKEW_SECS));
        let clamp = |ts: i64| -> i64 {
            if future_limit.is_some_and(|limit| ts > limit) {
                0
            } else {
                ts
            }
        };
        let clamped_check = clamp(last_check);
        let clamped_attempt = clamp(last_attempt);
        let mut state = self.state.lock().unwrap();
        state.mode = mode;
        state.last_check = if clamp(state.last_check) == 0 {
            clamped_check
        } else {
            state.last_check.max(clamped_check)
        };
        state.last_attempt = if clamp(state.last_attempt) == 0 {
            clamped_attempt
        } else {
            state.last_attempt.max(clamped_attempt)
        };
        // A check interval no longer authorizes legacy automatic stages.
        if state.phase == State::Downloading && state.active_origin == Some(StageOrigin::Auto) {
            state.job_id = state.job_id.wrapping_add(1);
            state.cancel_flag.store(true, Ordering::Relaxed);
            state.active_origin = None;
            state.phase = if state.release.is_some() {
                State::Available
            } else {
                State::Idle
            };
            state.detail.clear();
        } else if state.phase == State::Staged && state.staged_origin == Some(StageOrigin::Auto) {
            state.job_id = state.job_id.wrapping_add(1);
            if let Ok(dir) = update_dir(&self.root) {
                let staged = dir.join("staged");
                if paths::check_directory(&staged).is_ok() {
                    let _ = fs::remove_dir_all(&staged);
                }
            }
            state.staged_origin = None;
            state.staged_files.clear();
            state.phase = if state.release.is_some() {
                State::Available
            } else {
                State::Idle
            };
            state.detail.clear();
        }
    }

    pub fn set_log_dir(&self, dir: String) {
        self.state.lock().unwrap().log_dir = dir;
    }

    pub fn mark_settings_readonly(&self) {
        self.state.lock().unwrap().settings_readonly = true;
    }

    pub fn check_updates(&self, manual: bool, complete: bool) -> bool {
        self.check_now(manual, complete)
    }

    pub fn check_now(&self, manual: bool, complete: bool) -> bool {
        match now_unix() {
            Ok(now) => self.check_at(manual, complete, now),
            Err(error) => {
                let mut state = self.state.lock().unwrap();
                if !state.phase.busy() {
                    record_error(&mut state, error);
                }
                false
            }
        }
    }

    fn check_at(&self, manual: bool, complete: bool, now: i64) -> bool {
        let mut state = self.state.lock().unwrap();
        state.complete = complete;
        if now > 0 && state.last_check > now.saturating_add(FUTURE_CLOCK_SKEW_SECS) {
            state.last_check = 0;
        }
        if now > 0 && state.last_attempt > now.saturating_add(FUTURE_CLOCK_SKEW_SECS) {
            state.last_attempt = 0;
        }
        if state.recovery_blocked || journal_exists(&self.root) {
            if journal_exists(&self.root) {
                state.recovery_blocked = true;
                return false;
            }
            if !manual {
                return false;
            }
            state.recovery_blocked = false;
        }
        let latest_mark = state.last_check.max(state.last_attempt);
        let interval = if state.mode == 2 {
            CHECK_INTERVAL_WEEKLY
        } else {
            CHECK_INTERVAL_DAILY
        };
        if state.phase.busy()
            || state.phase == State::Staged
            || (!manual
                && ((state.phase == State::Error && state.release.is_some())
                    || !complete
                    || state.mode == 0
                    || state.settings_readonly
                    || (latest_mark > 0 && now.saturating_sub(latest_mark) < interval)))
        {
            return false;
        }
        let Some(channel) = self.active_channel(&state.selected_channel) else {
            state.phase = State::Idle;
            state.detail = UNCONFIGURED.into();
            return true;
        };
        if !complete {
            return false;
        }
        state.job_id = state.job_id.wrapping_add(1);
        let my_job_id = state.job_id;
        let cancel = Arc::new(AtomicBool::new(false));
        state.cancel_flag = cancel.clone();
        state.phase = State::Checking;
        state.detail.clear();
        state.release = None;
        state.active_origin = manual.then_some(StageOrigin::Manual);
        let previous_attempt = state.last_attempt;
        state.last_attempt = now.max(previous_attempt);
        let can_install = self.can_self_install;
        if !self.start_worker(
            move |root, state, transport| {
                let result = download_manifest(&*transport, &channel, &cancel).and_then(|signed| {
                    let mut release = validate_release(&channel, signed, CURRENT, TARGET, now)?;
                    if let Some(release) = &mut release
                        && let Some(notes) =
                            fetch_release_notes(&*transport, &channel, &release.version, &cancel)
                    {
                        release.notes = notes;
                    }
                    Ok(release)
                });
                let mut current = state.lock().unwrap();
                if current.job_id != my_job_id || cancel.load(Ordering::Relaxed) {
                    return;
                }
                current.active_origin = None;
                match result {
                    Ok(Some(release)) => {
                        current.last_check = now.max(current.last_check);
                        let has_package = release.package.is_some();
                        current.release = Some(release.clone());
                        if !has_package {
                            current.phase = State::Available;
                            current.detail = NO_PLATFORM_PACKAGE.into();
                            return;
                        }
                        if !can_install {
                            current.phase = State::Available;
                            current.detail = UNSUPPORTED_INSTALL.into();
                            return;
                        }
                        match check_failed_version(&root, &release.version) {
                            Ok(None) => {}
                            Ok(Some(failed)) => {
                                current.phase = State::Available;
                                current.detail = format!(
                                    "Version v{} previously failed to install ({}); automatic re-install is blocked.",
                                    failed.version, failed.reason
                                );
                                return;
                            }
                            Err(error) => {
                                current.phase = State::Available;
                                current.detail = error.to_string();
                                return;
                            }
                        }
                        if current.recovery_blocked || journal_exists(&root) {
                            current.recovery_blocked = true;
                            current.phase = State::Error;
                            current.detail =
                                "Pending update journal requires recovery before downloading updates."
                                    .into();
                            return;
                        }
                        current.phase = State::Available;
                    }
                    Ok(None) => {
                        current.last_check = now.max(current.last_check);
                        current.phase = State::UpToDate;
                    }
                    Err(error) => record_error(&mut current, error),
                }
            },
            &mut state,
        ) {
            state.last_attempt = previous_attempt;
            return false;
        }
        true
    }

    fn start_worker(
        &self,
        job: impl FnOnce(PathBuf, Arc<Mutex<UpdateState>>, Arc<dyn UpdateTransport>) + Send + 'static,
        current: &mut UpdateState,
    ) -> bool {
        let root = self.root.clone();
        let state = self.state.clone();
        let transport = self.transport.clone();
        match thread::Builder::new()
            .name("release-update".into())
            .spawn(move || {
                job(root, state, transport);
                ffi::wake();
            }) {
            Ok(_) => true,
            Err(error) => {
                record_error(current, error);
                false
            }
        }
    }

    pub fn download_update(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(channel) = self.active_channel(&state.selected_channel) else {
            return false;
        };
        if !self.can_self_install {
            state.detail = UNSUPPORTED_INSTALL.into();
            return false;
        }
        if state.recovery_blocked || journal_exists(&self.root) {
            return false;
        }
        if !state.complete || !matches!(state.phase, State::Available | State::Error) {
            return false;
        }
        let Some(release) = state.release.clone() else {
            return false;
        };
        if release.package.is_none() {
            state.detail = NO_PLATFORM_PACKAGE.into();
            return false;
        }
        // Explicit manual approval clears any previous auto-reinstall block for this version (④).
        if let Ok(dir) = update_dir(&self.root) {
            clear_failed_version_if_matches(&dir, &release.version);
        }
        state.job_id = state.job_id.wrapping_add(1);
        let my_job_id = state.job_id;
        let cancel = Arc::new(AtomicBool::new(false));
        state.cancel_flag = cancel.clone();
        state.phase = State::Downloading;
        state.active_origin = Some(StageOrigin::Manual);
        state.detail.clear();
        self.start_worker(
            move |root, state, transport| {
                finish_download(
                    root,
                    channel,
                    state,
                    transport,
                    &release,
                    StageOrigin::Manual,
                    my_job_id,
                    cancel,
                );
            },
            &mut state,
        )
    }

    pub fn cancel_staged_update(&self) -> bool {
        self.cancel_staged()
    }

    pub fn cancel_staged(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.phase == State::Downloading {
            state.job_id = state.job_id.wrapping_add(1);
            state.cancel_flag.store(true, Ordering::Relaxed);
            state.active_origin = None;
            state.phase = if state.release.is_some() {
                State::Available
            } else {
                State::Idle
            };
            state.detail.clear();
            return true;
        }
        if state.recovery_blocked {
            if journal_exists(&self.root) {
                return false;
            }
            state.recovery_blocked = false;
        }
        if !matches!(state.phase, State::Staged | State::Error) {
            return false;
        }
        let was_error = state.phase == State::Error;
        state.job_id = state.job_id.wrapping_add(1);
        let result = update_dir(&self.root).and_then(|dir| {
            let mut removed_any = false;
            let staged = dir.join("staged");
            if staged.symlink_metadata().is_ok() {
                paths::check_directory(&staged)?;
                fs::remove_dir_all(&staged)?;
                removed_any = true;
            }
            let error = dir.join("last-error.txt");
            if error.symlink_metadata().is_ok() {
                paths::check_entry(&error)?;
                fs::remove_file(&error)?;
                removed_any = true;
            }
            Ok(removed_any)
        });
        match result {
            Ok(removed) if removed || was_error => {
                state.phase = State::Idle;
                state.release = None;
                state.staged_origin = None;
                state.staged_files.clear();
                state.detail.clear();
                true
            }
            Ok(_) => false,
            Err(error) => {
                record_error(&mut state, error);
                false
            }
        }
    }

    pub fn status(&self) -> ffi::UpdateStatus {
        let state = self.state.lock().unwrap();
        let has_pkg = state.release.as_ref().is_some_and(|r| r.package.is_some());
        ffi::UpdateStatus {
            configured: self.active_channel(&state.selected_channel).is_some(),
            can_self_install: self.can_self_install
                && !state.recovery_blocked
                && (state.release.is_none() || has_pkg),
            recovery_blocked: state.recovery_blocked,
            busy: state.phase.busy(),
            state: state.phase as u8,
            current_version: CURRENT.into(),
            available_version: state
                .release
                .as_ref()
                .map_or_else(String::new, |r| r.version.clone()),
            release_url: state
                .release
                .as_ref()
                .filter(|r| parse_semver(&r.version).is_some())
                .map_or_else(String::new, |r| {
                    format!("{GITHUB_REPO}releases/tag/v{}", r.version)
                }),
            notes: state
                .release
                .as_ref()
                .map_or_else(String::new, |r| r.notes.clone()),
            package_size: state
                .release
                .as_ref()
                .and_then(|r| r.package.as_ref())
                .map_or(0, |p| p.size),
            last_check: state.last_check,
            last_attempt: state.last_attempt,
            detail: match &state.cleanup_warning {
                Some(warning) if state.detail.is_empty() => warning.clone(),
                Some(warning) => format!("{}\n{warning}", state.detail),
                None => state.detail.clone(),
            },
        }
    }

    pub fn apply_staged_on_exit(&self) -> bool {
        self.launch_staged_update_on_exit()
    }

    pub fn apply_staged_and_relaunch(&self) -> bool {
        self.apply_staged_internal(true)
    }

    pub fn launch_staged_update_on_exit(&self) -> bool {
        self.apply_staged_internal(false)
    }

    fn apply_staged_internal(&self, relaunch: bool) -> bool {
        let mut state = self.state.lock().unwrap();
        if !relaunch && state.phase == State::Downloading {
            state.job_id = state.job_id.wrapping_add(1);
            state.cancel_flag.store(true, Ordering::Relaxed);
            return false;
        }
        if state.phase != State::Staged
            || state.recovery_blocked
            || journal_exists(&self.root)
            || !self.can_self_install
            || !state.complete
        {
            return false;
        }
        let log_dir = state.log_dir.clone();
        let settings_readonly = state.settings_readonly;
        let active = self.active_channel(&state.selected_channel);
        let result = (|| {
            let channel = active.as_ref().ok_or_else(|| invalid(UNCONFIGURED))?;
            // Fast O(1) check on UI thread; full SHA-256 + ZIP re-verified by detached helper (M6).
            let (release, origin, files) = read_staged(&self.root, channel, now_unix()?, false)?
                .ok_or_else(|| invalid("Staged update no longer exists"))?;
            let dir = update_dir(&self.root)?;
            if origin == StageOrigin::Auto {
                let reason = if settings_readonly {
                    "Settings are read-only; automatic update apply is disabled"
                } else if check_failed_version(&self.root, &release.version)?.is_some() {
                    "Automatic re-install of previously failed version is blocked"
                } else {
                    "Automatic update mode was disabled before exit"
                };
                let staged = dir.join("staged");
                if paths::check_directory(&staged).is_ok() {
                    let _ = fs::remove_dir_all(&staged);
                }
                return Err(invalid(reason));
            }
            if self
                .exit_apply_attempted
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return Ok(false);
            }
            launch_helper(&self.root, &dir, &release, &files, &log_dir, relaunch)
                .inspect_err(|_| self.exit_apply_attempted.store(false, Ordering::SeqCst))?;
            Ok(true)
        })();
        match result {
            Ok(true) => {
                state.phase = State::Idle;
                true
            }
            Ok(false) => false,
            Err(error) => {
                let msg = error.to_string();
                state.detail = msg.clone();
                if let Ok(dir) = update_dir(&self.root) {
                    write_last_error(&dir, &format!("Update could not start on exit: {msg}"));
                }
                false
            }
        }
    }
}

fn record_error(state: &mut UpdateState, error: io::Error) {
    state.phase = State::Error;
    state.detail = error.to_string();
}

#[allow(clippy::too_many_arguments)]
fn finish_download(
    root: PathBuf,
    channel: Channel,
    state: Arc<Mutex<UpdateState>>,
    transport: Arc<dyn UpdateTransport>,
    release: &Release,
    origin: StageOrigin,
    my_job_id: u64,
    cancel: Arc<AtomicBool>,
) {
    let result = stage_release_committed(
        &root,
        &channel,
        release,
        origin,
        &*transport,
        &state,
        my_job_id,
        &cancel,
    );
    match result {
        Ok(Some(_)) => {} // State already atomically updated to Staged under mutex!
        Ok(None) => {}    // Cancelled or superseded by newer job_id — touch NOTHING!
        Err(error) => {
            let mut guard = state.lock().unwrap();
            if guard.job_id == my_job_id && !cancel.load(Ordering::Relaxed) {
                guard.active_origin = None;
                record_error(&mut guard, error);
            }
        }
    }
}

#[cfg(not(windows))]
fn launch_helper(
    _: &Path,
    _: &Path,
    _: &Release,
    _: &[String],
    _: &str,
    _: bool,
) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        UNSUPPORTED_INSTALL,
    ))
}

fn collect_extracted_files(base: &Path, current: &Path, out: &mut Vec<String>) -> io::Result<()> {
    paths::check_entry(current)?;
    let meta = current.symlink_metadata()?;
    if meta.is_dir() {
        for entry in fs::read_dir(current)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_str().ok_or_else(zip_error)?;
            if !safe_component(name) || protected(name) {
                return Err(zip_error());
            }
            collect_extracted_files(base, &entry.path(), out)?;
        }
    } else if meta.is_file() {
        let rel = current
            .strip_prefix(base)
            .map_err(|_| zip_error())?
            .components()
            .map(|c| c.as_os_str().to_str().ok_or_else(zip_error))
            .collect::<io::Result<Vec<_>>>()?
            .join("/");
        validate_relative_file_path(&rel)?;
        out.push(rel);
    } else {
        return Err(zip_error());
    }
    Ok(())
}

/// Journaled file-level replacement (①, ③, ⑤, ⑥, H3, H4, H5).
#[allow(dead_code)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_staged_files(
    app_dir: &Path,
    work_name: &str,
    data_update_dir: &Path,
    new_version: &str,
    expected_files: &[String],
    log_dir: &str,
) -> io::Result<()> {
    if !valid_work_dir_name(work_name) {
        return Err(invalid("Invalid update work directory name"));
    }
    let _lock = acquire_app_update_lock(app_dir)?;
    paths::check_directory(app_dir)?;
    paths::check_directory(data_update_dir)?;
    let journal_path = data_update_dir.join("journal.json");
    match journal_path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Existing pending update journal found; refusing to overwrite",
            ));
        }
        Err(e) => return Err(e),
    }
    let app = fs::canonicalize(app_dir)?;
    let work = app.join(work_name);
    paths::check_directory(&work)?;
    let extracted = work.join("extracted");
    let backup = work.join("backup");
    paths::check_directory(&extracted)?;
    paths::ensure_directory(&backup)?;
    if fs::read_dir(&backup)?.next().is_some() {
        return Err(invalid("Update backup directory is not empty"));
    }
    check_no_log_dir_collision(&app, log_dir, expected_files)?;

    // H5 / ⑤: exact tree match + record per-file SHA-256 hashes before moving.
    let mut actual_files = Vec::new();
    collect_extracted_files(&extracted, &extracted, &mut actual_files)?;
    actual_files.sort();
    let mut expected_sorted = expected_files.to_vec();
    expected_sorted.sort();
    expected_sorted.dedup();
    if expected_sorted.is_empty() || actual_files != expected_sorted {
        return Err(invalid(
            "Extracted workspace does not match verified ZIP file list",
        ));
    }
    let mut extracted_hashes = HashMap::with_capacity(expected_sorted.len());
    for rel in &expected_sorted {
        extracted_hashes.insert(rel.clone(), sha256_file(&extracted.join(rel))?);
    }

    let mut replaced_files = Vec::new();
    let mut replaced_file_hashes = HashMap::new();
    let mut replaced_new_file_hashes = HashMap::new();
    let mut added_file_hashes = HashMap::new();
    for rel in &expected_sorted {
        let old = app.join(rel);
        if let Some(parent) = old.parent() {
            paths::check_directory(parent)?;
        }
        paths::check_entry(&old)?;
        match old.symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                replaced_file_hashes.insert(rel.clone(), sha256_file(&old)?);
                replaced_new_file_hashes.insert(rel.clone(), extracted_hashes[rel].clone());
                replaced_files.push(rel.clone());
            }
            Ok(_) => {
                return Err(invalid(
                    "Refusing to overwrite non-file entry during file-level update",
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                added_file_hashes.insert(rel.clone(), extracted_hashes[rel].clone());
            }
            Err(e) => return Err(e),
        }
    }

    let removed_file_hashes = collect_legacy_dynamic_qt_removals(&app, &expected_sorted)?;
    let mut removed_sorted: Vec<String> = removed_file_hashes.keys().cloned().collect();
    removed_sorted.sort();
    check_no_log_dir_collision(&app, log_dir, &removed_sorted)?;

    let mut journal = UpdateJournal {
        version: new_version.to_owned(),
        previous_version: CURRENT.to_owned(),
        work_name: work_name.to_owned(),
        phase: "replacing".into(),
        replaced_files: replaced_files.clone(),
        replaced_file_hashes,
        replaced_new_file_hashes,
        boot_attempted: false,
        added_file_hashes,
        removed_file_hashes,
    };
    let initial_journal_bytes = serialize_journal_checked(&journal)?;

    let marker = WorkMarker {
        version: new_version.to_owned(),
        previous_version: CURRENT.to_owned(),
        work_name: work_name.to_owned(),
    };
    atomic_write_json(&work.join("transaction.json"), &marker)?;
    atomic_write_bytes(&journal_path, &initial_journal_bytes)?;

    let replaced_set: HashSet<&str> = replaced_files.iter().map(String::as_str).collect();
    let result: io::Result<()> = (|| {
        for rel in &replaced_files {
            let old = app.join(rel);
            let bak = backup.join(rel);
            if let Some(parent) = bak.parent() {
                paths::ensure_directory(parent)?;
            }
            paths::check_entry(&old)?;
            fs::rename(&old, &bak)?;
        }
        for rel in &removed_sorted {
            let old = app.join(rel);
            let bak = backup.join(rel);
            if let Some(parent) = bak.parent() {
                paths::ensure_directory(parent)?;
            }
            check_ancestors_under(&app, rel)?;
            paths::check_entry(&old)?;
            fs::rename(&old, &bak)?;
        }
        for rel in &expected_sorted {
            let src = extracted.join(rel);
            let dst = app.join(rel);
            if let Some(parent) = dst.parent() {
                paths::ensure_directory(parent)?;
            }
            paths::check_entry(&src)?;
            // ⑤: Verify content hash right before move.
            if sha256_file(&src)? != extracted_hashes[rel] {
                return Err(invalid("Extracted update file changed before move"));
            }
            if !replaced_set.contains(rel.as_str()) {
                paths::check_entry(&dst)?;
                if dst.symlink_metadata().is_ok() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "Unexpected file appeared at added update target path",
                    ));
                }
            }
            fs::rename(&src, &dst)?;
        }
        Ok(())
    })();

    if let Err(error) = result {
        journal.phase = "rollback_required".into();
        let _ = write_journal_atomic(&journal_path, &journal);
        let rollback =
            recover_from_journal_locked(&app, data_update_dir, &journal, &error.to_string());
        if let Err(rb_err) = rollback {
            let _ = write_failed_version(data_update_dir, new_version, &error.to_string());
            return Err(io::Error::other(format!(
                "{error}; rollback incomplete: {rb_err} (journal preserved)"
            )));
        }
        return Err(error);
    }

    journal.phase = "pending_boot".into();
    write_journal_atomic(&journal_path, &journal)?;
    Ok(())
}

#[cfg(windows)]
fn system32() -> io::Result<PathBuf> {
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .ok_or_else(|| invalid("Windows SystemRoot is not available"))?;
    let system = root.join("System32");
    paths::check_directory(&system)?;
    Ok(system)
}

#[cfg(windows)]
fn check_install_target(root: &Path) -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let app = exe
        .parent()
        .ok_or_else(|| invalid("Missing application directory"))?;
    paths::check_directory(app)?;
    let app = fs::canonicalize(app)?;
    if !exe
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("rusty-plumber.exe"))
        || std::env::var_os("LOCALAPPDATA").is_some_and(|local| {
            let cache = PathBuf::from(local).join("RustyPlumber/packages");
            fs::canonicalize(cache)
                .is_ok_and(|cache| strip_prefix_components(&app, &cache, true).is_some())
        })
        || !is_standard_portable_userdata(&app, root)?
    {
        return Err(invalid(
            "This installation cannot safely self-install a Portable ZIP",
        ));
    }
    Ok(app)
}

#[cfg(windows)]
fn launch_helper(
    root: &Path,
    dir: &Path,
    release: &Release,
    files: &[String],
    log_dir: &str,
    relaunch: bool,
) -> io::Result<()> {
    use std::os::windows::process::CommandExt;

    let package = release
        .package
        .as_ref()
        .ok_or_else(|| invalid(NO_PLATFORM_PACKAGE))?;
    let app = check_install_target(root)?;
    check_no_log_dir_collision(&app, log_dir, files)?;
    let removed_files: Vec<String> = collect_legacy_dynamic_qt_removals(&app, files)?
        .into_keys()
        .collect();
    check_no_log_dir_collision(&app, log_dir, &removed_files)?;
    paths::check_entry(&app.join(".update-lock"))?;
    paths::check_entry(&dir.join("last-error.txt"))?;
    paths::check_entry(&dir.join("journal.json"))?;
    let work = tempfile::Builder::new()
        .prefix(".update-")
        .tempdir_in(&app)?;
    let work_name = work
        .path()
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| valid_work_dir_name(n))
        .ok_or_else(|| invalid("Invalid update work directory name"))?
        .to_owned();
    let files_list_path = work.path().join("verified-files.txt");
    {
        let mut f = File::create_new(&files_list_path)?;
        for rel in files {
            writeln!(f, "{rel}")?;
        }
        f.sync_all()?;
    }
    let mut child = Command::new(system32()?.join("WindowsPowerShell/v1.0/powershell.exe"))
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))",
        ])
        .creation_flags(0x00000008 | 0x00000200) // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
        .current_dir(&app)
        .env("RP_UPDATE_WAIT_PID", std::process::id().to_string())
        .env("RP_UPDATE_APP", &app)
        .env("RP_UPDATE_WORK_NAME", &work_name)
        .env("RP_UPDATE_DATA", dir)
        .env("RP_UPDATE_VERSION", &release.version)
        .env("RP_UPDATE_PREV_VERSION", CURRENT)
        .env("RP_UPDATE_SHA256", &package.sha256)
        .env("RP_UPDATE_SIZE", package.size.to_string())
        .env("RP_UPDATE_RELAUNCH", if relaunch { "1" } else { "0" })
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Err(error) = child
        .stdin
        .take()
        .unwrap()
        .write_all(WINDOWS_HELPER.as_bytes())
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    let _ = work.keep();
    Ok(())
}

#[cfg(any(windows, test))]
const WINDOWS_RECOVERY_SCRIPT: &str = r#"$ErrorActionPreference = 'Stop'
$autoBootWork = $env:RP_UPDATE_BOOT_WORK
$pinnedVar = Get-Variable -Name 'pinnedWork' -Scope Script -ValueOnly -ErrorAction SilentlyContinue
$expectedWork = if ($env:RP_UPDATE_EXPECTED_WORK) { $env:RP_UPDATE_EXPECTED_WORK } elseif ($pinnedVar) { [string]$pinnedVar } else { $null }
if ($expectedWork -and $expectedWork -notmatch '^\.update-[A-Za-z0-9._-]{1,56}$') {
    throw 'Invalid expected work directory name.'
}
if ($env:RP_UPDATE_WAIT_PID) {
    $caller = $null
    try {
        $caller = [Diagnostics.Process]::GetProcessById([int]$env:RP_UPDATE_WAIT_PID)
    } catch [ArgumentException] {}
    if ($null -ne $caller) {
        try {
            if ($autoBootWork) {
                # Stay armed across settings/account dialogs, but stop once the GUI confirms.
                $pendingJournal = Join-Path $env:RP_UPDATE_DATA 'journal.json'
                while (!$caller.WaitForExit(1000)) {
                    if (![IO.File]::Exists($pendingJournal)) { exit 0 }
                }
            } elseif (!$caller.WaitForExit(30000)) {
                throw 'Timed out waiting for Rusty Plumber process to exit.'
            }
        } finally { $caller.Dispose() }
    }
}
function Check-Entry([string] $path) {
    if ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint) {
        throw "Symbolic link or reparse point in update path: $path"
    }
}
function Probe-FileState([string] $path) {
    try {
        $attr = [IO.File]::GetAttributes($path)
        if ($attr -band [IO.FileAttributes]::ReparsePoint) {
            throw "Symbolic link or reparse point in update path: $path"
        }
        if ($attr -band [IO.FileAttributes]::Directory) { return 'dir' }
        return 'file'
    } catch [IO.FileNotFoundException] {
        return 'missing'
    } catch [IO.DirectoryNotFoundException] {
        return 'missing'
    }
}
function Sha256-File([string] $path) {
    Check-Entry $path
    $fs = [IO.File]::Open($path, 'Open', 'Read', 'Read')
    try {
        $h = [Security.Cryptography.SHA256]::Create()
        try {
            return [BitConverter]::ToString($h.ComputeHash($fs)).Replace('-', '').ToLowerInvariant()
        } finally { $h.Dispose() }
    } finally { $fs.Dispose() }
}
function Check-RelPath([string] $rel) {
    if (!$rel -or $rel.StartsWith('/') -or $rel.EndsWith('/') -or $rel -match '[\\:\x00*?"<>|~]') {
        throw "Invalid relative path in journal: $rel"
    }
    foreach ($part in $rel.Split('/')) {
        if (!$part -or $part -eq '.' -or $part -eq '..' -or $part.Length -gt 255 -or $part.EndsWith('.') -or $part.EndsWith(' ') -or
            $part -ieq 'userdata' -or $part -ilike '.update-*') {
            throw "Protected or invalid path component in journal: $rel"
        }
        if ($part -match '[\x00-\x1f\x7f]') {
            throw "Control character in journal path: $rel"
        }
        $stem = ($part.Split('.')[0]).TrimEnd().ToUpperInvariant()
        if ($stem -match '^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])$') {
            throw "Reserved Windows device name in journal: $rel"
        }
    }
}
function Check-Ancestors([string] $root, [string] $rel) {
    $cur = $root
    $parts = $rel.Split('/')
    for ($i = 0; $i -lt $parts.Length - 1; $i++) {
        $cur = [IO.Path]::Combine($cur, $parts[$i])
        if ([IO.Directory]::Exists($cur)) {
            Check-Entry $cur
        } elseif ([IO.File]::Exists($cur)) {
            throw "Expected directory in ancestor path: $cur"
        }
    }
}
function Write-FileAtomic([string] $path, [string] $content) {
    $parent = [IO.Path]::GetDirectoryName($path)
    $tmp = [IO.Path]::Combine($parent, '.tmp-' + [Guid]::NewGuid().ToString('N'))
    $utf8 = New-Object Text.UTF8Encoding($false)
    [IO.File]::WriteAllText($tmp, $content, $utf8)
    if ([IO.File]::Exists($path)) {
        Check-Entry $path
        [IO.File]::Replace($tmp, $path, [NullString]::Value)
    } else {
        [IO.File]::Move($tmp, $path)
    }
}
$data = if ($env:RP_UPDATE_DATA) {
    $env:RP_UPDATE_DATA
} elseif ($MyInvocation.MyCommand.Path) {
    Split-Path -Parent $MyInvocation.MyCommand.Path
} else {
    throw 'Cannot determine update data directory.'
}
$dataDir = Split-Path -Parent $data
$userdataDir = Split-Path -Parent $dataDir
$app = Split-Path -Parent $userdataDir
if ((Split-Path -Leaf $data) -ine 'update' -or
    (Split-Path -Leaf $dataDir) -ine 'data' -or
    (Split-Path -Leaf $userdataDir) -ine 'userdata' -or
    !$app -or ![IO.Directory]::Exists($app)) {
    throw 'recover-update.ps1 must reside inside <app>\userdata\data\update.'
}
Check-Entry $app
Check-Entry $userdataDir
Check-Entry $dataDir
Check-Entry $data
$lockPath = Join-Path $app '.update-lock'
if ((Probe-FileState $lockPath) -eq 'dir') { throw 'Update lock path is a directory.' }
$lock = $null
for ($i = 0; $null -eq $lock; $i++) {
    try {
        $lock = [IO.File]::Open($lockPath, 'OpenOrCreate', 'ReadWrite', 'None')
    } catch [IO.IOException] {
        if (!$autoBootWork -or $i -ge 20) { throw }
        Start-Sleep -Milliseconds 100
    }
}
$noJournal = $false
$matchedAutoBoot = $false
try {
    $journalFile = Join-Path $data 'journal.json'
    $jState = Probe-FileState $journalFile
    if ($jState -eq 'missing') {
        Write-Host 'No pending update journal.'
        $noJournal = $true
    } else {
        if ($jState -ne 'file') { throw 'Update journal path is not a regular file.' }
        if ((Get-Item -LiteralPath $journalFile).Length -gt 4194304) { throw 'Update journal exceeds size limit.' }
        $j = Get-Content -LiteralPath $journalFile -Raw | ConvertFrom-Json
        if ($null -eq $j -or !($j -is [pscustomobject])) { throw 'Update journal must be a JSON object.' }
        $jProps = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::Ordinal)
        foreach ($jp in $j.PSObject.Properties) { [void]$jProps.Add([string]$jp.Name) }
        $requiredProps = @('version', 'previous_version', 'work_name', 'phase', 'replaced_files', 'replaced_file_hashes', 'added_file_hashes')
        foreach ($req in $requiredProps) {
            if (!$jProps.Contains($req)) { throw "Missing required journal field: $req" }
        }
        $allowedProps = @('version', 'previous_version', 'work_name', 'phase', 'replaced_files', 'replaced_file_hashes', 'replaced_new_file_hashes', 'boot_attempted', 'added_file_hashes', 'removed_file_hashes')
        foreach ($pn in $jProps) {
            if ($allowedProps -cnotcontains $pn) { throw "Unknown journal field: $pn" }
        }
        if (!($j.work_name -is [string]) -or !($j.version -is [string]) -or !($j.previous_version -is [string]) -or !($j.phase -is [string])) {
            throw 'Invalid scalar field type in journal.'
        }
        if ($jProps.Contains('boot_attempted') -and !($j.boot_attempted -is [bool])) {
            throw 'Invalid boot_attempted field in journal.'
        }
        if ($autoBootWork) {
            if ($j.work_name -cne $autoBootWork -or $j.phase -cne 'pending_boot' -or !$jProps.Contains('boot_attempted') -or $j.boot_attempted -ne $true) { exit 0 }
            $matchedAutoBoot = $true
        }
        if ($expectedWork -and $j.work_name -cne $expectedWork) {
            throw 'Update journal work_name does not match expected transaction.'
        }
        if (!$j.work_name -or $j.work_name -notmatch '^\.update-[A-Za-z0-9._-]{1,56}$') { throw 'Invalid work_name in journal.' }
        if (!$j.version -or $j.version -notmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') { throw 'Invalid version in journal.' }
        if (!$j.previous_version -or $j.previous_version -notmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') { throw 'Invalid previous_version in journal.' }
        if (@('replacing', 'verifying', 'rollback_required', 'pending_boot') -cnotcontains $j.phase) { throw 'Invalid phase in journal.' }
        if ($null -eq $j.added_file_hashes -or !($j.added_file_hashes -is [pscustomobject])) {
            throw 'Invalid added_file_hashes in journal.'
        }
        $addedProps = @($j.added_file_hashes.PSObject.Properties)
        if ($null -eq $j.replaced_files -or !($j.replaced_files -is [System.Collections.IList])) {
            throw 'Invalid replaced_files in journal.'
        }
        $replacedList = @($j.replaced_files)
        foreach ($relItem in $replacedList) {
            if (!($relItem -is [string])) { throw 'Invalid replaced_files entry type in journal.' }
        }
        if ($null -eq $j.replaced_file_hashes -or !($j.replaced_file_hashes -is [pscustomobject])) {
            throw 'Invalid replaced_file_hashes in journal.'
        }
        $replacedHashes = @{}
        foreach ($rp in $j.replaced_file_hashes.PSObject.Properties) {
            $rk = [string]$rp.Name
            Check-RelPath $rk
            if (!($rp.Value -is [string])) { throw "Invalid original SHA-256 hash type in journal: $rk" }
            if ($replacedHashes.ContainsKey($rk)) { throw "Duplicate original SHA-256 hash key in journal: $rk" }
            $replacedHashes[$rk] = $rp.Value.ToLowerInvariant()
        }
        $removedHashes = @{}
        $legacyAllow = @('Qt6Core.dll','Qt6Gui.dll','Qt6Widgets.dll','Qt6OpenGL.dll','Qt6OpenGLWidgets.dll','platforms/qwindows.dll','translations/qtbase_ko.qm','qt.conf')
        if ($jProps.Contains('removed_file_hashes')) {
            if ($null -eq $j.removed_file_hashes -or !($j.removed_file_hashes -is [pscustomobject])) {
                throw 'Invalid removed_file_hashes in journal.'
            }
            foreach ($rp in $j.removed_file_hashes.PSObject.Properties) {
                $rk = [string]$rp.Name
                Check-RelPath $rk
                if ($legacyAllow -cnotcontains $rk) { throw "Disallowed removed file entry in journal: $rk" }
                if (!($rp.Value -is [string]) -or $removedHashes.ContainsKey($rk) -or !($rp.Value -match '^[0-9a-fA-F]{64}$')) {
                    throw "Invalid removed SHA-256 hash in journal: $rk"
                }
                $removedHashes[$rk] = $rp.Value.ToLowerInvariant()
            }
        }
        if ($addedProps.Count -eq 0 -and $replacedList.Count -eq 0 -and $removedHashes.Count -eq 0) {
            throw 'Update journal contains no file entries.'
        }
        if (($addedProps.Count + $replacedList.Count + $removedHashes.Count) -gt 8192) {
            throw 'Update journal exceeds maximum file count.'
        }
        if ($replacedHashes.Count -ne $replacedList.Count) {
            throw 'Missing or mismatched original SHA-256 hashes for replaced files in journal.'
        }
        $seen = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::OrdinalIgnoreCase)
        foreach ($rel in $replacedList) {
            $relStr = [string]$rel
            Check-RelPath $relStr
            if (!$seen.Add($relStr)) { throw "Duplicate file entry in journal: $relStr" }
            if (!$replacedHashes.ContainsKey($relStr) -or !($replacedHashes[$relStr] -match '^[0-9a-f]{64}$')) {
                throw "Missing or invalid original SHA-256 hash in journal: $relStr"
            }
        }
        $replacedNewHashes = @{}
        if ($jProps.Contains('replaced_new_file_hashes')) {
            if ($null -eq $j.replaced_new_file_hashes -or !($j.replaced_new_file_hashes -is [pscustomobject])) {
                throw 'Invalid replaced_new_file_hashes in journal.'
            }
            foreach ($rp in $j.replaced_new_file_hashes.PSObject.Properties) {
                $rk = [string]$rp.Name
                if (!($rp.Value -is [string]) -or $replacedNewHashes.ContainsKey($rk) -or !$replacedHashes.ContainsKey($rk) -or
                    !($rp.Value -match '^[0-9a-fA-F]{64}$')) {
                    throw "Invalid new SHA-256 hash in journal: $rk"
                }
                $replacedNewHashes[$rk] = $rp.Value.ToLowerInvariant()
            }
            if ($replacedNewHashes.Count -ne 0 -and $replacedNewHashes.Count -ne $replacedList.Count) {
                throw 'Missing new SHA-256 hashes for replaced files.'
            }
        }
        foreach ($p in $addedProps) {
            Check-RelPath ([string]$p.Name)
            if (!($p.Value -is [string]) -or !($p.Value -match '^[0-9a-fA-F]{64}$')) { throw "Invalid SHA-256 hash in journal: $($p.Name)" }
            if (!$seen.Add([string]$p.Name)) { throw "Conflicting file entry in journal: $($p.Name)" }
        }
        foreach ($rk in @($removedHashes.Keys)) {
            if (!$seen.Add($rk)) { throw "Conflicting file entry in journal: $rk" }
        }
        $work = Join-Path $app $j.work_name
        if (![IO.Directory]::Exists($work)) { throw 'Update work directory is missing.' }
        Check-Entry $work
        $markerFile = Join-Path $work 'transaction.json'
        if (![IO.File]::Exists($markerFile)) { throw 'Update ownership marker is missing.' }
        Check-Entry $markerFile
        $marker = Get-Content -LiteralPath $markerFile -Raw | ConvertFrom-Json
        if ($null -eq $marker -or !($marker -is [pscustomobject]) -or
            !($marker.work_name -is [string]) -or !($marker.version -is [string]) -or !($marker.previous_version -is [string]) -or
            $marker.work_name -cne $j.work_name -or $marker.version -cne $j.version -or $marker.previous_version -cne $j.previous_version) {
            throw 'Update ownership marker mismatch.'
        }
        $backup = Join-Path $work 'backup'
        if (![IO.Directory]::Exists($backup)) { throw 'Update backup directory is missing.' }
        Check-Entry $backup
        if ($j.phase -ne 'rollback_required') {
            $addedMap = [ordered]@{}
            foreach ($p in $addedProps) {
                $addedMap[[string]$p.Name] = ([string]$p.Value).ToLowerInvariant()
            }
            $updatedJournal = [ordered]@{
                version = [string]$j.version
                previous_version = [string]$j.previous_version
                work_name = [string]$j.work_name
                phase = 'rollback_required'
                replaced_files = @($replacedList)
                replaced_file_hashes = $replacedHashes
                added_file_hashes = $addedMap
            }
            if ($replacedNewHashes.Count -gt 0) { $updatedJournal.replaced_new_file_hashes = $replacedNewHashes }
            if ($removedHashes.Count -gt 0) { $updatedJournal.removed_file_hashes = $removedHashes }
            $updatedJson = $updatedJournal | ConvertTo-Json -Depth 4 -Compress
            if ([Text.Encoding]::UTF8.GetByteCount($updatedJson) -gt 4194304) {
                throw 'Update journal exceeds size limit.'
            }
            Write-FileAtomic $journalFile $updatedJson
        }
        $preserved = $null
        foreach ($p in $addedProps) {
            $rel = [string]$p.Name
            Check-Ancestors $app $rel
            $dst = Join-Path $app ($rel.Replace('/', [IO.Path]::DirectorySeparatorChar))
            $dstState = Probe-FileState $dst
            if ($dstState -eq 'dir') { throw "Unexpected directory at added file target: $rel" }
            if ($dstState -eq 'file') {
                $actual = Sha256-File $dst
                if ($actual -ne [string]$p.Value) {
                    if (!$preserved) { $preserved = "Changed added file preserved: $rel" }
                    continue
                }
                [IO.File]::Delete($dst)
            }
        }
        foreach ($relObj in $replacedList) {
            $rel = [string]$relObj
            Check-Ancestors $backup $rel
            Check-Ancestors $app $rel
            $nat = $rel.Replace('/', [IO.Path]::DirectorySeparatorChar)
            $bak = Join-Path $backup $nat
            $dst = Join-Path $app $nat
            $bakState = Probe-FileState $bak
            if ($bakState -eq 'dir') { throw "Unexpected directory in backup: $rel" }
            if ($bakState -eq 'file') {
                if (!$replacedHashes.ContainsKey($rel) -or (Sha256-File $bak) -ne $replacedHashes[$rel]) {
                    throw "Backup file SHA-256 does not match original hash: $rel"
                }
                [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst)) | Out-Null
                Check-Ancestors $app $rel
                $dstState = Probe-FileState $dst
                if ($dstState -eq 'dir') { throw "Unexpected directory at target: $rel" }
                if ($dstState -eq 'file') {
                    $actual = Sha256-File $dst
                    if ($actual -eq $replacedHashes[$rel]) { continue }
                    if (!$replacedNewHashes.ContainsKey($rel) -or $actual -ne $replacedNewHashes[$rel]) {
                        if (!$preserved) { $preserved = "Changed or unverifiable replaced file preserved: $rel" }
                        continue
                    }
                    [IO.File]::Delete($dst)
                }
                [IO.File]::Move($bak, $dst)
            } else {
                $dstState = Probe-FileState $dst
                if ($dstState -ne 'file') {
                    throw "Missing both backup and target file during recovery: $rel"
                }
                if (!$replacedHashes.ContainsKey($rel)) {
                    throw "Backup missing and no original SHA-256 hash recorded to verify target: $rel"
                }
                if ((Sha256-File $dst) -ne $replacedHashes[$rel]) {
                    throw "Backup missing and target file does not match original SHA-256: $rel"
                }
            }
        }
        foreach ($rel in @($removedHashes.Keys | Sort-Object)) {
            Check-Ancestors $backup $rel
            Check-Ancestors $app $rel
            $nat = $rel.Replace('/', [IO.Path]::DirectorySeparatorChar)
            $bak = Join-Path $backup $nat
            $dst = Join-Path $app $nat
            $bakState = Probe-FileState $bak
            if ($bakState -eq 'dir') { throw "Unexpected directory in backup: $rel" }
            if ($bakState -eq 'file') {
                if ((Sha256-File $bak) -ne $removedHashes[$rel]) {
                    throw "Backup removed file SHA-256 does not match original hash: $rel"
                }
                [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst)) | Out-Null
                Check-Ancestors $app $rel
                $dstState = Probe-FileState $dst
                if ($dstState -eq 'dir') { throw "Unexpected directory at removed restore target: $rel" }
                if ($dstState -eq 'file') {
                    if ((Sha256-File $dst) -eq $removedHashes[$rel]) { continue }
                    if (!$preserved) { $preserved = "Unexpected file preserved at removed path: $rel" }
                    continue
                }
                [IO.File]::Move($bak, $dst)
            } else {
                $dstState = Probe-FileState $dst
                if ($dstState -ne 'file' -or (Sha256-File $dst) -ne $removedHashes[$rel]) {
                    throw "Backup removed file missing and original file could not be verified: $rel"
                }
            }
        }
        if ($preserved) { throw $preserved }
        $reason = if ($autoBootWork) {
            "Recovered previous version after unconfirmed GUI startup of v$($j.version)."
        } else {
            "Manually recovered previous version via recover-update.ps1 after failed update to v$($j.version)."
        }
        $failedObj = [ordered]@{ version = [string]$j.version; reason = $reason } | ConvertTo-Json -Compress
        if ([Text.Encoding]::UTF8.GetByteCount($failedObj) -gt 4096) { throw 'Failed update record exceeds size limit.' }
        Write-FileAtomic (Join-Path $data 'failed-version.json') $failedObj
        try {
            Write-FileAtomic (Join-Path $data 'last-error.txt') $reason
        } catch {}
        Check-Entry $journalFile
        [IO.File]::Delete($journalFile)
        $matchedAutoBoot = $false
        try {
            $stage = Join-Path $data 'staged'
            if ([IO.Directory]::Exists($stage)) {
                Check-Entry $stage
                [IO.Directory]::Delete($stage, $true)
            }
        } catch {}
        if ([IO.Directory]::Exists($work)) {
            Check-Entry $work
            [IO.Directory]::Delete($work, $true)
        }
        Write-Host 'Recovered previous version successfully.'
    }
} catch {
    if ($matchedAutoBoot) {
        try {
            $reason = 'Update recovery was incomplete: ' + $_.Exception.Message + ' (journal preserved for manual recovery)'
            $shortReason = [regex]::Match($reason, '(?s)^(?:[\uD800-\uDBFF][\uDC00-\uDFFF]|.){0,512}').Value
            Write-FileAtomic (Join-Path $data 'last-error.txt') $shortReason
        } catch {}
    }
    throw
} finally { $lock.Dispose() }
if ($noJournal) { exit 0 }"#;

#[cfg(any(windows, test))]
const WINDOWS_HELPER: &str = r#"
$ErrorActionPreference = 'Stop'
$app = $env:RP_UPDATE_APP
$workName = $env:RP_UPDATE_WORK_NAME
$data = $env:RP_UPDATE_DATA
$newVersion = $env:RP_UPDATE_VERSION
$prevVersion = $env:RP_UPDATE_PREV_VERSION
if (!$workName -or $workName -notmatch '^\.update-[A-Za-z0-9._-]{1,56}$') {
    throw 'Invalid update work directory name.'
}
$work = [IO.Path]::Combine($app, $workName)
$stage = [IO.Path]::Combine($data, 'staged')
$backup = [IO.Path]::Combine($work, 'backup')
$extract = [IO.Path]::Combine($work, 'extracted')
$errorFile = [IO.Path]::Combine($data, 'last-error.txt')
$journalFile = [IO.Path]::Combine($data, 'journal.json')
$failedFile = [IO.Path]::Combine($data, 'failed-version.json')
$recoverScriptFile = [IO.Path]::Combine($data, 'recover-update.ps1')
$verifiedListFile = [IO.Path]::Combine($work, 'verified-files.txt')
$markerFile = [IO.Path]::Combine($work, 'transaction.json')
$replacedFiles = New-Object 'System.Collections.Generic.List[string]'
$replacedFileHashes = @{}
$replacedNewFileHashes = @{}
$addedFileHashes = @{}
$removedFileHashes = @{}
$extractedHashes = @{}
$lock = $null
$lockAcquired = $false
$replaceStarted = $false
$abortUntouched = $true

function Check-Entry([string] $path) {
    if ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint) {
        throw 'Symbolic link or reparse point in update path.'
    }
}
function Probe-FileState([string] $path) {
    try {
        $attr = [IO.File]::GetAttributes($path)
        if ($attr -band [IO.FileAttributes]::ReparsePoint) {
            throw "Symbolic link or reparse point in update path: $path"
        }
        if ($attr -band [IO.FileAttributes]::Directory) { return 'dir' }
        return 'file'
    } catch [IO.FileNotFoundException] {
        return 'missing'
    } catch [IO.DirectoryNotFoundException] {
        return 'missing'
    }
}
function Check-Ancestors([string] $root, [string] $rel) {
    $cur = $root
    $parts = $rel.Split('/')
    for ($i = 0; $i -lt $parts.Length - 1; $i++) {
        $part = $parts[$i]
        if (!$part -or $part -ieq 'userdata' -or $part -ilike '.update-*') {
            throw 'Protected path component.'
        }
        $cur = [IO.Path]::Combine($cur, $part)
        if ([IO.Directory]::Exists($cur)) { Check-Entry $cur }
    }
}
function Sha256-File([string] $path) {
    Check-Entry $path
    $fs = [IO.File]::Open($path, 'Open', 'Read', 'Read')
    try {
        $h = [Security.Cryptography.SHA256]::Create()
        try {
            return [BitConverter]::ToString($h.ComputeHash($fs)).Replace('-', '').ToLowerInvariant()
        } finally { $h.Dispose() }
    } finally { $fs.Dispose() }
}
function Restrict-OwnerOnly([string] $dirPath) {
    $acl = New-Object Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true, $false)
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
    $rule = New-Object Security.AccessControl.FileSystemAccessRule(
        $sid,
        [Security.AccessControl.FileSystemRights]::FullControl,
        [Security.AccessControl.InheritanceFlags]'ContainerInherit,ObjectInherit',
        [Security.AccessControl.PropagationFlags]::None,
        [Security.AccessControl.AccessControlType]::Allow
    )
    $acl.AddAccessRule($rule)
    [IO.Directory]::SetAccessControl($dirPath, $acl)
}
function Write-FileAtomic([string] $path, [string] $content) {
    $parent = [IO.Path]::GetDirectoryName($path)
    $tmp = [IO.Path]::Combine($parent, '.tmp-' + [Guid]::NewGuid().ToString('N'))
    $utf8 = New-Object Text.UTF8Encoding($false)
    [IO.File]::WriteAllText($tmp, $content, $utf8)
    if ([IO.File]::Exists($path)) {
        Check-Entry $path
        [IO.File]::Replace($tmp, $path, [NullString]::Value)
    } else {
        [IO.File]::Move($tmp, $path)
    }
}
function Serialize-Journal([string] $phase) {
    $obj = [ordered]@{
        version = $newVersion
        previous_version = $prevVersion
        work_name = $workName
        phase = $phase
        replaced_files = @($replacedFiles)
        replaced_file_hashes = $replacedFileHashes
        replaced_new_file_hashes = $replacedNewFileHashes
        added_file_hashes = $addedFileHashes
    }
    if ($removedFileHashes.Count -gt 0) { $obj.removed_file_hashes = $removedFileHashes }
    $json = $obj | ConvertTo-Json -Depth 4 -Compress
    $limit = if ($phase -eq 'rollback_required') { 4194304 } else { 4194304 - 256 }
    if ([Text.Encoding]::UTF8.GetByteCount($json) -gt $limit) {
        throw 'Update journal exceeds size limit.'
    }
    return $json
}
function Write-Journal([string] $phase) {
    Write-FileAtomic $journalFile (Serialize-Journal $phase)
}
function Write-TransactionMarker() {
    $marker = [ordered]@{
        version = $newVersion
        previous_version = $prevVersion
        work_name = $workName
    }
    Write-FileAtomic $markerFile ($marker | ConvertTo-Json -Depth 2)
}
function Write-RecoveryScript() {
    $header = "`$pinnedWork = '$workName'`n"
    $script = @'
$ErrorActionPreference = 'Stop'
$autoBootWork = $env:RP_UPDATE_BOOT_WORK
$pinnedVar = Get-Variable -Name 'pinnedWork' -Scope Script -ValueOnly -ErrorAction SilentlyContinue
$expectedWork = if ($env:RP_UPDATE_EXPECTED_WORK) { $env:RP_UPDATE_EXPECTED_WORK } elseif ($pinnedVar) { [string]$pinnedVar } else { $null }
if ($expectedWork -and $expectedWork -notmatch '^\.update-[A-Za-z0-9._-]{1,56}$') {
    throw 'Invalid expected work directory name.'
}
if ($env:RP_UPDATE_WAIT_PID) {
    $caller = $null
    try {
        $caller = [Diagnostics.Process]::GetProcessById([int]$env:RP_UPDATE_WAIT_PID)
    } catch [ArgumentException] {}
    if ($null -ne $caller) {
        try {
            if ($autoBootWork) {
                # Stay armed across settings/account dialogs, but stop once the GUI confirms.
                $pendingJournal = Join-Path $env:RP_UPDATE_DATA 'journal.json'
                while (!$caller.WaitForExit(1000)) {
                    if (![IO.File]::Exists($pendingJournal)) { exit 0 }
                }
            } elseif (!$caller.WaitForExit(30000)) {
                throw 'Timed out waiting for Rusty Plumber process to exit.'
            }
        } finally { $caller.Dispose() }
    }
}
function Check-Entry([string] $path) {
    if ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint) {
        throw "Symbolic link or reparse point in update path: $path"
    }
}
function Probe-FileState([string] $path) {
    try {
        $attr = [IO.File]::GetAttributes($path)
        if ($attr -band [IO.FileAttributes]::ReparsePoint) {
            throw "Symbolic link or reparse point in update path: $path"
        }
        if ($attr -band [IO.FileAttributes]::Directory) { return 'dir' }
        return 'file'
    } catch [IO.FileNotFoundException] {
        return 'missing'
    } catch [IO.DirectoryNotFoundException] {
        return 'missing'
    }
}
function Sha256-File([string] $path) {
    Check-Entry $path
    $fs = [IO.File]::Open($path, 'Open', 'Read', 'Read')
    try {
        $h = [Security.Cryptography.SHA256]::Create()
        try {
            return [BitConverter]::ToString($h.ComputeHash($fs)).Replace('-', '').ToLowerInvariant()
        } finally { $h.Dispose() }
    } finally { $fs.Dispose() }
}
function Check-RelPath([string] $rel) {
    if (!$rel -or $rel.StartsWith('/') -or $rel.EndsWith('/') -or $rel -match '[\\:\x00*?"<>|~]') {
        throw "Invalid relative path in journal: $rel"
    }
    foreach ($part in $rel.Split('/')) {
        if (!$part -or $part -eq '.' -or $part -eq '..' -or $part.Length -gt 255 -or $part.EndsWith('.') -or $part.EndsWith(' ') -or
            $part -ieq 'userdata' -or $part -ilike '.update-*') {
            throw "Protected or invalid path component in journal: $rel"
        }
        if ($part -match '[\x00-\x1f\x7f]') {
            throw "Control character in journal path: $rel"
        }
        $stem = ($part.Split('.')[0]).TrimEnd().ToUpperInvariant()
        if ($stem -match '^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])$') {
            throw "Reserved Windows device name in journal: $rel"
        }
    }
}
function Check-Ancestors([string] $root, [string] $rel) {
    $cur = $root
    $parts = $rel.Split('/')
    for ($i = 0; $i -lt $parts.Length - 1; $i++) {
        $cur = [IO.Path]::Combine($cur, $parts[$i])
        if ([IO.Directory]::Exists($cur)) {
            Check-Entry $cur
        } elseif ([IO.File]::Exists($cur)) {
            throw "Expected directory in ancestor path: $cur"
        }
    }
}
function Write-FileAtomic([string] $path, [string] $content) {
    $parent = [IO.Path]::GetDirectoryName($path)
    $tmp = [IO.Path]::Combine($parent, '.tmp-' + [Guid]::NewGuid().ToString('N'))
    $utf8 = New-Object Text.UTF8Encoding($false)
    [IO.File]::WriteAllText($tmp, $content, $utf8)
    if ([IO.File]::Exists($path)) {
        Check-Entry $path
        [IO.File]::Replace($tmp, $path, [NullString]::Value)
    } else {
        [IO.File]::Move($tmp, $path)
    }
}
$data = if ($env:RP_UPDATE_DATA) {
    $env:RP_UPDATE_DATA
} elseif ($MyInvocation.MyCommand.Path) {
    Split-Path -Parent $MyInvocation.MyCommand.Path
} else {
    throw 'Cannot determine update data directory.'
}
$dataDir = Split-Path -Parent $data
$userdataDir = Split-Path -Parent $dataDir
$app = Split-Path -Parent $userdataDir
if ((Split-Path -Leaf $data) -ine 'update' -or
    (Split-Path -Leaf $dataDir) -ine 'data' -or
    (Split-Path -Leaf $userdataDir) -ine 'userdata' -or
    !$app -or ![IO.Directory]::Exists($app)) {
    throw 'recover-update.ps1 must reside inside <app>\userdata\data\update.'
}
Check-Entry $app
Check-Entry $userdataDir
Check-Entry $dataDir
Check-Entry $data
$lockPath = Join-Path $app '.update-lock'
if ((Probe-FileState $lockPath) -eq 'dir') { throw 'Update lock path is a directory.' }
$lock = $null
for ($i = 0; $null -eq $lock; $i++) {
    try {
        $lock = [IO.File]::Open($lockPath, 'OpenOrCreate', 'ReadWrite', 'None')
    } catch [IO.IOException] {
        if (!$autoBootWork -or $i -ge 20) { throw }
        Start-Sleep -Milliseconds 100
    }
}
$noJournal = $false
$matchedAutoBoot = $false
try {
    $journalFile = Join-Path $data 'journal.json'
    $jState = Probe-FileState $journalFile
    if ($jState -eq 'missing') {
        Write-Host 'No pending update journal.'
        $noJournal = $true
    } else {
        if ($jState -ne 'file') { throw 'Update journal path is not a regular file.' }
        if ((Get-Item -LiteralPath $journalFile).Length -gt 4194304) { throw 'Update journal exceeds size limit.' }
        $j = Get-Content -LiteralPath $journalFile -Raw | ConvertFrom-Json
        if ($null -eq $j -or !($j -is [pscustomobject])) { throw 'Update journal must be a JSON object.' }
        $jProps = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::Ordinal)
        foreach ($jp in $j.PSObject.Properties) { [void]$jProps.Add([string]$jp.Name) }
        $requiredProps = @('version', 'previous_version', 'work_name', 'phase', 'replaced_files', 'replaced_file_hashes', 'added_file_hashes')
        foreach ($req in $requiredProps) {
            if (!$jProps.Contains($req)) { throw "Missing required journal field: $req" }
        }
        $allowedProps = @('version', 'previous_version', 'work_name', 'phase', 'replaced_files', 'replaced_file_hashes', 'replaced_new_file_hashes', 'boot_attempted', 'added_file_hashes', 'removed_file_hashes')
        foreach ($pn in $jProps) {
            if ($allowedProps -cnotcontains $pn) { throw "Unknown journal field: $pn" }
        }
        if (!($j.work_name -is [string]) -or !($j.version -is [string]) -or !($j.previous_version -is [string]) -or !($j.phase -is [string])) {
            throw 'Invalid scalar field type in journal.'
        }
        if ($jProps.Contains('boot_attempted') -and !($j.boot_attempted -is [bool])) {
            throw 'Invalid boot_attempted field in journal.'
        }
        if ($autoBootWork) {
            if ($j.work_name -cne $autoBootWork -or $j.phase -cne 'pending_boot' -or !$jProps.Contains('boot_attempted') -or $j.boot_attempted -ne $true) { exit 0 }
            $matchedAutoBoot = $true
        }
        if ($expectedWork -and $j.work_name -cne $expectedWork) {
            throw 'Update journal work_name does not match expected transaction.'
        }
        if (!$j.work_name -or $j.work_name -notmatch '^\.update-[A-Za-z0-9._-]{1,56}$') { throw 'Invalid work_name in journal.' }
        if (!$j.version -or $j.version -notmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') { throw 'Invalid version in journal.' }
        if (!$j.previous_version -or $j.previous_version -notmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') { throw 'Invalid previous_version in journal.' }
        if (@('replacing', 'verifying', 'rollback_required', 'pending_boot') -cnotcontains $j.phase) { throw 'Invalid phase in journal.' }
        if ($null -eq $j.added_file_hashes -or !($j.added_file_hashes -is [pscustomobject])) {
            throw 'Invalid added_file_hashes in journal.'
        }
        $addedProps = @($j.added_file_hashes.PSObject.Properties)
        if ($null -eq $j.replaced_files -or !($j.replaced_files -is [System.Collections.IList])) {
            throw 'Invalid replaced_files in journal.'
        }
        $replacedList = @($j.replaced_files)
        foreach ($relItem in $replacedList) {
            if (!($relItem -is [string])) { throw 'Invalid replaced_files entry type in journal.' }
        }
        if ($null -eq $j.replaced_file_hashes -or !($j.replaced_file_hashes -is [pscustomobject])) {
            throw 'Invalid replaced_file_hashes in journal.'
        }
        $replacedHashes = @{}
        foreach ($rp in $j.replaced_file_hashes.PSObject.Properties) {
            $rk = [string]$rp.Name
            Check-RelPath $rk
            if (!($rp.Value -is [string])) { throw "Invalid original SHA-256 hash type in journal: $rk" }
            if ($replacedHashes.ContainsKey($rk)) { throw "Duplicate original SHA-256 hash key in journal: $rk" }
            $replacedHashes[$rk] = $rp.Value.ToLowerInvariant()
        }
        $removedHashes = @{}
        $legacyAllow = @('Qt6Core.dll','Qt6Gui.dll','Qt6Widgets.dll','Qt6OpenGL.dll','Qt6OpenGLWidgets.dll','platforms/qwindows.dll','translations/qtbase_ko.qm','qt.conf')
        if ($jProps.Contains('removed_file_hashes')) {
            if ($null -eq $j.removed_file_hashes -or !($j.removed_file_hashes -is [pscustomobject])) {
                throw 'Invalid removed_file_hashes in journal.'
            }
            foreach ($rp in $j.removed_file_hashes.PSObject.Properties) {
                $rk = [string]$rp.Name
                Check-RelPath $rk
                if ($legacyAllow -cnotcontains $rk) { throw "Disallowed removed file entry in journal: $rk" }
                if (!($rp.Value -is [string]) -or $removedHashes.ContainsKey($rk) -or !($rp.Value -match '^[0-9a-fA-F]{64}$')) {
                    throw "Invalid removed SHA-256 hash in journal: $rk"
                }
                $removedHashes[$rk] = $rp.Value.ToLowerInvariant()
            }
        }
        if ($addedProps.Count -eq 0 -and $replacedList.Count -eq 0 -and $removedHashes.Count -eq 0) {
            throw 'Update journal contains no file entries.'
        }
        if (($addedProps.Count + $replacedList.Count + $removedHashes.Count) -gt 8192) {
            throw 'Update journal exceeds maximum file count.'
        }
        if ($replacedHashes.Count -ne $replacedList.Count) {
            throw 'Missing or mismatched original SHA-256 hashes for replaced files in journal.'
        }
        $seen = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::OrdinalIgnoreCase)
        foreach ($rel in $replacedList) {
            $relStr = [string]$rel
            Check-RelPath $relStr
            if (!$seen.Add($relStr)) { throw "Duplicate file entry in journal: $relStr" }
            if (!$replacedHashes.ContainsKey($relStr) -or !($replacedHashes[$relStr] -match '^[0-9a-f]{64}$')) {
                throw "Missing or invalid original SHA-256 hash in journal: $relStr"
            }
        }
        $replacedNewHashes = @{}
        if ($jProps.Contains('replaced_new_file_hashes')) {
            if ($null -eq $j.replaced_new_file_hashes -or !($j.replaced_new_file_hashes -is [pscustomobject])) {
                throw 'Invalid replaced_new_file_hashes in journal.'
            }
            foreach ($rp in $j.replaced_new_file_hashes.PSObject.Properties) {
                $rk = [string]$rp.Name
                if (!($rp.Value -is [string]) -or $replacedNewHashes.ContainsKey($rk) -or !$replacedHashes.ContainsKey($rk) -or
                    !($rp.Value -match '^[0-9a-fA-F]{64}$')) {
                    throw "Invalid new SHA-256 hash in journal: $rk"
                }
                $replacedNewHashes[$rk] = $rp.Value.ToLowerInvariant()
            }
            if ($replacedNewHashes.Count -ne 0 -and $replacedNewHashes.Count -ne $replacedList.Count) {
                throw 'Missing new SHA-256 hashes for replaced files.'
            }
        }
        foreach ($p in $addedProps) {
            Check-RelPath ([string]$p.Name)
            if (!($p.Value -is [string]) -or !($p.Value -match '^[0-9a-fA-F]{64}$')) { throw "Invalid SHA-256 hash in journal: $($p.Name)" }
            if (!$seen.Add([string]$p.Name)) { throw "Conflicting file entry in journal: $($p.Name)" }
        }
        foreach ($rk in @($removedHashes.Keys)) {
            if (!$seen.Add($rk)) { throw "Conflicting file entry in journal: $rk" }
        }
        $work = Join-Path $app $j.work_name
        if (![IO.Directory]::Exists($work)) { throw 'Update work directory is missing.' }
        Check-Entry $work
        $markerFile = Join-Path $work 'transaction.json'
        if (![IO.File]::Exists($markerFile)) { throw 'Update ownership marker is missing.' }
        Check-Entry $markerFile
        $marker = Get-Content -LiteralPath $markerFile -Raw | ConvertFrom-Json
        if ($null -eq $marker -or !($marker -is [pscustomobject]) -or
            !($marker.work_name -is [string]) -or !($marker.version -is [string]) -or !($marker.previous_version -is [string]) -or
            $marker.work_name -cne $j.work_name -or $marker.version -cne $j.version -or $marker.previous_version -cne $j.previous_version) {
            throw 'Update ownership marker mismatch.'
        }
        $backup = Join-Path $work 'backup'
        if (![IO.Directory]::Exists($backup)) { throw 'Update backup directory is missing.' }
        Check-Entry $backup
        if ($j.phase -ne 'rollback_required') {
            $addedMap = [ordered]@{}
            foreach ($p in $addedProps) {
                $addedMap[[string]$p.Name] = ([string]$p.Value).ToLowerInvariant()
            }
            $updatedJournal = [ordered]@{
                version = [string]$j.version
                previous_version = [string]$j.previous_version
                work_name = [string]$j.work_name
                phase = 'rollback_required'
                replaced_files = @($replacedList)
                replaced_file_hashes = $replacedHashes
                added_file_hashes = $addedMap
            }
            if ($replacedNewHashes.Count -gt 0) { $updatedJournal.replaced_new_file_hashes = $replacedNewHashes }
            if ($removedHashes.Count -gt 0) { $updatedJournal.removed_file_hashes = $removedHashes }
            $updatedJson = $updatedJournal | ConvertTo-Json -Depth 4 -Compress
            if ([Text.Encoding]::UTF8.GetByteCount($updatedJson) -gt 4194304) {
                throw 'Update journal exceeds size limit.'
            }
            Write-FileAtomic $journalFile $updatedJson
        }
        $preserved = $null
        foreach ($p in $addedProps) {
            $rel = [string]$p.Name
            Check-Ancestors $app $rel
            $dst = Join-Path $app ($rel.Replace('/', [IO.Path]::DirectorySeparatorChar))
            $dstState = Probe-FileState $dst
            if ($dstState -eq 'dir') { throw "Unexpected directory at added file target: $rel" }
            if ($dstState -eq 'file') {
                $actual = Sha256-File $dst
                if ($actual -ne [string]$p.Value) {
                    if (!$preserved) { $preserved = "Changed added file preserved: $rel" }
                    continue
                }
                [IO.File]::Delete($dst)
            }
        }
        foreach ($relObj in $replacedList) {
            $rel = [string]$relObj
            Check-Ancestors $backup $rel
            Check-Ancestors $app $rel
            $nat = $rel.Replace('/', [IO.Path]::DirectorySeparatorChar)
            $bak = Join-Path $backup $nat
            $dst = Join-Path $app $nat
            $bakState = Probe-FileState $bak
            if ($bakState -eq 'dir') { throw "Unexpected directory in backup: $rel" }
            if ($bakState -eq 'file') {
                if (!$replacedHashes.ContainsKey($rel) -or (Sha256-File $bak) -ne $replacedHashes[$rel]) {
                    throw "Backup file SHA-256 does not match original hash: $rel"
                }
                [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst)) | Out-Null
                Check-Ancestors $app $rel
                $dstState = Probe-FileState $dst
                if ($dstState -eq 'dir') { throw "Unexpected directory at target: $rel" }
                if ($dstState -eq 'file') {
                    $actual = Sha256-File $dst
                    if ($actual -eq $replacedHashes[$rel]) { continue }
                    if (!$replacedNewHashes.ContainsKey($rel) -or $actual -ne $replacedNewHashes[$rel]) {
                        if (!$preserved) { $preserved = "Changed or unverifiable replaced file preserved: $rel" }
                        continue
                    }
                    [IO.File]::Delete($dst)
                }
                [IO.File]::Move($bak, $dst)
            } else {
                $dstState = Probe-FileState $dst
                if ($dstState -ne 'file') {
                    throw "Missing both backup and target file during recovery: $rel"
                }
                if (!$replacedHashes.ContainsKey($rel)) {
                    throw "Backup missing and no original SHA-256 hash recorded to verify target: $rel"
                }
                if ((Sha256-File $dst) -ne $replacedHashes[$rel]) {
                    throw "Backup missing and target file does not match original SHA-256: $rel"
                }
            }
        }
        foreach ($rel in @($removedHashes.Keys | Sort-Object)) {
            Check-Ancestors $backup $rel
            Check-Ancestors $app $rel
            $nat = $rel.Replace('/', [IO.Path]::DirectorySeparatorChar)
            $bak = Join-Path $backup $nat
            $dst = Join-Path $app $nat
            $bakState = Probe-FileState $bak
            if ($bakState -eq 'dir') { throw "Unexpected directory in backup: $rel" }
            if ($bakState -eq 'file') {
                if ((Sha256-File $bak) -ne $removedHashes[$rel]) {
                    throw "Backup removed file SHA-256 does not match original hash: $rel"
                }
                [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst)) | Out-Null
                Check-Ancestors $app $rel
                $dstState = Probe-FileState $dst
                if ($dstState -eq 'dir') { throw "Unexpected directory at removed restore target: $rel" }
                if ($dstState -eq 'file') {
                    if ((Sha256-File $dst) -eq $removedHashes[$rel]) { continue }
                    if (!$preserved) { $preserved = "Unexpected file preserved at removed path: $rel" }
                    continue
                }
                [IO.File]::Move($bak, $dst)
            } else {
                $dstState = Probe-FileState $dst
                if ($dstState -ne 'file' -or (Sha256-File $dst) -ne $removedHashes[$rel]) {
                    throw "Backup removed file missing and original file could not be verified: $rel"
                }
            }
        }
        if ($preserved) { throw $preserved }
        $reason = if ($autoBootWork) {
            "Recovered previous version after unconfirmed GUI startup of v$($j.version)."
        } else {
            "Manually recovered previous version via recover-update.ps1 after failed update to v$($j.version)."
        }
        $failedObj = [ordered]@{ version = [string]$j.version; reason = $reason } | ConvertTo-Json -Compress
        if ([Text.Encoding]::UTF8.GetByteCount($failedObj) -gt 4096) { throw 'Failed update record exceeds size limit.' }
        Write-FileAtomic (Join-Path $data 'failed-version.json') $failedObj
        try {
            Write-FileAtomic (Join-Path $data 'last-error.txt') $reason
        } catch {}
        Check-Entry $journalFile
        [IO.File]::Delete($journalFile)
        $matchedAutoBoot = $false
        try {
            $stage = Join-Path $data 'staged'
            if ([IO.Directory]::Exists($stage)) {
                Check-Entry $stage
                [IO.Directory]::Delete($stage, $true)
            }
        } catch {}
        if ([IO.Directory]::Exists($work)) {
            Check-Entry $work
            [IO.Directory]::Delete($work, $true)
        }
        Write-Host 'Recovered previous version successfully.'
    }
} catch {
    if ($matchedAutoBoot) {
        try {
            $reason = 'Update recovery was incomplete: ' + $_.Exception.Message + ' (journal preserved for manual recovery)'
            $shortReason = [regex]::Match($reason, '(?s)^(?:[\uD800-\uDBFF][\uDC00-\uDFFF]|.){0,512}').Value
            Write-FileAtomic (Join-Path $data 'last-error.txt') $shortReason
        } catch {}
    }
    throw
} finally { $lock.Dispose() }
if ($noJournal) { exit 0 }
'@
    Write-FileAtomic $recoverScriptFile ($header + $script)
}
try {
    $parent = $null
    try {
        $parent = [Diagnostics.Process]::GetProcessById([int]$env:RP_UPDATE_WAIT_PID)
    } catch [ArgumentException] {}
    if ($null -ne $parent) {
        try {
            if (!$parent.WaitForExit(300000)) { throw 'Timed out waiting for the application to exit.' }
        } finally {
            $parent.Dispose()
        }
    }

    Check-Entry $app
    Check-Entry $work
    Check-Entry $data
    Check-Entry $stage
    Restrict-OwnerOnly $work
    $lockPath = [IO.Path]::Combine($app, '.update-lock')
    if ((Probe-FileState $lockPath) -eq 'dir') { throw 'Update lock path is a directory.' }
    $lock = [IO.File]::Open($lockPath, 'OpenOrCreate', 'ReadWrite', 'None')
    $lockAcquired = $true
    if ((Probe-FileState $journalFile) -ne 'missing') {
        throw 'Existing pending update journal found; refusing to overwrite.'
    }
    $abortUntouched = $false

    Check-Entry $verifiedListFile
    $expectedSet = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::Ordinal)
    foreach ($line in [IO.File]::ReadAllLines($verifiedListFile)) {
        if ($line) { [void]$expectedSet.Add($line) }
    }
    if ($expectedSet.Count -eq 0 -or $expectedSet.Count -gt 8192) { throw 'Verified file list count is invalid.' }

    Add-Type -AssemblyName System.IO.Compression
    $zipPath = [IO.Path]::Combine($stage, 'package.zip')
    Check-Entry $zipPath
    $source = [IO.File]::Open($zipPath, 'Open', 'Read', 'Read')
    try {
        if ($source.Length -ne [long]$env:RP_UPDATE_SIZE) { throw 'Staged ZIP size changed.' }
        $hasher = [Security.Cryptography.SHA256]::Create()
        try {
            $digest = [BitConverter]::ToString($hasher.ComputeHash($source)).Replace('-', '').ToLowerInvariant()
        } finally {
            $hasher.Dispose()
        }
        if ($digest -ne $env:RP_UPDATE_SHA256.ToLowerInvariant()) { throw 'Staged ZIP SHA-256 changed.' }
        $source.Position = 0
        $archive = New-Object IO.Compression.ZipArchive($source, [IO.Compression.ZipArchiveMode]::Read, $true)
        try {
            [IO.Directory]::CreateDirectory($extract) | Out-Null
            $prefix = $extract + [IO.Path]::DirectorySeparatorChar
            $total = 0L
            foreach ($entry in $archive.Entries) {
                $name = $entry.FullName
                if (!$name -or $name.StartsWith('/') -or $name -match '[\\:\x00]') { throw 'Invalid ZIP path.' }
                $isDirectory = $name.EndsWith('/')
                foreach ($part in $name.TrimEnd('/').Split('/')) {
                    if (!$part -or $part.EndsWith('.') -or $part.EndsWith(' ') -or
                        $part -ieq 'userdata' -or $part -ilike '.update-*') { throw 'Protected or invalid ZIP path.' }
                }
                if ((($entry.ExternalAttributes -shr 16) -band 61440) -eq 40960) { throw 'ZIP symbolic link rejected.' }
                $destination = [IO.Path]::GetFullPath([IO.Path]::Combine($extract, $name))
                if (!$destination.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { throw 'ZIP path escapes extraction directory.' }
                if ($isDirectory) {
                    [IO.Directory]::CreateDirectory($destination) | Out-Null
                    continue
                }
                if (!$expectedSet.Contains($name)) { throw 'ZIP entry not in verified file list.' }
                [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($destination)) | Out-Null
                $fileHasher = [Security.Cryptography.SHA256]::Create()
                $dest = [IO.File]::Open($destination, 'CreateNew', 'Write', 'None')
                try {
                    $entryStream = $entry.Open()
                    try {
                        $buffer = New-Object byte[] 65536
                        $written = 0L
                        while (($count = $entryStream.Read($buffer, 0, $buffer.Length)) -gt 0) {
                            $written += $count
                            $total += $count
                            if ($written -gt $entry.Length -or $total -gt 1073741824) { throw 'ZIP expansion limit exceeded.' }
                            $fileHasher.TransformBlock($buffer, 0, $count, $null, 0) | Out-Null
                            $dest.Write($buffer, 0, $count)
                        }
                        if ($written -ne $entry.Length) { throw 'ZIP member was truncated.' }
                        $fileHasher.TransformFinalBlock([byte[]]@(), 0, 0) | Out-Null
                        $extractedHashes[$name] = [BitConverter]::ToString($fileHasher.Hash).Replace('-', '').ToLowerInvariant()
                    } finally { $entryStream.Dispose() }
                } finally {
                    $dest.Dispose()
                    $fileHasher.Dispose()
                }
            }
        } finally { $archive.Dispose() }

        # H5 / ⑤: exact relative-path set equality check against verified ZIP entries.
        $actualSet = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::Ordinal)
        foreach ($f in [IO.Directory]::GetFiles($extract, '*', [IO.SearchOption]::AllDirectories)) {
            $relDisk = $f.Substring($prefix.Length).Replace([IO.Path]::DirectorySeparatorChar, '/')
            [void]$actualSet.Add($relDisk)
        }
        if (!$actualSet.SetEquals($expectedSet)) {
            throw 'Extracted tree does not match verified file list.'
        }
        if (![IO.File]::Exists([IO.Path]::Combine($extract, 'rusty-plumber.exe'))) { throw 'ZIP has no application executable.' }

        $sortedFiles = @($expectedSet)
        [Array]::Sort($sortedFiles, [StringComparer]::Ordinal)
        foreach ($rel in $sortedFiles) {
            Check-Ancestors $app $rel
            $old = [IO.Path]::Combine($app, $rel.Replace('/', [IO.Path]::DirectorySeparatorChar))
            $oldState = Probe-FileState $old
            if ($oldState -eq 'dir') { throw 'Refusing to overwrite directory with file.' }
            if ($oldState -eq 'file') {
                $replacedFileHashes[$rel] = Sha256-File $old
                $replacedNewFileHashes[$rel] = $extractedHashes[$rel]
                $replacedFiles.Add($rel)
            } else {
                $addedFileHashes[$rel] = $extractedHashes[$rel]
            }
        }

        $expectedLower = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::OrdinalIgnoreCase)
        foreach ($rel in $sortedFiles) { [void]$expectedLower.Add($rel) }
        $incomingDynamicQt = $expectedLower.Contains('Qt6Core.dll') -or $expectedLower.Contains('platforms/qwindows.dll')
        if (!$incomingDynamicQt) {
            foreach ($cand in @('Qt6Core.dll','Qt6Gui.dll','Qt6Widgets.dll','Qt6OpenGL.dll','Qt6OpenGLWidgets.dll','platforms/qwindows.dll','translations/qtbase_ko.qm')) {
                if ($expectedLower.Contains($cand)) { continue }
                Check-Ancestors $app $cand
                $old = [IO.Path]::Combine($app, $cand.Replace('/', [IO.Path]::DirectorySeparatorChar))
                if ((Probe-FileState $old) -eq 'file') {
                    $removedFileHashes[$cand] = Sha256-File $old
                }
            }
            if (!$expectedLower.Contains('qt.conf')) {
                $oldConf = [IO.Path]::Combine($app, 'qt.conf')
                if ((Probe-FileState $oldConf) -eq 'file' -and ([IO.FileInfo]::new($oldConf)).Length -le 64) {
                    $rawConf = [IO.File]::ReadAllText($oldConf, [Text.Encoding]::ASCII)
                    if ($rawConf -ceq "[Paths]`nPrefix=." -or $rawConf -ceq "[Paths]`nPrefix=.`n" -or
                        $rawConf -ceq "[Paths]`r`nPrefix=." -or $rawConf -ceq "[Paths]`r`nPrefix=.`r`n") {
                        $removedFileHashes['qt.conf'] = Sha256-File $oldConf
                    }
                }
            }
        }
        if (($sortedFiles.Length + $removedFileHashes.Count) -gt 8192) {
            throw 'Update journal exceeds maximum file count.'
        }

        [void](Serialize-Journal 'replacing')
        [IO.Directory]::CreateDirectory($backup) | Out-Null
        Write-TransactionMarker
        Write-RecoveryScript
        Write-Journal 'replacing'
        $replaceStarted = $true

        foreach ($rel in $replacedFiles) {
            $native = $rel.Replace('/', [IO.Path]::DirectorySeparatorChar)
            $old = [IO.Path]::Combine($app, $native)
            $bak = [IO.Path]::Combine($backup, $native)
            [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($bak)) | Out-Null
            Check-Entry $old
            [IO.File]::Move($old, $bak)
        }
        foreach ($rel in @($removedFileHashes.Keys | Sort-Object)) {
            $native = $rel.Replace('/', [IO.Path]::DirectorySeparatorChar)
            $old = [IO.Path]::Combine($app, $native)
            $bak = [IO.Path]::Combine($backup, $native)
            Check-Ancestors $app $rel
            [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($bak)) | Out-Null
            Check-Entry $old
            [IO.File]::Move($old, $bak)
        }
        foreach ($rel in $sortedFiles) {
            $native = $rel.Replace('/', [IO.Path]::DirectorySeparatorChar)
            $src = [IO.Path]::Combine($extract, $native)
            $dst = [IO.Path]::Combine($app, $native)
            Check-Ancestors $app $rel
            [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst)) | Out-Null
            # ⑤: Re-verify extracted file SHA-256 right before move into $app.
            if ((Sha256-File $src) -ne $extractedHashes[$rel]) {
                throw 'Extracted file changed before installation.'
            }
            if ($addedFileHashes.ContainsKey($rel) -and [IO.File]::Exists($dst)) {
                throw 'Unexpected file appeared at added target path.'
            }
            [IO.File]::Move($src, $dst)
        }
        Write-Journal 'verifying'

        # ② / H2: Immediate headless install/DLL load verification with real 15s timeout & exact version match!
        $psi = New-Object Diagnostics.ProcessStartInfo
        $psi.FileName = [IO.Path]::Combine($app, 'rusty-plumber.exe')
        $psi.Arguments = '--verify-install'
        $psi.WorkingDirectory = $app
        $psi.UseShellExecute = $false
        $psi.CreateNoWindow = $true
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        $probe = [Diagnostics.Process]::Start($psi)
        try {
            $outTask = $probe.StandardOutput.ReadToEndAsync()
            $errTask = $probe.StandardError.ReadToEndAsync()
            if (!$probe.WaitForExit(15000)) {
                try { $probe.Kill() } catch {}
                try { [void]$probe.WaitForExit(5000) } catch {}
                throw 'New executable failed --verify-install timeout.'
            }
            $probeOut = if ($outTask.Wait(2000)) { $outTask.Result } else { '' }
            [void]$errTask.Wait(500)
            if ($probe.ExitCode -ne 0 -or $probeOut.Trim() -ne ('rusty-plumber ' + $newVersion)) {
                throw ('New executable failed --verify-install (exit ' + $probe.ExitCode + ').')
            }
        } finally { $probe.Dispose() }
        Write-Journal 'pending_boot'
    } finally { $source.Dispose() }
} catch {
    if ($abortUntouched) {
        try {
            if ([IO.Directory]::Exists($work)) {
                Check-Entry $work
                [IO.Directory]::Delete($work, $true)
            }
        } catch {}
        if ($null -ne $lock) { $lock.Dispose() }
        exit 1
    }
    $reason = $_.Exception.Message
    $rollbackComplete = $true
    if ($lockAcquired -and $replaceStarted) {
        # H3: Immediately transition journal out of replacing/verifying so GUI boot can NEVER delete backup!
        try { Write-Journal 'rollback_required' } catch {}
        foreach ($rel in @($addedFileHashes.Keys)) {
            $native = $rel.Replace('/', [IO.Path]::DirectorySeparatorChar)
            $dst = [IO.Path]::Combine($app, $native)
            try {
                Check-Ancestors $app $rel
                $dstState = Probe-FileState $dst
                if ($dstState -eq 'dir') { throw "Unexpected directory at added target: $rel" }
                if ($dstState -eq 'file') {
                    if ((Sha256-File $dst) -ne $addedFileHashes[$rel]) {
                        throw "Changed added file preserved: $rel"
                    }
                    [IO.File]::Delete($dst)
                }
            } catch {
                $rollbackComplete = $false
                $reason += '; could not remove added file: ' + $_.Exception.Message
            }
        }
        for ($i = $replacedFiles.Count - 1; $i -ge 0; --$i) {
            $rel = $replacedFiles[$i]
            $native = $rel.Replace('/', [IO.Path]::DirectorySeparatorChar)
            $dst = [IO.Path]::Combine($app, $native)
            $bak = [IO.Path]::Combine($backup, $native)
            try {
                Check-Ancestors $backup $rel
                Check-Ancestors $app $rel
                $bakState = Probe-FileState $bak
                if ($bakState -eq 'dir') { throw "Unexpected directory in backup: $rel" }
                if ($bakState -eq 'file') {
                    if (!$replacedFileHashes.ContainsKey($rel) -or (Sha256-File $bak) -ne $replacedFileHashes[$rel]) {
                        throw "Backup file SHA-256 does not match original hash: $rel"
                    }
                    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst)) | Out-Null
                    $dstState = Probe-FileState $dst
                    if ($dstState -eq 'dir') { throw "Unexpected directory at target: $rel" }
                    if ($dstState -eq 'file') {
                        $actual = Sha256-File $dst
                        if ($actual -eq $replacedFileHashes[$rel]) { continue }
                        if (!$replacedNewFileHashes.ContainsKey($rel) -or $actual -ne $replacedNewFileHashes[$rel]) {
                            throw "Changed or unverifiable replaced file preserved: $rel"
                        }
                        [IO.File]::Delete($dst)
                    }
                    [IO.File]::Move($bak, $dst)
                } else {
                    $dstState = Probe-FileState $dst
                    if ($dstState -ne 'file' -or !$replacedFileHashes.ContainsKey($rel) -or (Sha256-File $dst) -ne $replacedFileHashes[$rel]) {
                        throw "Backup missing and original file could not be verified: $rel"
                    }
                }
            } catch {
                $rollbackComplete = $false
                $reason += '; could not restore backup: ' + $_.Exception.Message
            }
        }
        foreach ($rel in @($removedFileHashes.Keys | Sort-Object)) {
            $native = $rel.Replace('/', [IO.Path]::DirectorySeparatorChar)
            $dst = [IO.Path]::Combine($app, $native)
            $bak = [IO.Path]::Combine($backup, $native)
            try {
                Check-Ancestors $backup $rel
                Check-Ancestors $app $rel
                $bakState = Probe-FileState $bak
                if ($bakState -eq 'dir') { throw "Unexpected directory in backup: $rel" }
                if ($bakState -eq 'file') {
                    if ((Sha256-File $bak) -ne $removedFileHashes[$rel]) {
                        throw "Backup removed file SHA-256 does not match original hash: $rel"
                    }
                    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst)) | Out-Null
                    Check-Ancestors $app $rel
                    $dstState = Probe-FileState $dst
                    if ($dstState -eq 'dir') { throw "Unexpected directory at removed restore target: $rel" }
                    if ($dstState -eq 'file') {
                        if ((Sha256-File $dst) -eq $removedFileHashes[$rel]) { continue }
                        throw "Unexpected file preserved at removed path: $rel"
                    }
                    [IO.File]::Move($bak, $dst)
                } else {
                    $dstState = Probe-FileState $dst
                    if ($dstState -ne 'file' -or (Sha256-File $dst) -ne $removedFileHashes[$rel]) {
                        throw "Backup removed file missing and original file could not be verified: $rel"
                    }
                }
            } catch {
                $rollbackComplete = $false
                $reason += '; could not restore removed file: ' + $_.Exception.Message
            }
        }
    }
    $failedRecorded = $false
    try {
        Check-Entry $data
        # Match Rust's 512 Unicode scalar cap and its serialized byte limit.
        $shortReason = [regex]::Match($reason, '(?s)^(?:[\uD800-\uDBFF][\uDC00-\uDFFF]|.){0,512}').Value
        $failedObj = [ordered]@{ version = $newVersion; reason = $shortReason } | ConvertTo-Json -Compress
        if ([Text.Encoding]::UTF8.GetByteCount($failedObj) -gt 4096) { throw 'Failed update record exceeds size limit.' }
        Write-FileAtomic $failedFile $failedObj
        $failedRecorded = $true
    } catch {
        $rollbackComplete = $false
        $reason += '; could not record failed version: ' + $_.Exception.Message
    }
    try {
        Check-Entry $data
        Write-FileAtomic $errorFile "Update failed: $reason (work: $workName)"
    } catch {}
    if ($lockAcquired) {
        try {
            if ([IO.Directory]::Exists($stage)) {
                Check-Entry $stage
                [IO.Directory]::Delete($stage, $true)
            }
        } catch {}
    }
    if ($lockAcquired -and !$replaceStarted) {
        try {
            if ([IO.Directory]::Exists($work)) {
                Check-Entry $work
                [IO.Directory]::Delete($work, $true)
            }
        } catch {}
    }
    if ($lockAcquired -and $replaceStarted -and $rollbackComplete -and $failedRecorded) {
        $journalRemoved = $false
        try {
            $jState = Probe-FileState $journalFile
            if ($jState -eq 'file') {
                [IO.File]::Delete($journalFile)
            }
            $journalRemoved = ($jState -ne 'dir')
        } catch {}
        if ($journalRemoved) {
            try {
                if ((Probe-FileState $recoverScriptFile) -eq 'file') {
                    [IO.File]::Delete($recoverScriptFile)
                }
            } catch {}
            try {
                if ([IO.Directory]::Exists($work)) {
                    Check-Entry $work
                    [IO.Directory]::Delete($work, $true)
                }
            } catch {}
        }
    }
    if ($null -ne $lock) { $lock.Dispose() }
    exit 1
}
# Remove staged archive & extracted temp; keep $backup, $journalFile, and $recoverScriptFile until GUI confirms healthy boot.
try {
    Check-Entry $stage
    [IO.Directory]::Delete($stage, $true)
    if ([IO.File]::Exists($errorFile)) {
        Check-Entry $errorFile
        [IO.File]::Delete($errorFile)
    }
    if ([IO.Directory]::Exists($extract)) {
        Check-Entry $extract
        [IO.Directory]::Delete($extract, $true)
    }
} catch {} finally {
    $lock.Dispose()
}
if ($env:RP_UPDATE_RELAUNCH -eq '1') {
    $psi = New-Object Diagnostics.ProcessStartInfo
    $psi.FileName = [IO.Path]::Combine($app, 'rusty-plumber.exe')
    Check-Entry $psi.FileName
    $psi.WorkingDirectory = $app
    $psi.UseShellExecute = $false
    foreach ($name in @($psi.EnvironmentVariables.Keys)) {
        if ($name -like 'RP_UPDATE_*') { $psi.EnvironmentVariables.Remove($name) }
    }
    [void][Diagnostics.Process]::Start($psi)
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const FUTURE_PUBLISHED: &str = "2026-12-21T00:00:00Z";
    const FUTURE_EXPIRES: &str = "2099-01-01T00:00:00Z";

    #[test]
    fn selected_beta_restores_stage_and_cancels_only_manual_check() {
        let dir = tempfile::tempdir().unwrap();
        let (pair, mut stable) = keypair();
        stable.channel = "stable".into();
        let mut beta = stable.clone();
        beta.channel = "beta".into();
        beta.manifest_url = DEFAULT_BETA_MANIFEST_URL.into();
        let version = format!("{}-beta.1", next_version(1));
        let zip = sample_zip_for_target();
        let mut manifest = make_manifest_for(&version, TARGET.os, &zip);
        manifest.channel = beta.channel.clone();
        let (raw, sig) = sign_manifest(&pair, &manifest);
        let transport = MockTransport::with_delay(80);
        transport.set(&beta.manifest_url, raw);
        transport.set(format!("{}.sig", beta.manifest_url), sig);
        transport.set(&manifest.packages[0].url, zip);
        let open = |selected: &str| {
            UpdateHub::new_with_channels(
                dir.path().to_path_buf(),
                None,
                Some(if selected == "beta" {
                    beta.clone()
                } else {
                    stable.clone()
                }),
                Some(stable.clone()),
                Some(beta.clone()),
                true,
                transport.clone(),
            )
        };
        let hub = open("stable");
        hub.set_channel("beta".into());
        assert!(hub.check_now(true, true));
        assert_eq!(wait_idle(&hub).state, State::Available as u8);
        assert!(hub.download_update());
        assert_eq!(wait_idle(&hub).state, State::Staged as u8);
        drop(hub);

        let hub = open("beta");
        let staged = hub.status();
        assert_eq!(staged.state, State::Staged as u8);
        assert_eq!(staged.available_version, version);
        hub.cancel_update_check();
        assert_eq!(hub.status().state, State::Staged as u8);

        assert!(hub.cancel_staged());
        assert!(hub.check_now(true, true));
        let (job_id, cancel) = {
            let state = hub.state.lock().unwrap();
            assert_eq!(state.phase, State::Checking);
            (state.job_id, state.cancel_flag.clone())
        };
        hub.cancel_update_check();
        assert!(cancel.load(Ordering::Relaxed));
        assert_ne!(hub.state.lock().unwrap().job_id, job_id);
        thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(hub.status().state, State::Idle as u8);
    }

    #[test]
    fn semver_prerelease_precedence() {
        let v = |s| parse_semver(s).unwrap();
        assert!(v("0.1.4-beta.1") < v("0.1.4-beta.2"));
        assert!(v("0.1.4-beta.2") < v("0.1.4-beta.10"));
        assert!(v("0.1.4-beta.10") < v("0.1.4"));
        assert!(v("0.1.4+build.1") == v("0.1.4+build.2"));
        assert!(parse_semver("0.1.4-beta.01").is_none());
        assert!(parse_semver("0.1.4-beta..1").is_none());
    }

    #[test]
    fn semver_version_length_bounds() {
        let longest = format!("1.2.3-{}+{}", "a".repeat(60), "b".repeat(61));
        assert_eq!(longest.len(), 128);
        assert!(parse_semver(&longest).is_some());
        assert!(parse_semver(&(longest + "b")).is_none());
    }

    fn next_version(bump: u64) -> String {
        let [maj, min, pat] = parse_semver(CURRENT).unwrap().core;
        format!("{maj}.{min}.{}", pat + bump)
    }

    struct MockTransport {
        files: Mutex<HashMap<String, io::Result<Vec<u8>>>>,
        calls: AtomicUsize,
        delay_ms: u64,
    }

    impl MockTransport {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                files: Mutex::new(HashMap::new()),
                calls: AtomicUsize::new(0),
                delay_ms: 0,
            })
        }

        fn with_delay(delay_ms: u64) -> Arc<Self> {
            Arc::new(Self {
                files: Mutex::new(HashMap::new()),
                calls: AtomicUsize::new(0),
                delay_ms,
            })
        }

        fn set(&self, url: impl Into<String>, bytes: Vec<u8>) {
            self.files.lock().unwrap().insert(url.into(), Ok(bytes));
        }

        fn set_err(&self, url: impl Into<String>, message: &'static str) {
            self.files
                .lock()
                .unwrap()
                .insert(url.into(), Err(io::Error::other(message)));
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl UpdateTransport for MockTransport {
        fn fetch_bytes(
            &self,
            _: &Channel,
            url: &str,
            max_bytes: u64,
            cancel: &AtomicBool,
        ) -> io::Result<Vec<u8>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.delay_ms > 0 {
                let steps = self.delay_ms / 10;
                for _ in 0..steps.max(1) {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                    }
                    thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            let files = self.files.lock().unwrap();
            match files.get(url) {
                Some(Ok(data)) => {
                    if data.len() as u64 > max_bytes {
                        Err(invalid("Mock response exceeded limit"))
                    } else {
                        Ok(data.clone())
                    }
                }
                Some(Err(e)) => Err(io::Error::new(e.kind(), e.to_string())),
                None => Err(io::Error::new(io::ErrorKind::NotFound, "offline")),
            }
        }

        fn download_to_file(
            &self,
            channel: &Channel,
            url: &str,
            dest: &Path,
            max_bytes: u64,
            cancel: &AtomicBool,
        ) -> io::Result<u64> {
            let data = self.fetch_bytes(channel, url, max_bytes, cancel)?;
            fs::write(dest, &data)?;
            Ok(data.len() as u64)
        }
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn build_stored_zip(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for &(name, data, ext_attrs) in entries {
            let offset = out.len() as u32;
            let crc = crc32(data);
            let len = data.len() as u32;
            let name_bytes = name.as_bytes();
            let name_len = name_bytes.len() as u16;
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&name_len.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(data);

            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&0x0314u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&len.to_le_bytes());
            central.extend_from_slice(&len.to_le_bytes());
            central.extend_from_slice(&name_len.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&ext_attrs.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name_bytes);
        }
        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        let count = entries.len() as u16;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn keypair() -> (Ed25519KeyPair, Channel) {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pubkey: [u8; 32] = pair.public_key().as_ref().try_into().unwrap();
        let channel = Channel {
            manifest_url:
                "https://github.com/cinornu/Rusty-Plumber/releases/latest/download/release-manifest.json"
                    .into(),
            pubkey,
            channel: DEFAULT_CHANNEL.into(),
        };
        (pair, channel)
    }

    fn sign_manifest(pair: &Ed25519KeyPair, manifest: &Manifest) -> (Vec<u8>, Vec<u8>) {
        let raw = serde_json::to_vec(manifest).unwrap();
        let sig = pair.sign(&raw).as_ref().to_vec();
        (raw, sig)
    }

    fn sample_zip_for_target() -> Vec<u8> {
        let exe = if cfg!(windows) {
            "rusty-plumber.exe"
        } else {
            "rusty-plumber"
        };
        build_stored_zip(&[(exe, b"binary-payload-v2", 0o100755 << 16)])
    }

    fn wait_idle(hub: &UpdateHub) -> ffi::UpdateStatus {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let st = hub.status();
            if !st.busy {
                return st;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn make_manifest_for(version: &str, os: &str, zip: &[u8]) -> Manifest {
        let url = format!(
            "https://github.com/cinornu/Rusty-Plumber/releases/download/v{version}/rusty-plumber-{version}.zip"
        );
        Manifest {
            schema: 1,
            channel: DEFAULT_CHANNEL.into(),
            version: version.into(),
            published_at: FUTURE_PUBLISHED.into(),
            expires_at: FUTURE_EXPIRES.into(),
            notes: "Security fixes".into(),
            packages: vec![PackageEntry {
                os: os.into(),
                arch: TARGET.arch.into(),
                format: FORMAT.into(),
                filename: format!("rusty-plumber-{version}.zip"),
                url,
                sha256: hex(&Sha256::digest(zip)),
                size: zip.len() as u64,
            }],
        }
    }

    #[test]
    fn failed_automatic_check_retries_when_interval_elapses() {
        let (pair, channel) = keypair();
        let manifest = make_manifest_for(&next_version(1), TARGET.os, &sample_zip_for_target());
        let (raw, sig) = sign_manifest(&pair, &manifest);
        let now = now_unix().unwrap();

        for (mode, interval) in [(1, CHECK_INTERVAL_DAILY), (2, CHECK_INTERVAL_WEEKLY)] {
            let dir = tempfile::tempdir().unwrap();
            let transport = MockTransport::new();
            transport.set_err(&channel.manifest_url, "network unreachable");
            let hub = UpdateHub::new_with_install(
                dir.path().to_path_buf(),
                Some(channel.clone()),
                true,
                transport.clone(),
            );
            hub.set_config(mode, 0, 0);

            assert!(hub.check_at(false, true, now));
            let failed = wait_idle(&hub);
            assert_eq!(failed.state, State::Error as u8);
            assert_eq!(failed.last_check, 0);
            assert_eq!(failed.last_attempt, now);

            transport.set(&channel.manifest_url, raw.clone());
            transport.set(format!("{}.sig", channel.manifest_url), sig.clone());
            let calls = transport.calls();
            assert!(!hub.check_at(false, true, now + interval - 1));
            assert_eq!(transport.calls(), calls);
            assert!(hub.check_at(false, true, now + interval));
            let recovered = wait_idle(&hub);
            assert_eq!(recovered.state, State::Available as u8);
            assert_eq!(recovered.last_check, now + interval);
        }
    }

    #[test]
    fn update_interval_boundaries_and_manual_override() {
        let (pair, channel) = keypair();
        let version = next_version(1);
        let zip = sample_zip_for_target();
        let manifest = make_manifest_for(&version, TARGET.os, &zip);
        let (raw, sig) = sign_manifest(&pair, &manifest);
        let transport = MockTransport::new();
        transport.set(&channel.manifest_url, raw);
        transport.set(format!("{}.sig", channel.manifest_url), sig);
        transport.set(&manifest.packages[0].url, zip);
        let now = now_unix().unwrap();
        let last_attempt = now - 60;

        for (mode, interval) in [(0, 604_800), (1, 86_400), (2, 604_800)] {
            let dir = tempfile::tempdir().unwrap();
            let hub = UpdateHub::new_with_install(
                dir.path().to_path_buf(),
                Some(channel.clone()),
                true,
                transport.clone(),
            );
            hub.set_config(mode, last_attempt - 60, last_attempt);
            let prior_calls = transport.calls();
            assert!(!hub.check_at(false, true, last_attempt + interval - 1));
            if mode == 0 {
                assert!(!hub.check_at(false, true, last_attempt + interval));
                assert_eq!(transport.calls(), prior_calls);
                assert!(hub.check_at(true, true, now));
            } else {
                assert!(hub.check_at(false, true, last_attempt + interval));
            }
            assert_eq!(wait_idle(&hub).state, State::Available as u8);
            assert_eq!(transport.calls() - prior_calls, 3);
            assert!(!update_dir(dir.path()).unwrap().join("staged").exists());

            if mode == 0 {
                assert!(hub.download_update());
                assert_eq!(wait_idle(&hub).state, State::Staged as u8);
                assert_eq!(
                    hub.state.lock().unwrap().staged_origin,
                    Some(StageOrigin::Manual)
                );
                // The helper is unsupported on Linux and rejects the test executable on Windows.
                assert!(!hub.apply_staged_and_relaunch());
                let failure = hub.status();
                assert_eq!(failure.state, State::Staged as u8);
                assert!(!failure.detail.is_empty());
                #[cfg(not(windows))]
                assert_eq!(failure.detail, UNSUPPORTED_INSTALL);
                assert!(!hub.exit_apply_attempted.load(Ordering::SeqCst));

                hub.state.lock().unwrap().detail.clear();
                assert!(!hub.apply_staged_on_exit());
                let retry = hub.status();
                assert_eq!(retry.state, State::Staged as u8);
                assert_eq!(retry.detail, failure.detail);
                assert!(!hub.exit_apply_attempted.load(Ordering::SeqCst));
            }
        }
    }

    #[test]
    fn relaunch_before_staging_does_not_claim_guard_or_cancel_download() {
        let dir = tempfile::tempdir().unwrap();
        let (_, channel) = keypair();
        let hub = UpdateHub::new_with_install(
            dir.path().to_path_buf(),
            Some(channel),
            true,
            MockTransport::new(),
        );
        assert_eq!(hub.status().state, State::Idle as u8);
        assert!(!hub.apply_staged_and_relaunch());
        assert!(!hub.exit_apply_attempted.load(Ordering::SeqCst));

        {
            let mut state = hub.state.lock().unwrap();
            state.phase = State::Downloading;
            state.job_id = 7;
        }
        assert!(!hub.apply_staged_and_relaunch());
        assert!(!hub.exit_apply_attempted.load(Ordering::SeqCst));
        let state = hub.state.lock().unwrap();
        assert_eq!(state.phase, State::Downloading);
        assert_eq!(state.job_id, 7);
        assert!(!state.cancel_flag.load(Ordering::Relaxed));
    }

    #[test]
    fn failed_download_can_retry_and_stage_without_checking_again() {
        let dir = tempfile::tempdir().unwrap();
        let (pair, channel) = keypair();
        let version = next_version(1);
        let zip = sample_zip_for_target();
        let manifest = make_manifest_for(&version, TARGET.os, &zip);
        let (raw, sig) = sign_manifest(&pair, &manifest);
        let transport = MockTransport::new();
        transport.set(&channel.manifest_url, raw);
        transport.set(format!("{}.sig", channel.manifest_url), sig);
        let package_url = &manifest.packages[0].url;
        transport.set_err(package_url, "package transfer failed");
        let hub = UpdateHub::new_with_install(
            dir.path().to_path_buf(),
            Some(channel),
            true,
            transport.clone(),
        );

        assert!(hub.check_at(true, true, now_unix().unwrap()));
        assert_eq!(wait_idle(&hub).state, State::Available as u8);
        assert!(hub.download_update());
        let failed = wait_idle(&hub);
        assert_eq!(failed.state, State::Error as u8);
        assert_eq!(failed.detail, "package transfer failed");
        assert_eq!(failed.available_version, version);

        transport.set(package_url, zip);
        assert!(hub.download_update());
        let staged = wait_idle(&hub);
        assert_eq!(staged.state, State::Staged as u8);
        assert!(staged.detail.is_empty());
    }

    #[test]
    fn github_release_body_is_display_only_and_falls_back_to_signed_notes() {
        let dir = tempfile::tempdir().unwrap();
        let (pair, channel) = keypair();
        let version = format!("{}-beta.1+build.2", next_version(1));
        let zip = sample_zip_for_target();
        let manifest = make_manifest_for(&version, TARGET.os, &zip);
        let (raw, sig) = sign_manifest(&pair, &manifest);
        let transport = MockTransport::new();
        let hub = UpdateHub::new_with_install(
            dir.path().to_path_buf(),
            Some(channel.clone()),
            true,
            transport.clone(),
        );
        assert!(hub.status().release_url.is_empty());

        let api =
            format!("https://api.github.com/repos/cinornu/Rusty-Plumber/releases/tags/v{version}");
        let json = |body: &str| {
            serde_json::to_vec(&serde_json::json!({
                "body": body,
                "tag_name": "v9999.0.0",
                "assets": [{"browser_download_url": "https://untrusted.invalid/fake.zip"}],
            }))
            .unwrap()
        };
        transport.set(&channel.manifest_url, raw);
        transport.set(format!("{}.sig", channel.manifest_url), vec![0; 64]);
        transport.set(&api, json("Unverified"));
        let now = now_unix().unwrap();
        assert!(hub.check_at(true, true, now));
        assert_eq!(wait_idle(&hub).state, State::Error as u8);
        assert_eq!(transport.calls(), 2); // no API request before signature validation
        transport.set(format!("{}.sig", channel.manifest_url), sig);

        let bidi = "\u{202A}\u{202B}\u{202C}\u{202D}\u{202E}\u{2066}\u{2067}\u{2068}\u{2069}\u{200E}\u{200F}\u{061C}";
        transport.set(
            &api,
            json(&format!(
                "## Changes\r\n• {bidi}Fix\t\u{7}\r\n\r\n  ***  \r\n\r\n### gpLv3 cORRESPONDING sOURCE\r\nHidden notice"
            )),
        );
        assert!(hub.check_at(true, true, now));
        let status = wait_idle(&hub);
        assert_eq!(status.state, State::Available as u8);
        assert_eq!(status.notes, "## Changes\n• Fix");
        assert_eq!(status.available_version, version);
        assert_eq!(status.package_size, zip.len() as u64);
        assert_eq!(
            status.release_url,
            format!("https://github.com/cinornu/Rusty-Plumber/releases/tag/v{version}")
        );

        transport.set(
            &api,
            json("Keep this\r\n \r\n ___\r\n \r\n### gplv3 corresponding source\r\nHidden"),
        );
        assert!(hub.check_at(true, true, now));
        assert_eq!(wait_idle(&hub).notes, "Keep this");

        transport.set_err(&api, "HTTP 403");
        assert!(hub.check_at(true, true, now));
        let status = wait_idle(&hub);
        assert_eq!(status.state, State::Available as u8);
        assert_eq!(status.notes, manifest.notes);
        assert!(status.detail.is_empty());
        for response in [
            b"not JSON".to_vec(),
            json(""),
            json(bidi),
            json("---\n\n### GPLv3 Corresponding Source\nOnly GPL"),
            json("***\r\n\r\n### gplv3 corresponding source\r\nOnly GPL"),
            json("___\r\n \r\n### GPLV3 CORRESPONDING SOURCE\r\nOnly GPL"),
            vec![b'x'; 65_537],
        ] {
            transport.set(&api, response);
            assert!(hub.check_at(true, true, now));
            assert_eq!(wait_idle(&hub).notes, manifest.notes);
        }

        let long = "한".repeat(NOTES_LIMIT / 3);
        transport.set(&api, json(&(long.clone() + "한")));
        assert!(hub.check_at(true, true, now));
        assert_eq!(wait_idle(&hub).notes, long);
        hub.state.lock().unwrap().release.as_mut().unwrap().version = "../../bad".into();
        assert!(hub.status().release_url.is_empty());
    }

    #[test]
    fn windows_helper_relaunches_only_after_success_and_unlock() {
        let (before, relaunch) = WINDOWS_HELPER
            .split_once("if ($env:RP_UPDATE_RELAUNCH -eq '1') {")
            .unwrap();
        assert_eq!(WINDOWS_HELPER.matches("RP_UPDATE_RELAUNCH").count(), 1);
        let (_, rollback_and_cleanup) = before.rsplit_once("Write-Journal 'pending_boot'").unwrap();
        let (_, cleanup) = rollback_and_cleanup.rsplit_once("    exit 1\n}\n").unwrap();
        assert!(
            cleanup
                .trim_end()
                .ends_with("} catch {} finally {\n    $lock.Dispose()\n}")
        );
        assert!(relaunch.contains(
            "[IO.Path]::Combine($app, 'rusty-plumber.exe')\n    Check-Entry $psi.FileName"
        ));
        assert!(relaunch.contains("$psi.WorkingDirectory = $app"));
        let (before_start, _) = relaunch
            .split_once("[Diagnostics.Process]::Start($psi)")
            .unwrap();
        assert!(before_start.contains("foreach ($name in @($psi.EnvironmentVariables.Keys))"));
        assert!(before_start.contains(
            "if ($name -like 'RP_UPDATE_*') { $psi.EnvironmentVariables.Remove($name) }"
        ));
    }

    #[test]
    fn t19_unconfigured_and_first_run_and_three_modes_and_offline() {
        let v_next = next_version(1);
        let dir = tempfile::tempdir().unwrap();
        let transport = MockTransport::new();
        let test_hub = new_test_update_hub(dir.path().to_string_lossy().into_owned());
        assert!(!test_hub.status().configured);
        assert!(!test_hub.status().can_self_install);
        assert!(test_hub.check_updates(true, true));
        assert_eq!(test_hub.status().detail, UNCONFIGURED);

        let dev =
            UpdateHub::new_with_install(dir.path().to_path_buf(), None, true, transport.clone());
        assert!(!dev.status().configured);
        assert!(dev.check_updates(true, true));
        assert_eq!(transport.calls(), 0);

        let (pair, channel) = keypair();
        let zip = sample_zip_for_target();
        let manifest = make_manifest_for(&v_next, TARGET.os, &zip);
        let url = manifest.packages[0].url.clone();
        let (raw, sig) = sign_manifest(&pair, &manifest);
        transport.set(&channel.manifest_url, raw);
        transport.set(format!("{}.sig", channel.manifest_url), sig);
        transport.set(&url, zip.clone());

        let base_now = now_unix().unwrap().max(1_700_000_000);
        let hub = UpdateHub::new_with_install(
            dir.path().to_path_buf(),
            Some(channel.clone()),
            true,
            transport.clone(),
        );
        assert!(hub.status().configured);
        assert!(hub.status().can_self_install);
        assert!(!hub.check_at(false, false, base_now - 10_000));
        assert_eq!(transport.calls(), 0);

        hub.set_config(0, 0, 0);
        assert!(!hub.check_at(false, true, base_now - 10_000));
        assert_eq!(transport.calls(), 0);

        hub.set_config(1, 0, 0);
        assert!(hub.check_at(false, true, base_now - 10_000));
        let st = wait_idle(&hub);
        assert_eq!(st.state, State::Available as u8);
        assert_eq!(st.available_version, v_next);
        assert_eq!(st.last_check, base_now - 10_000);
        assert!(!hub.check_at(false, true, base_now - 10_000 + 3600));

        assert!(hub.download_update());
        let st = wait_idle(&hub);
        assert_eq!(st.state, State::Staged as u8);
        // Switching mode 1 -> 0 preserves a MANUALLY approved staged update (H2).
        hub.set_config(0, st.last_check, st.last_attempt);
        assert_eq!(hub.status().state, State::Staged as u8);
        assert!(hub.cancel_staged_update());
        assert_eq!(hub.status().state, State::Idle as u8);

        // Weekly checks only offer the update; no package request is made.
        hub.set_config(2, 0, 0);
        let prior_calls = transport.calls();
        assert!(hub.check_at(true, true, base_now - 5_000));
        let st = wait_idle(&hub);
        assert_eq!(st.state, State::Available as u8);
        assert_eq!(transport.calls() - prior_calls, 3); // manifest, signature, release notes
        assert!(!update_dir(dir.path()).unwrap().join("staged").exists());

        // A weekly interval cannot authorize a staged automatic update from an older build (H2).
        let (release, job_id) = {
            let state = hub.state.lock().unwrap();
            (state.release.clone().unwrap(), state.job_id)
        };
        assert!(
            stage_release_committed(
                dir.path(),
                &channel,
                &release,
                StageOrigin::Auto,
                transport.as_ref(),
                &hub.state,
                job_id,
                &AtomicBool::new(false),
            )
            .unwrap()
            .is_some()
        );
        assert_eq!(hub.status().state, State::Staged as u8);
        hub.set_config(2, st.last_check, st.last_attempt);
        assert_eq!(hub.status().state, State::Available as u8);
        assert!(!update_dir(dir.path()).unwrap().join("staged").exists());

        // M3 / ⑩: Windows-only manifest checked on Linux (or other OS) reports Available for manual download!
        let other_os = if TARGET.os == "linux" {
            "windows"
        } else {
            "linux"
        };
        let other_zip = build_stored_zip(&[(
            if other_os == "windows" {
                "rusty-plumber.exe"
            } else {
                "rusty-plumber"
            },
            b"other-os-bin",
            0o100755 << 16,
        )]);
        let other_manifest = make_manifest_for(&v_next, other_os, &other_zip);
        let (oraw, osig) = sign_manifest(&pair, &other_manifest);
        let other_transport = MockTransport::new();
        other_transport.set(&channel.manifest_url, oraw);
        other_transport.set(format!("{}.sig", channel.manifest_url), osig);
        let other_dir = tempfile::tempdir().unwrap();
        let other_hub = UpdateHub::new_with_install(
            other_dir.path().to_path_buf(),
            Some(channel.clone()),
            true,
            other_transport,
        );
        other_hub.set_config(2, 0, 0);
        assert!(other_hub.check_at(true, true, base_now - 2_000));
        let ost_other = wait_idle(&other_hub);
        assert_eq!(ost_other.state, State::Available as u8);
        assert_eq!(ost_other.available_version, v_next);
        assert!(!ost_other.can_self_install);
        assert!(!other_hub.download_update());

        // Offline failure persists last_attempt without updating last_check (⑧).
        let offline_dir = tempfile::tempdir().unwrap();
        let offline = MockTransport::new();
        offline.set_err(&channel.manifest_url, "network unreachable");
        let off_hub = UpdateHub::new_with_install(
            offline_dir.path().to_path_buf(),
            Some(channel.clone()),
            true,
            offline,
        );
        off_hub.set_config(1, 0, 0);
        assert!(off_hub.check_at(true, true, base_now - 3600));
        let ost = wait_idle(&off_hub);
        assert_eq!(ost.state, State::Error as u8);
        assert_eq!(ost.last_check, 0);
        assert_eq!(ost.last_attempt, base_now - 3600);
        // After restart with persisted last_attempt, auto-check within 24h is suppressed!
        let off_hub2 = UpdateHub::new_with_install(
            offline_dir.path().to_path_buf(),
            Some(channel),
            true,
            MockTransport::new(),
        );
        off_hub2.set_config(1, ost.last_check, ost.last_attempt);
        assert!(!off_hub2.check_at(false, true, base_now));
    }

    #[test]
    fn t20_rejects_bad_sig_expiry_channel_redirects_downgrade_and_unsafe_zips() {
        let v_next = next_version(1);
        let (pair, channel) = keypair();
        let zip = sample_zip_for_target();
        let now = parse_utc_timestamp("2026-12-21T12:00:00Z").unwrap();

        // M1 / ⑨: redirect allowlist including signed GitHub CDN URLs with %2F and %3D in query string!
        assert!(channel.trusts_redirect(
            "https://objects.githubusercontent.com/github-production-release-asset-2e65be/123?X-Amz-Credential=abc%2F20261221%2Fus-east-1%2Fs3%2Faws4_request&response-content-disposition=attachment%3B%20filename%3Dapp.zip"
        ));
        assert!(channel.trusts_redirect(
            "https://release-assets.githubusercontent.com/github-production-release-asset/bar?sig=a%2Fb%3D"
        ));
        // Encoded slash in PATHNAME must still be rejected!
        assert!(
            !channel
                .trusts_redirect("https://objects.githubusercontent.com/path%2Ftraversal/file.zip")
        );
        assert!(!channel.trusts_redirect("https://evil.example/payload.zip"));
        assert!(!channel.trusts_redirect("http://objects.githubusercontent.com/a"));
        assert!(
            !channel
                .trusts_redirect("https://github.com/other/repo/releases/download/v0.2.0/app.zip")
        );
        assert!(!channel.trusts_redirect("https://objects.githubusercontent.com:8443/payload.zip"));

        let manifest = make_manifest_for(&v_next, TARGET.os, &zip);
        let (raw, mut sig) = sign_manifest(&pair, &manifest);
        sig[0] ^= 0xff;
        assert!(
            validate_release(
                &channel,
                SignedManifest {
                    manifest: String::from_utf8(raw).unwrap(),
                    signature: hex(&sig),
                },
                CURRENT,
                TARGET,
                now
            )
            .is_err()
        );

        let mut expired = make_manifest_for(&v_next, TARGET.os, &zip);
        expired.published_at = "2026-01-01T00:00:00Z".into();
        expired.expires_at = "2026-06-01T00:00:00Z".into();
        let (eraw, esig) = sign_manifest(&pair, &expired);
        assert!(
            validate_release(
                &channel,
                SignedManifest {
                    manifest: String::from_utf8(eraw).unwrap(),
                    signature: hex(&esig),
                },
                CURRENT,
                TARGET,
                now
            )
            .is_err()
        );

        let mut beta = make_manifest_for(&v_next, TARGET.os, &zip);
        beta.channel = "beta".into();
        let (braw, bsig) = sign_manifest(&pair, &beta);
        assert!(
            validate_release(
                &channel,
                SignedManifest {
                    manifest: String::from_utf8(braw).unwrap(),
                    signature: hex(&bsig),
                },
                CURRENT,
                TARGET,
                now
            )
            .is_err()
        );

        let older = make_manifest_for("0.0.9", TARGET.os, &zip);
        let (oraw, osig) = sign_manifest(&pair, &older);
        assert!(
            validate_release(
                &channel,
                SignedManifest {
                    manifest: String::from_utf8(oraw).unwrap(),
                    signature: hex(&osig),
                },
                CURRENT,
                TARGET,
                now
            )
            .is_err()
        );

        // ⑩: valid staged.json + corrupt package.zip MUST be rejected at startup!
        let dir = tempfile::tempdir().unwrap();
        let udir = update_dir(dir.path()).unwrap();
        fs::create_dir_all(udir.join("staged")).unwrap();
        let (vraw, vsig) = sign_manifest(&pair, &manifest);
        let rec = StagedRecord {
            signed: SignedManifest {
                manifest: String::from_utf8(vraw).unwrap(),
                signature: hex(&vsig),
            },
            origin: StageOrigin::Manual,
            files: vec![if cfg!(windows) {
                "rusty-plumber.exe".into()
            } else {
                "rusty-plumber".into()
            }],
        };
        fs::write(
            udir.join("staged/staged.json"),
            serde_json::to_vec(&rec).unwrap(),
        )
        .unwrap();
        let mut corrupt_zip = zip.clone();
        corrupt_zip[0] ^= 0xff;
        fs::write(udir.join("staged/package.zip"), &corrupt_zip).unwrap();
        let corrupt_hub = UpdateHub::new_with_install(
            dir.path().to_path_buf(),
            Some(channel),
            true,
            MockTransport::new(),
        );
        assert_eq!(corrupt_hub.status().state, State::Error as u8);
    }

    #[test]
    fn h3_h4_h5_journal_security_hash_checked_rollback_boot_confirm_and_failed_quarantine() {
        let v_next = next_version(1);
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let userdata = app.join("userdata");
        let data_update = userdata.join("data/update");
        fs::create_dir_all(app.join("assets/logs")).unwrap();
        fs::create_dir_all(&data_update).unwrap();
        fs::write(app.join("rusty-plumber"), b"old-bin-current").unwrap();
        fs::write(app.join("assets/theme.qss"), b"old-theme").unwrap();
        fs::write(app.join("assets/logs/user.log"), b"precious-user-log").unwrap();
        fs::write(userdata.join("settings.toml"), b"complete = true\n").unwrap();

        // ①: Journal with traversal work_name is strictly rejected without touching outside dirs.
        let outside = dir.path().join("innocent_user_dir");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep.txt"), b"keep").unwrap();
        let evil_journal = UpdateJournal {
            version: v_next.clone(),
            previous_version: CURRENT.into(),
            work_name: "../innocent_user_dir".into(),
            phase: "replacing".into(),
            replaced_files: vec![],
            replaced_file_hashes: HashMap::new(),
            replaced_new_file_hashes: HashMap::new(),
            boot_attempted: false,
            added_file_hashes: HashMap::new(),
            removed_file_hashes: HashMap::new(),
        };
        assert!(recover_from_journal(&app, &data_update, &evil_journal, "test").is_err());
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep");

        let work_name = ".update-work1";
        let work = app.join(work_name);
        let extracted = work.join("extracted");
        let backup = work.join("backup");
        fs::create_dir_all(extracted.join("assets")).unwrap();
        fs::write(extracted.join("rusty-plumber"), b"new-bin").unwrap();
        fs::write(extracted.join("assets/theme.qss"), b"new-theme").unwrap();
        fs::write(extracted.join("new-helper.dat"), b"added-by-update").unwrap();
        let expected = vec![
            "assets/theme.qss".to_owned(),
            "new-helper.dat".to_owned(),
            "rusty-plumber".to_owned(),
        ];

        // H5: extra unverified file rejected.
        fs::write(extracted.join("injected.dll"), b"evil").unwrap();
        assert!(apply_staged_files(&app, work_name, &data_update, &v_next, &expected, "").is_err());
        fs::remove_file(extracted.join("injected.dll")).unwrap();

        // Normal file-level apply succeeds, keeps backup & pending_boot journal.
        apply_staged_files(
            &app,
            work_name,
            &data_update,
            &v_next,
            &expected,
            &app.join("assets/logs").to_string_lossy(),
        )
        .unwrap();
        assert_eq!(fs::read(app.join("rusty-plumber")).unwrap(), b"new-bin");
        assert_eq!(
            fs::read(app.join("new-helper.dat")).unwrap(),
            b"added-by-update"
        );
        assert_eq!(
            fs::read(app.join("assets/logs/user.log")).unwrap(),
            b"precious-user-log"
        );
        assert!(data_update.join("journal.json").exists());
        assert!(backup.join("rusty-plumber").exists());

        // ⑥: Simulate another process replacing `new-helper.dat` with unrelated user content before rollback:
        // hash-checked rollback MUST NOT delete the unrelated file!
        fs::write(app.join("new-helper.dat"), b"unrelated-user-content").unwrap();
        let recovered_msg =
            inspect_journal_on_startup_with_policy(&userdata, Some(&app), CURRENT, true);
        assert!(matches!(recovered_msg, JournalStartup::Blocked(_)));
        assert_eq!(
            fs::read(app.join("rusty-plumber")).unwrap(),
            b"old-bin-current"
        );
        assert_eq!(
            fs::read(app.join("new-helper.dat")).unwrap(),
            b"unrelated-user-content"
        );
        assert_eq!(
            read_failed_version(&data_update).unwrap().unwrap().version,
            v_next
        );

        assert!(data_update.join("journal.json").exists());
        // Simulate manual resolution of the conflict, then finish recovering before testing staging.
        fs::rename(
            app.join("new-helper.dat"),
            dir.path().join("saved-user-content"),
        )
        .unwrap();
        assert!(matches!(
            inspect_journal_on_startup_with_policy(&userdata, Some(&app), CURRENT, true),
            JournalStartup::Recovered(_)
        ));

        // ④: Failed auto-staged update on disk is quarantined at startup instead of restored as Staged!
        let (pair, channel) = keypair();
        let zip = sample_zip_for_target();
        let manifest = make_manifest_for(&v_next, TARGET.os, &zip);
        let (vraw, vsig) = sign_manifest(&pair, &manifest);
        fs::create_dir_all(data_update.join("staged")).unwrap();
        fs::write(data_update.join("staged/package.zip"), &zip).unwrap();
        let rec = StagedRecord {
            signed: SignedManifest {
                manifest: String::from_utf8(vraw).unwrap(),
                signature: hex(&vsig),
            },
            origin: StageOrigin::Auto,
            files: vec![if cfg!(windows) {
                "rusty-plumber.exe".into()
            } else {
                "rusty-plumber".into()
            }],
        };
        fs::write(
            data_update.join("staged/staged.json"),
            serde_json::to_vec(&rec).unwrap(),
        )
        .unwrap();
        let hub = UpdateHub::new_with_install(
            userdata.clone(),
            Some(channel),
            true,
            MockTransport::new(),
        );
        assert_eq!(hub.status().state, State::Available as u8);
        assert!(!data_update.join("staged").exists());

        // ②: Boot confirmation deletes backup/journal ONLY when confirm_journal_boot runs with matching version.
        let work_name2 = ".update-work2";
        fs::create_dir_all(app.join(work_name2).join("backup")).unwrap();
        atomic_write_json(
            &app.join(work_name2).join("transaction.json"),
            &WorkMarker {
                version: CURRENT.into(),
                previous_version: "0.0.1".into(),
                work_name: work_name2.into(),
            },
        )
        .unwrap();
        let j2 = UpdateJournal {
            version: CURRENT.into(),
            previous_version: "0.0.1".into(),
            work_name: work_name2.into(),
            phase: "pending_boot".into(),
            replaced_files: vec!["rusty-plumber".into()],
            replaced_file_hashes: HashMap::from([(
                "rusty-plumber".into(),
                hex(&Sha256::digest(b"old-bin-current")),
            )]),
            replaced_new_file_hashes: HashMap::new(),
            boot_attempted: false,
            added_file_hashes: HashMap::new(),
            removed_file_hashes: HashMap::new(),
        };
        atomic_write_json(&data_update.join("journal.json"), &j2).unwrap();
        // inspect_journal_on_startup holds pending_boot in blocked state until confirm_healthy_startup() succeeds (M1).
        assert_eq!(
            inspect_journal_on_startup(&userdata, Some(&app), CURRENT),
            JournalStartup::PendingBoot
        );
        assert!(data_update.join("journal.json").exists());
        assert!(app.join(work_name2).exists());
        // confirm_journal_boot cleans up after GUI opens!
        assert_eq!(
            confirm_journal_boot(&userdata, Some(&app), CURRENT).unwrap(),
            BootConfirmation::Confirmed {
                cleanup_warning: None
            }
        );
        assert!(!data_update.join("journal.json").exists());
        assert!(!app.join(work_name2).exists());
    }

    #[test]
    fn windows_verbatim_prefixes_match_disk_and_unc_prefixes() {
        use Prefix::*;
        use std::ffi::OsStr;

        assert!(windows_prefix_eq(VerbatimDisk(b'C'), Disk(b'c')));
        assert!(!windows_prefix_eq(VerbatimDisk(b'C'), Disk(b'D')));
        let unc = VerbatimUNC(OsStr::new("Server"), OsStr::new("Share"));
        assert!(windows_prefix_eq(
            unc,
            UNC(OsStr::new("server"), OsStr::new("SHARE"))
        ));
        assert!(!windows_prefix_eq(
            unc,
            UNC(OsStr::new("server"), OsStr::new("other"))
        ));
    }

    #[test]
    fn canonicalize_with_tail_rejects_nul() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing\0name");
        assert_eq!(
            canonicalize_with_tail(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn windows_path_components_ignore_trailing_dots_and_spaces() {
        let base = Path::new("assets");
        for name in ["assets.", "assets "] {
            let path = Path::new(name).join("theme.qss");
            assert_eq!(
                strip_prefix_components(&path, base, true),
                Some(PathBuf::from("theme.qss"))
            );
            assert!(strip_prefix_components(&path, base, false).is_none());
        }
    }

    #[test]
    fn h1_to_h5_m1_m2_journal_validation_phases_paths_and_recovery_block() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("앱폴더");
        let userdata = app.join("userdata");
        let data_update = userdata.join("data/update");
        fs::create_dir_all(&data_update).unwrap();
        fs::write(app.join("rusty-plumber"), b"bin-v1").unwrap();

        // H4: Standard Portable layout check accepts ONLY `<app>/userdata`.
        let app_canon = fs::canonicalize(&app).unwrap();
        assert!(is_standard_portable_userdata(&app_canon, &userdata).unwrap());
        assert!(!is_standard_portable_userdata(&app_canon, &userdata.join("nested")).unwrap());
        assert!(!is_standard_portable_userdata(&app_canon, &app.join("custom")).unwrap());
        assert!(!is_standard_portable_userdata(&app_canon, &dir.path().join("elsewhere")).unwrap());

        // M1: Multi-byte UTF-8 paths never panic in case-insensitive component prefix checks.
        let korean_log = app.join("로그폴더/테스트");
        fs::create_dir_all(&korean_log).unwrap();
        assert!(strip_prefix_components(&korean_log, &app, true).is_some());
        assert!(
            check_no_log_dir_collision(
                &app,
                &korean_log.to_string_lossy(),
                &["assets/theme.qss".into()]
            )
            .is_ok()
        );
        assert!(!app.join("assets").exists());
        for log_rel in ["assets", "missing/../assets"] {
            assert!(
                check_no_log_dir_collision(
                    &app,
                    &app.join(log_rel).to_string_lossy(),
                    &["assets/theme.qss".into()]
                )
                .is_err()
            );
        }

        // H1: Missing work/backup/marker or invalid paths in journal are rejected without deleting journal.
        let bad_hash_journal = UpdateJournal {
            version: next_version(1),
            previous_version: CURRENT.into(),
            work_name: ".update-missing".into(),
            phase: "replacing".into(),
            replaced_files: vec!["rusty-plumber".into()],
            replaced_file_hashes: HashMap::new(),
            replaced_new_file_hashes: HashMap::new(),
            boot_attempted: false,
            added_file_hashes: HashMap::from([("new.dll".into(), "not-hex".into())]),
            removed_file_hashes: HashMap::new(),
        };
        assert!(validate_journal(&bad_hash_journal).is_err());

        let missing_work_journal = UpdateJournal {
            version: next_version(1),
            previous_version: CURRENT.into(),
            work_name: ".update-missing".into(),
            phase: "replacing".into(),
            replaced_files: vec!["rusty-plumber".into()],
            replaced_file_hashes: HashMap::new(),
            replaced_new_file_hashes: HashMap::new(),
            boot_attempted: false,
            added_file_hashes: HashMap::new(),
            removed_file_hashes: HashMap::new(),
        };
        assert!(recover_from_journal(&app, &data_update, &missing_work_journal, "test").is_err());

        // H1: Symlinked ancestor directory under app is rejected during rollback!
        #[cfg(unix)]
        {
            let outside = dir.path().join("outside-target");
            fs::create_dir_all(&outside).unwrap();
            fs::write(outside.join("victim.dat"), b"victim-content").unwrap();
            let victim_hash = sha256_file(&outside.join("victim.dat")).unwrap();
            std::os::unix::fs::symlink(&outside, app.join("sublink")).unwrap();
            let wn = ".update-symtest";
            fs::create_dir_all(app.join(wn).join("backup")).unwrap();
            atomic_write_json(
                &app.join(wn).join("transaction.json"),
                &WorkMarker {
                    version: next_version(1),
                    previous_version: CURRENT.into(),
                    work_name: wn.into(),
                },
            )
            .unwrap();
            let sym_journal = UpdateJournal {
                version: next_version(1),
                previous_version: CURRENT.into(),
                work_name: wn.into(),
                phase: "rollback_required".into(),
                replaced_files: vec![],
                replaced_file_hashes: HashMap::new(),
                replaced_new_file_hashes: HashMap::new(),
                boot_attempted: false,
                added_file_hashes: HashMap::from([("sublink/victim.dat".into(), victim_hash)]),
                removed_file_hashes: HashMap::new(),
            };
            assert!(recover_from_journal(&app, &data_update, &sym_journal, "sym").is_err());
            assert_eq!(
                fs::read(outside.join("victim.dat")).unwrap(),
                b"victim-content"
            );
            let _ = fs::remove_file(app.join("sublink"));
            let _ = fs::remove_dir_all(app.join(wn));
        }

        // H3: `verifying` and `rollback_required` journals are NEVER confirmed as healthy boot!
        for phase in ["verifying", "rollback_required"] {
            let wn = format!(".update-{phase}");
            fs::write(app.join("rusty-plumber"), b"new-bin").unwrap();
            fs::create_dir_all(app.join(&wn).join("backup")).unwrap();
            fs::write(app.join(&wn).join("backup/rusty-plumber"), b"old-bin").unwrap();
            atomic_write_json(
                &app.join(&wn).join("transaction.json"),
                &WorkMarker {
                    version: CURRENT.into(),
                    previous_version: "0.0.1".into(),
                    work_name: wn.clone(),
                },
            )
            .unwrap();
            let j = UpdateJournal {
                version: CURRENT.into(),
                previous_version: "0.0.1".into(),
                work_name: wn.clone(),
                phase: phase.into(),
                replaced_files: vec!["rusty-plumber".into()],
                replaced_file_hashes: HashMap::from([(
                    "rusty-plumber".into(),
                    hex(&Sha256::digest(b"old-bin")),
                )]),
                replaced_new_file_hashes: HashMap::from([(
                    "rusty-plumber".into(),
                    hex(&Sha256::digest(b"new-bin")),
                )]),
                boot_attempted: false,
                added_file_hashes: HashMap::new(),
                removed_file_hashes: HashMap::new(),
            };
            atomic_write_json(&data_update.join("journal.json"), &j).unwrap();
            assert_eq!(
                confirm_journal_boot(&userdata, Some(&app), CURRENT).unwrap(),
                BootConfirmation::NotPending
            );
            assert!(data_update.join("journal.json").exists());
            assert!(matches!(
                inspect_journal_on_startup_with_policy(&userdata, Some(&app), CURRENT, true),
                JournalStartup::Recovered(_)
            ));
            assert_eq!(fs::read(app.join("rusty-plumber")).unwrap(), b"old-bin");
        }

        // M2: Unresolved/corrupt journal sets recovery_blocked, preserves error detail, and blocks checks/cancel!
        fs::write(data_update.join("journal.json"), b"{corrupt-json").unwrap();
        let (_pair, channel) = keypair();
        let hub = UpdateHub::new_with_app_dir(
            userdata.clone(),
            Some(app.clone()),
            Some(channel),
            true,
            MockTransport::new(),
        );
        let st = hub.status();
        assert_eq!(st.state, State::Error as u8);
        assert!(st.detail.contains("Corrupt update journal"));
        assert!(!st.can_self_install);
        assert!(!hub.check_at(false, true, now_unix().unwrap()));
        assert!(!hub.check_at(true, true, now_unix().unwrap()));
        assert!(!hub.download_update());
        assert!(!hub.cancel_staged_update());
        assert!(!hub.launch_staged_update_on_exit());
        assert!(hub.status().detail.contains("Corrupt update journal"));
        // Once unresolved journal is manually resolved/removed, cancel unblocks.
        fs::remove_file(data_update.join("journal.json")).unwrap();
        assert!(hub.cancel_staged_update());
        assert_eq!(hub.status().state, State::Idle as u8);
    }

    #[test]
    fn m4_m5_job_id_cancel_race_and_future_clock_clamp() {
        let v_next = next_version(1);
        let dir = tempfile::tempdir().unwrap();
        let (pair, channel) = keypair();
        let zip = sample_zip_for_target();
        let manifest = make_manifest_for(&v_next, TARGET.os, &zip);
        let (raw, sig) = sign_manifest(&pair, &manifest);

        let slow = MockTransport::with_delay(300);
        slow.set(&channel.manifest_url, raw.clone());
        slow.set(format!("{}.sig", channel.manifest_url), sig.clone());
        slow.set(&manifest.packages[0].url, zip.clone());

        let hub = UpdateHub::new_with_install(dir.path().to_path_buf(), Some(channel), true, slow);

        // M5 / ⑧: future timestamps clamped to 0.
        let future = now_unix().unwrap() + 10_000_000;
        hub.set_config(1, future, future);
        assert_eq!(hub.status().last_check, 0);
        assert_eq!(hub.status().last_attempt, 0);

        // ⑦: Start slow download, cancel, immediately start a fresh download -> old cancelled worker
        // MUST NOT delete the new worker's staged update!
        assert!(hub.check_at(true, true, now_unix().unwrap()));
        let st = wait_idle(&hub);
        assert_eq!(st.state, State::Available as u8);
        assert!(hub.download_update());
        assert!(hub.cancel_staged_update());
        assert_eq!(hub.status().state, State::Available as u8);
        assert!(hub.download_update());
        let st2 = wait_idle(&hub);
        assert_eq!(st2.state, State::Staged as u8);
        thread::sleep(std::time::Duration::from_millis(350));
        assert_eq!(hub.status().state, State::Staged as u8);
        assert!(
            update_dir(dir.path())
                .unwrap()
                .join("staged/package.zip")
                .exists()
        );
    }

    fn find_python3() -> Result<Option<(String, Vec<&'static str>)>, String> {
        let candidates: &[(&str, &[&str])] = if cfg!(windows) {
            &[("python3", &[]), ("python", &[]), ("py", &["-3"])]
        } else {
            &[("python3", &[])]
        };
        let mut last_err: Option<String> = None;
        for &(bin, prefix) in candidates {
            match Command::new(bin)
                .args(prefix)
                .args([
                    "-c",
                    "import sys; raise SystemExit(0 if sys.version_info[0] == 3 else 1)",
                ])
                .output()
            {
                Ok(out) if out.status.success() => {
                    return Ok(Some((bin.to_owned(), prefix.to_vec())));
                }
                Ok(out) => {
                    // On Windows, either Python name may resolve to a Microsoft Store alias.
                    if cfg!(windows)
                        && (bin == "python3" || bin == "python")
                        && out.status.code() == Some(9009)
                    {
                        continue;
                    }
                    last_err = Some(format!(
                        "{bin} exited with {}: {}",
                        out.status,
                        String::from_utf8_lossy(&out.stderr).trim()
                    ));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => {
                    last_err = Some(format!("failed to execute {bin}: {e}"));
                }
            }
        }
        if let Some(err) = last_err {
            Err(err)
        } else {
            Ok(None)
        }
    }

    fn find_openssl() -> Result<Option<PathBuf>, String> {
        let mut candidates = Vec::new();
        if let Some(configured) = std::env::var_os("OPENSSL_BIN").filter(|v| !v.is_empty()) {
            candidates.push(PathBuf::from(configured));
        }
        candidates.push(PathBuf::from("openssl"));
        if cfg!(windows) {
            for base in [
                std::env::var_os("ProgramFiles"),
                std::env::var_os("ProgramFiles(x86)"),
            ]
            .into_iter()
            .flatten()
            {
                let base = PathBuf::from(base);
                candidates.push(base.join("Git/usr/bin/openssl.exe"));
                candidates.push(base.join("OpenSSL-Win64/bin/openssl.exe"));
            }
        }
        let mut last_err: Option<String> = None;
        for bin in candidates {
            match Command::new(&bin).arg("version").output() {
                Ok(out) if out.status.success() => return Ok(Some(bin)),
                Ok(out) => {
                    last_err = Some(format!(
                        "{} exited with {}: {}",
                        bin.display(),
                        out.status,
                        String::from_utf8_lossy(&out.stderr).trim()
                    ));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => {
                    last_err = Some(format!("failed to execute {}: {e}", bin.display()));
                }
            }
        }
        if let Some(err) = last_err {
            Err(err)
        } else {
            Ok(None)
        }
    }

    #[test]
    fn l1_python_release_manifest_interoperates_with_rust_verifier_and_helper_ast() {
        let v_next = next_version(1);
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/release-manifest.py");
        assert!(script.is_file(), "Missing scripts/release-manifest.py");
        let require_interop = !cfg!(windows)
            || std::env::var_os("CI").is_some()
            || std::env::var_os("RP_REQUIRE_MANIFEST_INTEROP").is_some();
        let python = find_python3().unwrap_or_else(|e| {
            if require_interop {
                panic!("python3 probe failed: {e}");
            }
            None
        });
        let openssl = find_openssl().unwrap_or_else(|e| {
            if require_interop {
                panic!("openssl probe failed: {e}");
            }
            None
        });
        if require_interop {
            assert!(
                python.is_some(),
                "python3 is required for manifest interoperability test"
            );
            assert!(
                openssl.is_some(),
                "openssl is required for manifest interoperability test"
            );
        }
        if let (Some((py_bin, py_prefix)), Some(openssl_bin)) = (python, openssl) {
            let dir = tempfile::tempdir().unwrap();
            let priv_pem = dir.path().join("ed25519.pem");
            let pub_pem = dir.path().join("ed25519.pub.pem");
            assert!(
                Command::new(&openssl_bin)
                    .args(["genpkey", "-algorithm", "ED25519", "-out"])
                    .arg(&priv_pem)
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(
                Command::new(&openssl_bin)
                    .args(["pkey", "-in"])
                    .arg(&priv_pem)
                    .args(["-pubout", "-out"])
                    .arg(&pub_pem)
                    .status()
                    .unwrap()
                    .success()
            );
            let zip_path = dir.path().join(format!("rusty-plumber-{v_next}.zip"));
            fs::write(&zip_path, sample_zip_for_target()).unwrap();
            let manifest_path = dir.path().join("release-manifest.json");
            let sig_path = dir.path().join("release-manifest.json.sig");

            let pkg_arg = format!(
                "{}:{}:{}:{}",
                TARGET.os,
                TARGET.arch,
                FORMAT,
                zip_path.display()
            );
            assert!(
                Command::new(&py_bin)
                    .args(&py_prefix)
                    .arg(&script)
                    .env("OPENSSL_BIN", &openssl_bin)
                    .args([
                        "generate",
                        "--version",
                        &v_next,
                        "--channel",
                        "stable",
                        "--expires-days",
                        "30",
                        "--package",
                        &pkg_arg,
                        "--out"
                    ])
                    .arg(&manifest_path)
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(
                Command::new(&py_bin)
                    .args(&py_prefix)
                    .arg(&script)
                    .env("OPENSSL_BIN", &openssl_bin)
                    .args(["sign", "--manifest"])
                    .arg(&manifest_path)
                    .arg("--key")
                    .arg(&priv_pem)
                    .arg("--out")
                    .arg(&sig_path)
                    .status()
                    .unwrap()
                    .success()
            );
            let pub_hex_out = Command::new(&py_bin)
                .args(&py_prefix)
                .arg(&script)
                .env("OPENSSL_BIN", &openssl_bin)
                .args(["pubkey-hex", "--pubkey"])
                .arg(&pub_pem)
                .output()
                .unwrap();
            assert!(pub_hex_out.status.success());
            let pub_hex = String::from_utf8(pub_hex_out.stdout).unwrap();
            let key_pub_hex_out = Command::new(&py_bin)
                .args(&py_prefix)
                .arg(&script)
                .env("OPENSSL_BIN", &openssl_bin)
                .args(["pubkey-hex", "--key"])
                .arg(&priv_pem)
                .output()
                .unwrap();
            assert!(key_pub_hex_out.status.success());
            assert_eq!(
                String::from_utf8(key_pub_hex_out.stdout).unwrap().trim(),
                pub_hex.trim()
            );
            let channel = Channel::from_env(
                Some("https://github.com/cinornu/Rusty-Plumber/releases/latest/download/release-manifest.json"),
                Some(pub_hex.trim()),
                Some("stable"),
            )
            .unwrap();
            let signed = SignedManifest {
                manifest: fs::read_to_string(&manifest_path).unwrap(),
                signature: hex(&fs::read(&sig_path).unwrap()),
            };
            let rel = validate_release(&channel, signed, CURRENT, TARGET, now_unix().unwrap())
                .unwrap()
                .unwrap();
            assert_eq!(rel.version, v_next);

            // Negative interop check: filenames containing `#` are rejected by the generator
            // to stay consistent with Rust's URL validator (which rejects `%23`).
            let hash_zip = dir.path().join("a#b.zip");
            fs::write(&hash_zip, sample_zip_for_target()).unwrap();
            let bad_pkg_arg = format!(
                "{}:{}:{}:{}",
                TARGET.os,
                TARGET.arch,
                FORMAT,
                hash_zip.display()
            );
            let bad_out = dir.path().join("bad-manifest.json");
            let bad_status = Command::new(&py_bin)
                .args(&py_prefix)
                .arg(&script)
                .env("OPENSSL_BIN", &openssl_bin)
                .args([
                    "generate",
                    "--version",
                    &v_next,
                    "--channel",
                    "stable",
                    "--expires-days",
                    "30",
                    "--package",
                    &bad_pkg_arg,
                    "--out",
                ])
                .arg(&bad_out)
                .output()
                .unwrap();
            assert!(
                !bad_status.status.success(),
                "release-manifest.py must reject `#` in package filenames"
            );
        } else {
            eprintln!(
                "Skipping Python/OpenSSL release-manifest interoperability check on Windows (python3/openssl not found on PATH)."
            );
        }

        assert!(WINDOWS_HELPER.contains("Restrict-OwnerOnly"));
        assert!(WINDOWS_HELPER.contains("Write-TransactionMarker"));
        assert!(WINDOWS_HELPER.contains("Write-Journal 'replacing'"));
        assert!(WINDOWS_HELPER.contains("Write-Journal 'verifying'"));
        assert!(WINDOWS_HELPER.contains("Write-Journal 'pending_boot'"));
        assert!(WINDOWS_HELPER.contains("Write-Journal 'rollback_required'"));
        assert!(WINDOWS_HELPER.contains("--verify-install"));
        assert!(WINDOWS_HELPER.contains("ReadToEndAsync()"));
        assert!(WINDOWS_HELPER.contains("$probeOut.Trim() -ne ('rusty-plumber ' + $newVersion)"));
        assert!(WINDOWS_HELPER.contains("SetEquals"));
        assert!(WINDOWS_HELPER.contains("Write-RecoveryScript"));
        let start_marker = "$script = @'\n";
        let start_idx = WINDOWS_HELPER.find(start_marker).unwrap() + start_marker.len();
        let end_idx = WINDOWS_HELPER[start_idx..].find("\n'@").unwrap() + start_idx;
        let recover_script = &WINDOWS_HELPER[start_idx..end_idx];
        assert_eq!(recover_script, WINDOWS_RECOVERY_SCRIPT);
        assert!(recover_script.contains("Check-RelPath"));
        assert!(recover_script.contains("Check-Ancestors"));
        assert!(recover_script.contains("Probe-FileState"));
        assert!(recover_script.contains("replaced_file_hashes"));
        assert!(recover_script.contains("RP_UPDATE_WAIT_PID"));
        assert!(recover_script.contains("RP_UPDATE_DATA"));
        assert!(recover_script.contains("Backup file SHA-256 does not match original hash"));
        assert!(recover_script.contains("phase = 'rollback_required'"));
        assert!(recover_script.contains("transaction.json"));
        assert!(recover_script.contains("failed-version.json"));
        assert!(recover_script.contains("staged"));
        for (label, ps_src) in [
            ("WINDOWS_HELPER", WINDOWS_HELPER),
            ("recover-update.ps1", recover_script),
        ] {
            if let Ok(out) = Command::new("pwsh")
                .args([
                    "-NoLogo",
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "$err = $null; $tok = $null; [void][System.Management.Automation.Language.Parser]::ParseInput([Console]::In.ReadToEnd(), [ref]$tok, [ref]$err); if ($err.Count -gt 0) { $err | ForEach-Object { Write-Error $_.Message }; exit 1 }",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .and_then(|mut child| {
                    child
                        .stdin
                        .take()
                        .unwrap()
                        .write_all(ps_src.as_bytes())?;
                    child.wait_with_output()
                })
            {
                assert!(
                    out.status.success(),
                    "{label} PowerShell syntax error: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }
    }

    #[test]
    fn h1_h2_m1_m2_recovery_preserves_journal_on_hash_mismatch_symlink_and_failed_boot_confirm() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let userdata = app.join("userdata");
        let data_update = userdata.join("data/update");
        fs::create_dir_all(&data_update).unwrap();

        // H1: Missing backup with non-original target file fails recovery and preserves journal & work dir.
        let wn = ".update-hashcheck";
        let work = app.join(wn);
        fs::create_dir_all(work.join("backup")).unwrap();
        atomic_write_json(
            &work.join("transaction.json"),
            &WorkMarker {
                version: next_version(1),
                previous_version: CURRENT.into(),
                work_name: wn.into(),
            },
        )
        .unwrap();
        fs::write(app.join("rusty-plumber"), b"corrupt-new-binary").unwrap();
        let orig_hash = hex(&Sha256::digest(b"genuine-old-binary"));
        let j_mismatch = UpdateJournal {
            version: next_version(1),
            previous_version: CURRENT.into(),
            work_name: wn.into(),
            phase: "rollback_required".into(),
            replaced_files: vec!["rusty-plumber".into()],
            replaced_file_hashes: HashMap::from([("rusty-plumber".into(), orig_hash.clone())]),
            replaced_new_file_hashes: HashMap::new(),
            boot_attempted: false,
            added_file_hashes: HashMap::new(),
            removed_file_hashes: HashMap::new(),
        };
        atomic_write_json(&data_update.join("journal.json"), &j_mismatch).unwrap();
        assert!(recover_from_journal(&app, &data_update, &j_mismatch, "test").is_err());
        assert!(data_update.join("journal.json").exists());
        assert!(work.exists());

        // High 1: Missing original hash in replaced_file_hashes is rejected by validate_journal & recover_from_journal.
        let j_missing_hash = UpdateJournal {
            version: next_version(1),
            previous_version: CURRENT.into(),
            work_name: wn.into(),
            phase: "rollback_required".into(),
            replaced_files: vec!["rusty-plumber".into()],
            replaced_file_hashes: HashMap::new(),
            replaced_new_file_hashes: HashMap::new(),
            boot_attempted: false,
            added_file_hashes: HashMap::new(),
            removed_file_hashes: HashMap::new(),
        };
        assert!(validate_journal(&j_missing_hash).is_err());
        atomic_write_json(&data_update.join("journal.json"), &j_missing_hash).unwrap();
        assert!(recover_from_journal(&app, &data_update, &j_missing_hash, "test").is_err());
        assert!(data_update.join("journal.json").exists());
        assert!(work.exists());

        // High 3 + High 2: Corrupted backup file is rejected BEFORE deleting target file,
        // AND starting recovery on a `pending_boot` journal persists `rollback_required` before mutating files!
        fs::write(work.join("backup/rusty-plumber"), b"corrupted-backup-bytes").unwrap();
        fs::write(app.join("rusty-plumber"), b"intact-current-binary").unwrap();
        let j_corrupt_bak = UpdateJournal {
            version: CURRENT.into(),
            previous_version: "0.0.1".into(),
            work_name: wn.into(),
            phase: "pending_boot".into(),
            replaced_files: vec!["rusty-plumber".into()],
            replaced_file_hashes: HashMap::from([("rusty-plumber".into(), orig_hash.clone())]),
            replaced_new_file_hashes: HashMap::new(),
            boot_attempted: false,
            added_file_hashes: HashMap::new(),
            removed_file_hashes: HashMap::new(),
        };
        atomic_write_json(
            &work.join("transaction.json"),
            &WorkMarker {
                version: CURRENT.into(),
                previous_version: "0.0.1".into(),
                work_name: wn.into(),
            },
        )
        .unwrap();
        atomic_write_json(&data_update.join("journal.json"), &j_corrupt_bak).unwrap();
        assert!(recover_from_journal(&app, &data_update, &j_corrupt_bak, "manual").is_err());
        // Target file was NOT deleted before backup integrity check!
        assert_eq!(
            fs::read(app.join("rusty-plumber")).unwrap(),
            b"intact-current-binary"
        );
        // Journal was transitioned from `pending_boot` to `rollback_required` BEFORE mutation,
        // so next GUI boot cannot confirm and delete backup!
        let persisted_j: UpdateJournal =
            serde_json::from_slice(&fs::read(data_update.join("journal.json")).unwrap()).unwrap();
        assert_eq!(persisted_j.phase, "rollback_required");
        assert_eq!(
            confirm_journal_boot(&userdata, Some(&app), CURRENT).unwrap(),
            BootConfirmation::NotPending
        );
        assert!(work.exists());
        let _ = fs::remove_file(work.join("backup/rusty-plumber"));

        // M1: pending_boot journal blocks check_updates/download_update until confirm_healthy_startup succeeds,
        // and keeps recovery_blocked=true when confirmation fails (missing ownership marker).
        let _ = fs::remove_file(work.join("transaction.json"));
        let j_boot = UpdateJournal {
            version: CURRENT.into(),
            previous_version: "0.0.1".into(),
            work_name: wn.into(),
            phase: "pending_boot".into(),
            replaced_files: vec!["rusty-plumber".into()],
            replaced_file_hashes: HashMap::from([("rusty-plumber".into(), orig_hash.clone())]),
            replaced_new_file_hashes: HashMap::new(),
            boot_attempted: false,
            added_file_hashes: HashMap::new(),
            removed_file_hashes: HashMap::new(),
        };
        atomic_write_json(&data_update.join("journal.json"), &j_boot).unwrap();
        let (pair, channel) = keypair();
        let transport = MockTransport::new();
        let hub = UpdateHub::new_with_app_dir(
            userdata.clone(),
            Some(app.clone()),
            Some(channel.clone()),
            true,
            transport.clone(),
        );
        assert!(hub.status().recovery_blocked);
        assert!(!hub.check_at(true, true, now_unix().unwrap()));
        assert_eq!(transport.calls(), 0);
        hub.confirm_healthy_startup();
        let after = hub.status();
        assert!(after.recovery_blocked);
        assert_eq!(after.state, State::Error as u8);
        assert!(!hub.check_at(true, true, now_unix().unwrap()));
        assert!(!hub.download_update());
        assert!(data_update.join("journal.json").exists());

        // Medium: If a journal appears mid-check while auto mode is enabled, auto-download/staging is blocked!
        let dir_mid = tempfile::tempdir().unwrap();
        let root_mid = dir_mid.path().join("userdata");
        let mid_update = root_mid.join("data/update");
        fs::create_dir_all(&mid_update).unwrap();
        let v_next = next_version(1);
        let zip = sample_zip_for_target();
        let manifest = make_manifest_for(&v_next, TARGET.os, &zip);
        let (raw, sig) = sign_manifest(&pair, &manifest);
        let slow = MockTransport::with_delay(200);
        slow.set(&channel.manifest_url, raw);
        slow.set(format!("{}.sig", channel.manifest_url), sig);
        slow.set(&manifest.packages[0].url, zip);
        let hub_mid =
            UpdateHub::new_with_install(root_mid.clone(), Some(channel.clone()), true, slow);
        hub_mid.set_config(2, 0, 0);
        assert!(hub_mid.check_at(true, true, now_unix().unwrap()));
        // Inject a journal while manifest fetch is in flight.
        fs::write(mid_update.join("journal.json"), b"{pending}").unwrap();
        let mid_st = wait_idle(&hub_mid);
        assert!(mid_st.recovery_blocked);
        assert_eq!(mid_st.state, State::Error as u8);
        assert!(!mid_update.join("staged").exists());

        // H2: Symlinked userdata/data/update is rejected by update_dir() and blocks startup.
        #[cfg(unix)]
        {
            let dir2 = tempfile::tempdir().unwrap();
            let outside = dir2.path().join("outside");
            fs::create_dir_all(&outside).unwrap();
            let root2 = dir2.path().join("userdata");
            fs::create_dir_all(root2.join("data")).unwrap();
            std::os::unix::fs::symlink(&outside, root2.join("data/update")).unwrap();
            assert!(update_dir(&root2).is_err());
            assert!(matches!(
                inspect_journal_on_startup(&root2, None, CURRENT),
                JournalStartup::Blocked(_)
            ));
            let hub2 =
                UpdateHub::new_with_install(root2, Some(channel), true, MockTransport::new());
            assert!(hub2.status().recovery_blocked);
        }
    }

    #[test]
    fn high1_confirm_boot_rechecks_journal_under_lock_and_preserves_rollback_backup() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let userdata = app.join("userdata");
        let data_update = userdata.join("data/update");
        fs::create_dir_all(&data_update).unwrap();

        let wn = ".update-lockrace";
        let work = app.join(wn);
        fs::create_dir_all(work.join("backup")).unwrap();
        fs::write(work.join("backup/rusty-plumber"), b"old-good-binary").unwrap();
        fs::write(app.join("rusty-plumber"), b"new-binary").unwrap();
        atomic_write_json(
            &work.join("transaction.json"),
            &WorkMarker {
                version: CURRENT.into(),
                previous_version: "0.0.1".into(),
                work_name: wn.into(),
            },
        )
        .unwrap();

        let orig_hash = hex(&Sha256::digest(b"old-good-binary"));
        let mut journal = UpdateJournal {
            version: CURRENT.into(),
            previous_version: "0.0.1".into(),
            work_name: wn.into(),
            phase: "pending_boot".into(),
            replaced_files: vec!["rusty-plumber".into()],
            replaced_file_hashes: HashMap::from([("rusty-plumber".into(), orig_hash)]),
            replaced_new_file_hashes: HashMap::new(),
            boot_attempted: false,
            added_file_hashes: HashMap::new(),
            removed_file_hashes: HashMap::new(),
        };
        write_journal_atomic(&data_update.join("journal.json"), &journal).unwrap();

        // While another recovery holds .update-lock, confirm_journal_boot MUST fail and preserve backup & journal.
        let held_lock = acquire_app_update_lock(&app).unwrap();
        assert!(confirm_journal_boot(&userdata, Some(&app), CURRENT).is_err());
        assert!(data_update.join("journal.json").exists());
        assert!(work.join("backup/rusty-plumber").exists());

        // Simulate recovery transitioning journal to rollback_required and failing before releasing lock.
        journal.phase = "rollback_required".into();
        write_journal_atomic(&data_update.join("journal.json"), &journal).unwrap();
        drop(held_lock);

        // Once lock is released, confirm_journal_boot re-reads journal under lock and MUST NOT delete backup.
        assert_eq!(
            confirm_journal_boot(&userdata, Some(&app), CURRENT).unwrap(),
            BootConfirmation::NotPending
        );
        assert!(data_update.join("journal.json").exists());
        assert!(work.join("backup/rusty-plumber").exists());
        assert_eq!(
            fs::read(work.join("backup/rusty-plumber")).unwrap(),
            b"old-good-binary"
        );

        // High 1 (re-review): startup lock contention MUST NOT write failed-version.json or last-error.txt,
        // and a verifying -> pending_boot transition before lock acquisition MUST NOT be rolled back!
        let mut verifying_j = journal.clone();
        verifying_j.phase = "verifying".into();
        write_journal_atomic(&data_update.join("journal.json"), &verifying_j).unwrap();
        let _ = fs::remove_file(data_update.join("failed-version.json"));
        let _ = fs::remove_file(data_update.join("last-error.txt"));

        let held_lock2 = acquire_app_update_lock(&app).unwrap();
        assert!(matches!(
            inspect_journal_on_startup(&userdata, Some(&app), CURRENT),
            JournalStartup::Blocked(_)
        ));
        assert!(!data_update.join("failed-version.json").exists());
        assert!(!data_update.join("last-error.txt").exists());
        assert_eq!(fs::read(app.join("rusty-plumber")).unwrap(), b"new-binary");

        // Helper completes --verify-install -> writes pending_boot and releases lock.
        let mut pending_j = verifying_j.clone();
        pending_j.phase = "pending_boot".into();
        write_journal_atomic(&data_update.join("journal.json"), &pending_j).unwrap();
        drop(held_lock2);

        // Startup re-reads journal INSIDE the lock -> recognizes PendingBoot, NEVER rolls back!
        assert_eq!(
            inspect_journal_on_startup(&userdata, Some(&app), CURRENT),
            JournalStartup::PendingBoot
        );
        assert_eq!(fs::read(app.join("rusty-plumber")).unwrap(), b"new-binary");
        assert!(!data_update.join("failed-version.json").exists());

        // Even a stale pre-lock verifying snapshot passed directly to recover_from_journal is rejected!
        assert!(recover_from_journal(&app, &data_update, &verifying_j, "stale").is_err());
        assert_eq!(fs::read(app.join("rusty-plumber")).unwrap(), b"new-binary");
        assert!(!data_update.join("failed-version.json").exists());

        // WINDOWS_RECOVERY_SCRIPT acquires .update-lock BEFORE reading journal.json.
        let lock_idx = WINDOWS_RECOVERY_SCRIPT
            .find("[IO.File]::Open($lockPath, 'OpenOrCreate', 'ReadWrite', 'None')")
            .unwrap();
        let read_idx = WINDOWS_RECOVERY_SCRIPT
            .find("Get-Content -LiteralPath $journalFile -Raw")
            .unwrap();
        assert!(lock_idx < read_idx);
    }

    #[test]
    fn high2_apply_staged_files_refuses_to_overwrite_existing_journal() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let userdata = app.join("userdata");
        let data_update = userdata.join("data/update");
        fs::create_dir_all(&data_update).unwrap();
        fs::write(app.join("rusty-plumber"), b"v1-binary").unwrap();

        // Existing unrecovered journal + backup from a prior interrupted update.
        let prev_work = app.join(".update-prev");
        fs::create_dir_all(prev_work.join("backup")).unwrap();
        fs::write(prev_work.join("backup/rusty-plumber"), b"v0-good-backup").unwrap();
        let orig_hash = hex(&Sha256::digest(b"v0-good-backup"));
        let prev_journal = UpdateJournal {
            version: next_version(1),
            previous_version: CURRENT.into(),
            work_name: ".update-prev".into(),
            phase: "rollback_required".into(),
            replaced_files: vec!["rusty-plumber".into()],
            replaced_file_hashes: HashMap::from([("rusty-plumber".into(), orig_hash)]),
            replaced_new_file_hashes: HashMap::new(),
            boot_attempted: false,
            added_file_hashes: HashMap::new(),
            removed_file_hashes: HashMap::new(),
        };
        write_journal_atomic(&data_update.join("journal.json"), &prev_journal).unwrap();
        let prev_journal_bytes = fs::read(data_update.join("journal.json")).unwrap();
        write_failed_version(&data_update, &next_version(1), "previous failure").unwrap();
        let prev_failed_bytes = fs::read(data_update.join("failed-version.json")).unwrap();

        // Second concurrent update attempt prepares a new work dir and tries to apply.
        let next_work = app.join(".update-second");
        fs::create_dir_all(next_work.join("extracted")).unwrap();
        fs::write(next_work.join("extracted/rusty-plumber"), b"v2-binary").unwrap();

        let err = apply_staged_files(
            &app,
            ".update-second",
            &data_update,
            &next_version(2),
            &["rusty-plumber".into()],
            "",
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);

        // Existing journal, backup, failed-version, and app binary are completely untouched.
        assert_eq!(
            fs::read(data_update.join("journal.json")).unwrap(),
            prev_journal_bytes
        );
        assert_eq!(
            fs::read(prev_work.join("backup/rusty-plumber")).unwrap(),
            b"v0-good-backup"
        );
        assert_eq!(
            fs::read(data_update.join("failed-version.json")).unwrap(),
            prev_failed_bytes
        );
        assert_eq!(fs::read(app.join("rusty-plumber")).unwrap(), b"v1-binary");
        assert!(!next_work.join("transaction.json").exists());

        // WINDOWS_HELPER defaults $abortUntouched = $true BEFORE try, and only clears it AFTER both
        // acquiring .update-lock AND confirming journal.json is missing; catch checks $abortUntouched first.
        let init_untouched = WINDOWS_HELPER.find("$abortUntouched = $true").unwrap();
        let try_idx = WINDOWS_HELPER.find("\ntry {").unwrap();
        let lock_idx = WINDOWS_HELPER.find("$lockAcquired = $true").unwrap();
        let probe_idx = WINDOWS_HELPER
            .find("if ((Probe-FileState $journalFile) -ne 'missing')")
            .unwrap();
        let clear_untouched = WINDOWS_HELPER.find("$abortUntouched = $false").unwrap();
        let write_idx = WINDOWS_HELPER.find("Write-Journal 'replacing'").unwrap();
        let catch_body = &WINDOWS_HELPER[WINDOWS_HELPER.find("\n} catch {\n").unwrap()..];
        let catch_abort = catch_body.find("if ($abortUntouched)").unwrap();
        let write_failed = catch_body.find("Write-FileAtomic $failedFile").unwrap();
        let write_error = catch_body.find("Write-FileAtomic $errorFile").unwrap();
        let delete_stage = catch_body
            .find("[IO.Directory]::Delete($stage, $true)")
            .unwrap();
        assert!(init_untouched < try_idx);
        assert!(try_idx < lock_idx && lock_idx < probe_idx);
        assert!(probe_idx < clear_untouched && clear_untouched < write_idx);
        assert!(
            catch_abort < write_failed && catch_abort < write_error && catch_abort < delete_stage
        );
    }

    #[test]
    fn medium1_journal_size_limit_checked_before_swap_and_matches_reader() {
        let dummy_hash = "a".repeat(64);

        // 1. Exceeding MAX_PACKAGE_FILES is rejected by validate_journal & serialize_journal_checked.
        let mut too_many = HashMap::with_capacity(MAX_PACKAGE_FILES + 1);
        for i in 0..=MAX_PACKAGE_FILES {
            too_many.insert(format!("f{i}.bin"), dummy_hash.clone());
        }
        let j_too_many = UpdateJournal {
            version: next_version(1),
            previous_version: CURRENT.into(),
            work_name: ".update-count".into(),
            phase: "replacing".into(),
            replaced_files: Vec::new(),
            replaced_file_hashes: HashMap::new(),
            replaced_new_file_hashes: HashMap::new(),
            boot_attempted: false,
            added_file_hashes: too_many,
            removed_file_hashes: HashMap::new(),
        };
        assert!(validate_journal(&j_too_many).is_err());
        assert!(serialize_journal_checked(&j_too_many).is_err());

        // 2. Within MAX_PACKAGE_FILES, but serialized size exceeds JOURNAL_LIMIT - JOURNAL_PHASE_SLACK:
        //    rejected BEFORE writing journal or mutating any files.
        let long_seg = "p".repeat(200);
        let mut oversized_files = Vec::new();
        let mut oversized_hashes = HashMap::new();
        // ~900 bytes per entry in replaced_files + replaced_file_hashes -> 5000 entries (~4.5 MiB) > 4 MiB.
        for i in 0..5_000 {
            let rel = format!("{long_seg}/{long_seg}/file_{i:04}.bin");
            oversized_files.push(rel.clone());
            oversized_hashes.insert(rel, dummy_hash.clone());
        }
        let j_oversized = UpdateJournal {
            version: next_version(1),
            previous_version: CURRENT.into(),
            work_name: ".update-oversized".into(),
            phase: "replacing".into(),
            replaced_files: oversized_files,
            replaced_file_hashes: oversized_hashes,
            replaced_new_file_hashes: HashMap::new(),
            boot_attempted: false,
            added_file_hashes: HashMap::new(),
            removed_file_hashes: HashMap::new(),
        };
        assert!(validate_journal(&j_oversized).is_ok());
        assert!(serialize_journal_checked(&j_oversized).is_err());

        // 3. Journal just below (JOURNAL_LIMIT - JOURNAL_PHASE_SLACK) succeeds for "replacing"
        //    AND remains readable under JOURNAL_LIMIT after transitioning to "rollback_required".
        let dir = tempfile::tempdir().unwrap();
        let j_path = dir.path().join("journal.json");
        let mut near_files = Vec::new();
        let mut near_hashes = HashMap::new();
        for i in 0..4_600 {
            let rel = format!("{long_seg}/{long_seg}/file_{i:04}.bin");
            near_files.push(rel.clone());
            near_hashes.insert(rel, dummy_hash.clone());
        }
        let mut j_near = UpdateJournal {
            version: next_version(1),
            previous_version: CURRENT.into(),
            work_name: ".update-near".into(),
            phase: "replacing".into(),
            replaced_files: near_files,
            replaced_file_hashes: near_hashes,
            replaced_new_file_hashes: HashMap::new(),
            boot_attempted: false,
            added_file_hashes: HashMap::new(),
            removed_file_hashes: HashMap::new(),
        };
        let bytes_replacing = serialize_journal_checked(&j_near).unwrap();
        assert!((bytes_replacing.len() as u64) <= JOURNAL_LIMIT - JOURNAL_PHASE_SLACK);
        assert!((bytes_replacing.len() as u64) > 4_000_000);
        j_near.phase = "rollback_required".into();
        write_journal_atomic(&j_path, &j_near).unwrap();
        let read_back = read_limited(&j_path, JOURNAL_LIMIT).unwrap();
        let parsed: UpdateJournal = serde_json::from_slice(&read_back).unwrap();
        assert_eq!(parsed.phase, "rollback_required");
        assert_eq!(parsed.replaced_files.len(), 4_600);

        // 4. apply_staged_files refuses an oversized journal BEFORE moving any file or writing journal.json.
        let app = dir.path().join("app");
        let data_update = app.join("userdata/data/update");
        let work = app.join(".update-bigswap");
        fs::create_dir_all(&data_update).unwrap();
        fs::create_dir_all(work.join("extracted")).unwrap();
        fs::write(app.join("rusty-plumber"), b"keep-intact").unwrap();
        fs::write(work.join("extracted/rusty-plumber"), b"new-bin").unwrap();
        let mut expected = vec!["rusty-plumber".to_owned()];
        // ~910 bytes per added_file_hashes entry with 4x200-char dirs -> 5000 entries > 4 MiB (~4.8 MiB).
        let dir_seg = "d".repeat(200);
        let deep_parent = format!("{dir_seg}/{dir_seg}/{dir_seg}/{dir_seg}");
        fs::create_dir_all(work.join("extracted").join(&deep_parent)).unwrap();
        for i in 0..4_900 {
            let rel = format!("{deep_parent}/f_{i:04}.dat");
            fs::write(work.join("extracted").join(&rel), b"x").unwrap();
            expected.push(rel);
        }
        let err = apply_staged_files(
            &app,
            ".update-bigswap",
            &data_update,
            &next_version(1),
            &expected,
            "",
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(!data_update.join("journal.json").exists());
        assert!(!work.join("transaction.json").exists());
        assert_eq!(fs::read(app.join("rusty-plumber")).unwrap(), b"keep-intact");

        // 5. PowerShell scripts enforce matching 4 MiB / 8192 limits and compact JSON.
        assert!(WINDOWS_HELPER.contains("Serialize-Journal"));
        assert!(WINDOWS_HELPER.contains("ConvertTo-Json -Depth 4 -Compress"));
        assert!(WINDOWS_HELPER.contains("4194304"));
        assert!(WINDOWS_HELPER.contains("8192"));
        assert!(WINDOWS_RECOVERY_SCRIPT.contains("4194304"));
        assert!(WINDOWS_RECOVERY_SCRIPT.contains("8192"));
        assert!(WINDOWS_RECOVERY_SCRIPT.contains("ConvertTo-Json -Depth 4 -Compress"));
    }
    fn audit1_install(work_name: &str, app: &Path, data_update: &Path) {
        let extract = app.join(work_name).join("extracted");
        fs::create_dir_all(&extract).unwrap();
        fs::create_dir_all(data_update).unwrap();
        fs::write(app.join("client.bin"), b"known original").unwrap();
        fs::write(extract.join("client.bin"), b"known replacement").unwrap();
        fs::write(extract.join("helper.bin"), b"known addition").unwrap();
        apply_staged_files(
            app,
            work_name,
            data_update,
            CURRENT,
            &["client.bin".into(), "helper.bin".into()],
            "",
        )
        .unwrap();
    }

    #[test]
    fn audit1_h1_unconfirmed_gui_boot_recovers_and_healthy_boot_does_not() {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path();
        let root = app.join("userdata");
        let dir = root.join("data/update");

        audit1_install(".update-unconfirmed", app, &dir);
        let attempt = begin_gui_boot(app, &dir, CURRENT, |journal| {
            assert!(!journal.boot_attempted);
            Ok(())
        })
        .unwrap()
        .unwrap();
        assert!(!attempt.was_attempted);
        assert!(begin_gui_boot(app, &dir, CURRENT, |_| Ok(())).is_err());
        let stored: UpdateJournal =
            serde_json::from_slice(&fs::read(dir.join("journal.json")).unwrap()).unwrap();
        assert!(stored.boot_attempted);
        // Simulate death before the GUI returns: the next start must not try to confirm again.
        drop(attempt);
        let retry = begin_gui_boot(app, &dir, CURRENT, |_| Ok(()))
            .unwrap()
            .unwrap();
        assert!(retry.was_attempted);
        assert!(recover_unconfirmed_gui_boot(app, &dir, &retry).unwrap());
        assert_eq!(fs::read(app.join("client.bin")).unwrap(), b"known original");
        assert!(!app.join("helper.bin").exists());
        assert!(!dir.join("journal.json").exists());
        drop(retry);

        fs::remove_file(dir.join("failed-version.json")).unwrap();
        audit1_install(".update-healthy", app, &dir);
        let healthy = begin_gui_boot(app, &dir, CURRENT, |_| Ok(()))
            .unwrap()
            .unwrap();
        assert_eq!(
            confirm_journal_boot(&root, Some(app), CURRENT).unwrap(),
            BootConfirmation::Confirmed {
                cleanup_warning: None
            }
        );
        assert!(!recover_unconfirmed_gui_boot(app, &dir, &healthy).unwrap());
        assert_eq!(
            fs::read(app.join("client.bin")).unwrap(),
            b"known replacement"
        );
        assert!(WINDOWS_RECOVERY_SCRIPT.contains("$j.boot_attempted -ne $true"));
        assert!(WINDOWS_RECOVERY_SCRIPT.contains("while (!$caller.WaitForExit(1000))"));
    }

    #[test]
    fn audit1_h2_changed_added_and_replaced_targets_leave_rollback_incomplete() {
        for changed in ["client.bin", "helper.bin"] {
            let temp = tempfile::tempdir().unwrap();
            let app = temp.path();
            let dir = app.join("userdata/data/update");
            audit1_install(".update-conflict", app, &dir);
            let journal_path = dir.join("journal.json");
            let journal: UpdateJournal =
                serde_json::from_slice(&fs::read(&journal_path).unwrap()).unwrap();
            assert_eq!(
                journal.replaced_new_file_hashes["client.bin"],
                hex(&Sha256::digest(b"known replacement"))
            );
            fs::write(app.join(changed), b"user content").unwrap();
            let err = recover_from_journal(app, &dir, &journal, "test conflict").unwrap_err();
            assert!(err.to_string().contains(changed));
            assert_eq!(fs::read(app.join(changed)).unwrap(), b"user content");
            let saved: UpdateJournal =
                serde_json::from_slice(&fs::read(&journal_path).unwrap()).unwrap();
            assert_eq!(saved.phase, "rollback_required");
            if changed == "client.bin" {
                assert_eq!(
                    fs::read(app.join(".update-conflict/backup/client.bin")).unwrap(),
                    b"known original"
                );
            }
        }
    }

    #[test]
    fn audit1_m1_corrupt_failed_record_blocks_automatic_staging() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dir = update_dir(root).unwrap();
        assert!(read_failed_version(&dir).unwrap().is_none());
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir(dir.join("failed-version.json")).unwrap();
        assert!(read_failed_version(&dir).is_err());
        fs::remove_dir(dir.join("failed-version.json")).unwrap();
        let version = next_version(1);
        let reason = "\u{0001}😀".repeat(2048);
        write_failed_version(&dir, &version, &reason).unwrap();
        assert!(
            fs::metadata(dir.join("failed-version.json")).unwrap().len() <= FAILED_VERSION_LIMIT
        );
        assert_eq!(
            read_failed_version(&dir)
                .unwrap()
                .unwrap()
                .reason
                .chars()
                .count(),
            512
        );
        fs::write(dir.join("failed-version.json"), "{corrupt").unwrap();

        let transport = MockTransport::new();
        let (pair, channel) = keypair();
        let zip = sample_zip_for_target();
        let manifest = make_manifest_for(&version, TARGET.os, &zip);
        let (raw, sig) = sign_manifest(&pair, &manifest);
        transport.set(&channel.manifest_url, raw);
        transport.set(format!("{}.sig", channel.manifest_url), sig);
        transport.set(&manifest.packages[0].url, zip);
        let hub =
            UpdateHub::new_with_install(root.to_path_buf(), Some(channel), true, transport.clone());
        hub.set_config(2, 0, 0);
        assert!(hub.check_updates(true, true));
        let state = wait_idle(&hub);
        assert_eq!(state.state, State::Available as u8);
        assert!(state.detail.contains("automatic installation is disabled"));
        assert_eq!(transport.calls(), 3); // manifest, signature, release notes; no package
        assert!(!dir.join("staged").exists());
        assert_eq!(
            fs::read(dir.join("failed-version.json")).unwrap(),
            b"{corrupt"
        );
        assert!(WINDOWS_HELPER.contains("UTF8.GetByteCount($failedObj) -gt 4096"));
    }

    #[test]
    fn audit1_m2_confirmed_install_with_cleanup_failure_is_not_recovery_blocked() {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path();
        let root = app.join("userdata");
        let dir = root.join("data/update");
        audit1_install(".update-cleanup", app, &dir);
        // An unexpected directory cannot be deleted by the auxiliary-file cleanup.
        fs::create_dir(dir.join("recover-update.ps1")).unwrap();
        let (_, channel) = keypair();
        let hub = UpdateHub::new_with_app_dir(
            root,
            Some(app.to_path_buf()),
            Some(channel),
            true,
            MockTransport::new(),
        );
        hub.confirm_healthy_startup();
        assert!(!dir.join("journal.json").exists());
        assert!(!hub.state.lock().unwrap().recovery_blocked);
        let status = hub.status();
        assert_eq!(status.state, State::Idle as u8);
        assert!(status.detail.contains("installed successfully"));
        assert!(status.detail.contains("could not be cleaned up"));
        assert!(!status.detail.contains("manual recovery"));
        // Background checks can update detail independently without clearing the cleanup warning.
        hub.state.lock().unwrap().detail = "Checking for updates".into();
        assert!(hub.status().detail.contains("could not be cleaned up"));
    }

    #[test]
    fn audit1_l1_manifest_rejects_untrusted_clock_and_excessive_future_publication() {
        assert!(unix_timestamp(UNIX_EPOCH - std::time::Duration::from_secs(1)).is_err());
        assert!(unix_timestamp(UNIX_EPOCH).is_err());
        let (pair, channel) = keypair();
        let manifest = make_manifest_for(&next_version(1), TARGET.os, &sample_zip_for_target());
        let published = parse_utc_timestamp(&manifest.published_at).unwrap();
        let (raw, sig) = sign_manifest(&pair, &manifest);
        let validate_at = |now| {
            validate_release(
                &channel,
                SignedManifest {
                    manifest: String::from_utf8(raw.clone()).unwrap(),
                    signature: hex(&sig),
                },
                CURRENT,
                TARGET,
                now,
            )
        };
        assert!(matches!(validate_at(0), Err(e) if e.to_string().contains("System clock")));
        assert!(matches!(
            validate_at(published - FUTURE_CLOCK_SKEW_SECS - 1),
            Err(e) if e.to_string().contains("published_at")
        ));
        assert!(
            validate_at(published - FUTURE_CLOCK_SKEW_SECS)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn m3_static_update_moves_allowlisted_legacy_qt_files_to_backup_and_cleans_on_confirm() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let root = app.join("userdata");
        let data_update = root.join("data/update");
        let work = app.join(".update-static-m3");
        fs::create_dir_all(&data_update).unwrap();
        fs::create_dir_all(app.join("platforms")).unwrap();
        fs::create_dir_all(app.join("translations")).unwrap();
        fs::create_dir_all(work.join("extracted")).unwrap();

        // Populate a legacy dynamic-Qt Portable install plus user files & userdata.
        fs::write(app.join("rusty-plumber.exe"), b"old-dynamic-exe").unwrap();
        for &rel in LEGACY_DYNAMIC_QT_FILES {
            fs::write(app.join(rel), format!("legacy:{rel}")).unwrap();
        }
        fs::write(app.join("qt.conf"), b"[Paths]\r\nPrefix=.\r\n").unwrap();
        fs::write(app.join("custom.dll"), b"user-extra-dll").unwrap();
        fs::write(app.join("platforms/user-keep.txt"), b"keep-platforms-dir").unwrap();
        fs::write(root.join("settings.toml"), b"complete = true\n").unwrap();

        // Incoming static-Qt release has NO Qt DLLs and NO qt.conf.
        fs::write(work.join("extracted/rusty-plumber.exe"), b"new-static-exe").unwrap();
        fs::write(work.join("extracted/THIRD_PARTY.md"), b"updated notices").unwrap();
        let expected = vec!["rusty-plumber.exe".to_owned(), "THIRD_PARTY.md".to_owned()];

        apply_staged_files(
            &app,
            ".update-static-m3",
            &data_update,
            CURRENT,
            &expected,
            "",
        )
        .unwrap();

        let journal: UpdateJournal =
            serde_json::from_slice(&fs::read(data_update.join("journal.json")).unwrap()).unwrap();
        assert_eq!(journal.phase, "pending_boot");
        assert_eq!(
            journal.removed_file_hashes.len(),
            LEGACY_DYNAMIC_QT_FILES.len() + 1
        );
        for &rel in LEGACY_DYNAMIC_QT_FILES {
            assert!(!app.join(rel).exists(), "{rel} should be moved out of app");
            assert!(
                work.join("backup").join(rel).exists(),
                "{rel} should be backed up"
            );
            assert_eq!(
                journal.removed_file_hashes[rel],
                hex(&Sha256::digest(format!("legacy:{rel}").as_bytes()))
            );
        }
        assert!(!app.join("qt.conf").exists());
        assert!(work.join("backup/qt.conf").exists());
        // User files and userdata are completely untouched.
        assert_eq!(fs::read(app.join("custom.dll")).unwrap(), b"user-extra-dll");
        assert_eq!(
            fs::read(app.join("platforms/user-keep.txt")).unwrap(),
            b"keep-platforms-dir"
        );
        assert_eq!(
            fs::read(root.join("settings.toml")).unwrap(),
            b"complete = true\n"
        );

        // Confirming healthy GUI boot deletes backup/work and removes empty translations/ only.
        assert_eq!(
            confirm_journal_boot(&root, Some(&app), CURRENT).unwrap(),
            BootConfirmation::Confirmed {
                cleanup_warning: None
            }
        );
        assert!(!work.exists());
        assert!(!app.join("translations").exists());
        assert!(app.join("platforms").exists());
        assert_eq!(
            fs::read(app.join("platforms/user-keep.txt")).unwrap(),
            b"keep-platforms-dir"
        );
    }

    #[test]
    fn m3_custom_qt_conf_and_dynamic_update_do_not_remove_qt_files() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let data_update = app.join("userdata/data/update");
        let work = app.join(".update-custom-conf");
        fs::create_dir_all(&data_update).unwrap();
        fs::create_dir_all(work.join("extracted")).unwrap();

        fs::write(app.join("rusty-plumber.exe"), b"old-exe").unwrap();
        fs::write(app.join("Qt6Core.dll"), b"old-core").unwrap();
        fs::write(app.join("qt.conf"), b"[Paths]\nPrefix=custom\n").unwrap();
        fs::write(work.join("extracted/rusty-plumber.exe"), b"new-static-exe").unwrap();

        apply_staged_files(
            &app,
            ".update-custom-conf",
            &data_update,
            CURRENT,
            &["rusty-plumber.exe".to_owned()],
            "",
        )
        .unwrap();
        let journal: UpdateJournal =
            serde_json::from_slice(&fs::read(data_update.join("journal.json")).unwrap()).unwrap();
        assert!(journal.removed_file_hashes.contains_key("Qt6Core.dll"));
        assert!(!journal.removed_file_hashes.contains_key("qt.conf"));
        assert_eq!(
            fs::read(app.join("qt.conf")).unwrap(),
            b"[Paths]\nPrefix=custom\n"
        );

        // Dynamic -> dynamic update (incoming has Qt6Core.dll) must NOT populate removed_file_hashes.
        let app2 = dir.path().join("app2");
        let data_update2 = app2.join("userdata/data/update");
        let work2 = app2.join(".update-dyn");
        fs::create_dir_all(&data_update2).unwrap();
        fs::create_dir_all(app2.join("translations")).unwrap();
        fs::create_dir_all(work2.join("extracted")).unwrap();
        fs::write(app2.join("rusty-plumber.exe"), b"old").unwrap();
        fs::write(app2.join("Qt6Core.dll"), b"old-core").unwrap();
        fs::write(app2.join("translations/qtbase_ko.qm"), b"old-ko").unwrap();
        fs::write(work2.join("extracted/rusty-plumber.exe"), b"new").unwrap();
        fs::write(work2.join("extracted/Qt6Core.dll"), b"new-core").unwrap();
        apply_staged_files(
            &app2,
            ".update-dyn",
            &data_update2,
            CURRENT,
            &["rusty-plumber.exe".to_owned(), "Qt6Core.dll".to_owned()],
            "",
        )
        .unwrap();
        let j2: UpdateJournal =
            serde_json::from_slice(&fs::read(data_update2.join("journal.json")).unwrap()).unwrap();
        assert!(j2.removed_file_hashes.is_empty());
        assert!(app2.join("translations/qtbase_ko.qm").exists());
    }

    #[test]
    fn m3_rollback_restores_removed_legacy_qt_files_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let data_update = app.join("userdata/data/update");
        let work = app.join(".update-rb-m3");
        fs::create_dir_all(&data_update).unwrap();
        fs::create_dir_all(app.join("platforms")).unwrap();
        fs::create_dir_all(work.join("extracted")).unwrap();

        fs::write(app.join("rusty-plumber.exe"), b"old-dyn-exe").unwrap();
        fs::write(app.join("Qt6Core.dll"), b"orig-core-dll").unwrap();
        fs::write(app.join("platforms/qwindows.dll"), b"orig-qwin-dll").unwrap();
        fs::write(app.join("qt.conf"), b"[Paths]\nPrefix=.\n").unwrap();
        fs::write(work.join("extracted/rusty-plumber.exe"), b"new-static-exe").unwrap();

        apply_staged_files(
            &app,
            ".update-rb-m3",
            &data_update,
            &next_version(1),
            &["rusty-plumber.exe".to_owned()],
            "",
        )
        .unwrap();
        let journal: UpdateJournal =
            serde_json::from_slice(&fs::read(data_update.join("journal.json")).unwrap()).unwrap();
        assert_eq!(journal.removed_file_hashes.len(), 3);

        // Simulate partial prior rollback: Qt6Core.dll already restored, rest still in backup.
        fs::rename(work.join("backup/Qt6Core.dll"), app.join("Qt6Core.dll")).unwrap();
        recover_from_journal(&app, &data_update, &journal, "simulated failure").unwrap();
        assert_eq!(
            fs::read(app.join("rusty-plumber.exe")).unwrap(),
            b"old-dyn-exe"
        );
        assert_eq!(fs::read(app.join("Qt6Core.dll")).unwrap(), b"orig-core-dll");
        assert_eq!(
            fs::read(app.join("platforms/qwindows.dll")).unwrap(),
            b"orig-qwin-dll"
        );
        assert_eq!(
            fs::read(app.join("qt.conf")).unwrap(),
            b"[Paths]\nPrefix=.\n"
        );
        assert!(!data_update.join("journal.json").exists());
    }

    #[test]
    fn m3_rollback_preserves_unexpected_file_at_removed_path() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let data_update = app.join("userdata/data/update");
        let work = app.join(".update-rb-conflict");
        fs::create_dir_all(&data_update).unwrap();
        fs::create_dir_all(work.join("extracted")).unwrap();

        fs::write(app.join("rusty-plumber.exe"), b"old-exe").unwrap();
        fs::write(app.join("Qt6Core.dll"), b"orig-core").unwrap();
        fs::write(work.join("extracted/rusty-plumber.exe"), b"new-static").unwrap();
        apply_staged_files(
            &app,
            ".update-rb-conflict",
            &data_update,
            &next_version(1),
            &["rusty-plumber.exe".to_owned()],
            "",
        )
        .unwrap();
        let journal: UpdateJournal =
            serde_json::from_slice(&fs::read(data_update.join("journal.json")).unwrap()).unwrap();

        // User drops an unrelated file at Qt6Core.dll before rollback.
        fs::write(app.join("Qt6Core.dll"), b"user-placed-file").unwrap();
        let err = recover_from_journal(&app, &data_update, &journal, "conflict").unwrap_err();
        assert!(err.to_string().contains("Qt6Core.dll"));
        assert_eq!(
            fs::read(app.join("Qt6Core.dll")).unwrap(),
            b"user-placed-file"
        );
        assert_eq!(fs::read(app.join("rusty-plumber.exe")).unwrap(), b"old-exe");
        assert!(data_update.join("journal.json").exists());
    }

    #[test]
    fn m3_validate_journal_and_powershell_parity_for_removed_file_hashes() {
        let valid_hash = "b".repeat(64);
        let disallowed = UpdateJournal {
            version: next_version(1),
            previous_version: CURRENT.into(),
            work_name: ".update-bad-rm".into(),
            phase: "replacing".into(),
            replaced_files: vec!["rusty-plumber.exe".into()],
            replaced_file_hashes: HashMap::from([("rusty-plumber.exe".into(), valid_hash.clone())]),
            replaced_new_file_hashes: HashMap::new(),
            boot_attempted: false,
            added_file_hashes: HashMap::new(),
            removed_file_hashes: HashMap::from([("custom.dll".into(), valid_hash.clone())]),
        };
        assert!(validate_journal(&disallowed).is_err());

        let conflicting = UpdateJournal {
            removed_file_hashes: HashMap::from([("Qt6Core.dll".into(), valid_hash.clone())]),
            added_file_hashes: HashMap::from([("qt6core.dll".into(), valid_hash)]),
            ..disallowed
        };
        assert!(validate_journal(&conflicting).is_err());

        // PowerShell parity checks (AST is also checked in l1_python_release_manifest_*).
        assert!(WINDOWS_HELPER.contains(WINDOWS_RECOVERY_SCRIPT));
        assert!(WINDOWS_HELPER.contains("removed_file_hashes"));
        assert!(WINDOWS_HELPER.contains("$removedFileHashes"));
        assert!(WINDOWS_HELPER.contains("translations/qtbase_ko.qm"));
        assert!(WINDOWS_RECOVERY_SCRIPT.contains("removed_file_hashes"));
        assert!(WINDOWS_RECOVERY_SCRIPT.contains("Disallowed removed file entry"));
    }

    #[test]
    fn audit2_o3_h1_interrupted_update_delegates_to_external_recovery_and_blocks_in_process() {
        for phase in [
            "replacing",
            "verifying",
            "rollback_required",
            "pending_boot",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let app = dir.path().join("app");
            let root = app.join("userdata");
            let update = root.join("data/update");
            let work_name = format!(".update-h1-{phase}");
            let ver = if phase == "pending_boot" {
                next_version(1)
            } else {
                CURRENT.to_owned()
            };
            fs::create_dir_all(&update).unwrap();
            fs::create_dir_all(app.join(&work_name).join("extracted")).unwrap();
            fs::write(app.join("client.bin"), b"known original").unwrap();
            fs::write(
                app.join(&work_name).join("extracted/client.bin"),
                b"known replacement",
            )
            .unwrap();
            apply_staged_files(&app, &work_name, &update, &ver, &["client.bin".into()], "")
                .unwrap();
            if phase != "pending_boot" {
                let jp = update.join("journal.json");
                let mut j: UpdateJournal = serde_json::from_slice(&fs::read(&jp).unwrap()).unwrap();
                j.phase = phase.into();
                write_journal_atomic(&jp, &j).unwrap();
            }

            let mut external_work = None;
            let mut gui_ran = false;
            let status = run_gui_startup_with_paths(
                &app,
                &update,
                CURRENT,
                true,
                |_| panic!("watcher must not run for interrupted update"),
                |j| {
                    external_work = Some(j.work_name.clone());
                    Ok(())
                },
                || {
                    gui_ran = true;
                    0
                },
            );
            assert_eq!(status, 1, "phase={phase}");
            assert!(
                !gui_ran,
                "GUI must not run before external recovery ({phase})"
            );
            assert_eq!(external_work.as_deref(), Some(work_name.as_str()));

            // Windows in-process inspect must never mutate binaries in-process.
            let startup = inspect_journal_on_startup_with_policy(&root, Some(&app), CURRENT, false);
            assert!(
                matches!(startup, JournalStartup::Blocked(ref m) if m.contains("external recovery")),
                "phase={phase}, got={startup:?}"
            );
            #[cfg(windows)]
            {
                let default_startup = inspect_journal_on_startup(&root, Some(&app), CURRENT);
                assert!(
                    matches!(default_startup, JournalStartup::Blocked(ref m) if m.contains("external recovery")),
                    "phase={phase}, default_startup={default_startup:?}"
                );
            }
            assert_eq!(
                fs::read(app.join("client.bin")).unwrap(),
                b"known replacement"
            );
        }
    }

    #[test]
    fn audit2_o3_h3_corrupt_or_orphaned_journal_does_not_block_gui_startup() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let root = app.join("userdata");
        let update = root.join("data/update");
        fs::create_dir_all(&update).unwrap();
        fs::write(update.join("journal.json"), b"{corrupt json").unwrap();

        let mut gui_ran = false;
        let status = run_gui_startup_with_paths(
            &app,
            &update,
            CURRENT,
            true,
            |_| panic!("watcher must not run on corrupt journal"),
            |_| panic!("external recovery must not run on corrupt journal"),
            || {
                gui_ran = true;
                0
            },
        );
        assert_eq!(status, 0);
        assert!(gui_ran);

        let (_, channel) = keypair();
        let hub = UpdateHub::new_with_app_dir(
            root.clone(),
            Some(app.clone()),
            Some(channel),
            true,
            MockTransport::new(),
        );
        assert!(hub.status().recovery_blocked);
    }

    #[test]
    fn audit2_o3_m1_corrupt_failed_version_does_not_block_boot_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let root = app.join("userdata");
        let update = root.join("data/update");
        audit1_install(".update-m1", &app, &update);
        fs::write(update.join("failed-version.json"), b"{corrupt").unwrap();

        assert!(check_failed_version(&root, CURRENT).is_err());
        assert_eq!(
            inspect_journal_on_startup(&root, Some(&app), CURRENT),
            JournalStartup::PendingBoot
        );
        assert_eq!(
            confirm_journal_boot(&root, Some(&app), CURRENT).unwrap(),
            BootConfirmation::Confirmed {
                cleanup_warning: None
            }
        );
        assert!(!update.join("journal.json").exists());
    }

    #[test]
    fn audit2_o3_m2_settings_readonly_blocks_auto_download_staging_and_exit_apply() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("userdata");
        fs::create_dir_all(&root).unwrap();
        let (pair, channel) = keypair();
        let zip = sample_zip_for_target();
        let ver = next_version(1);
        let manifest = make_manifest_for(&ver, TARGET.os, &zip);
        let (raw, sig) = sign_manifest(&pair, &manifest);
        let transport = MockTransport::new();
        transport.set(&channel.manifest_url, raw.clone());
        transport.set(format!("{}.sig", channel.manifest_url), sig.clone());
        transport.set(&manifest.packages[0].url, zip.clone());

        // 1. Read-only settings block scheduled checks, but not explicitly requested checks.
        let hub = UpdateHub::new_with_app_dir(
            root.clone(),
            None,
            Some(channel.clone()),
            true,
            transport.clone(),
        );
        hub.set_config(2, 0, 0);
        hub.mark_settings_readonly();
        assert!(!hub.check_at(false, true, 1_900_000_000));
        assert!(hub.check_at(true, true, 1_900_000_000));
        wait_idle(&hub);
        assert_eq!(hub.status().state, State::Available as u8);

        // 2. stage_release_committed refuses Auto origin when settings_readonly is true.
        let release = validate_release(
            &channel,
            SignedManifest {
                manifest: String::from_utf8(raw).unwrap(),
                signature: hex(&sig),
            },
            CURRENT,
            TARGET,
            1_900_000_000,
        )
        .unwrap()
        .unwrap();
        let cancel = AtomicBool::new(false);
        let job_id = hub.state.lock().unwrap().job_id;
        let staged = stage_release_committed(
            &root,
            &channel,
            &release,
            StageOrigin::Auto,
            transport.as_ref(),
            &hub.state,
            job_id,
            &cancel,
        )
        .unwrap();
        assert!(staged.is_none());
        assert!(!update_dir(&root).unwrap().join("staged").exists());

        // 3. launch_staged_update_on_exit deletes auto-staged dir and refuses apply when settings_readonly flips true.
        hub.state.lock().unwrap().settings_readonly = false;
        let job_id2 = hub.state.lock().unwrap().job_id;
        let staged2 = stage_release_committed(
            &root,
            &channel,
            &release,
            StageOrigin::Auto,
            transport.as_ref(),
            &hub.state,
            job_id2,
            &cancel,
        )
        .unwrap();
        assert!(staged2.is_some());
        assert!(update_dir(&root).unwrap().join("staged").exists());
        hub.mark_settings_readonly();
        assert!(!hub.launch_staged_update_on_exit());
        assert!(!update_dir(&root).unwrap().join("staged").exists());
    }

    #[test]
    fn audit2_o3_m3_journal_slack_allows_boot_attempted_and_rollback_transitions() {
        let mut journal = UpdateJournal {
            version: next_version(1),
            previous_version: CURRENT.into(),
            work_name: ".update-slack".into(),
            phase: "pending_boot".into(),
            replaced_files: vec!["a.bin".into()],
            replaced_file_hashes: HashMap::from([("a.bin".into(), "a".repeat(64))]),
            replaced_new_file_hashes: HashMap::from([("a.bin".into(), "b".repeat(64))]),
            boot_attempted: false,
            added_file_hashes: HashMap::new(),
            removed_file_hashes: HashMap::new(),
        };
        assert!(JOURNAL_PHASE_SLACK >= 256);
        let initial = serialize_journal_checked(&journal).unwrap();
        assert!((initial.len() as u64) <= JOURNAL_LIMIT - JOURNAL_PHASE_SLACK);
        journal.boot_attempted = true;
        let attempted = serialize_journal_checked(&journal).unwrap();
        assert!(attempted.len() > initial.len());
        journal.phase = "rollback_required".into();
        let rb = serialize_journal_checked(&journal).unwrap();
        assert!(rb.len() > attempted.len());
    }

    #[test]
    fn audit2_o3_m5_confirm_boot_and_startup_clean_leftover_staged_dir() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let root = app.join("userdata");
        let update = root.join("data/update");
        audit1_install(".update-m5", &app, &update);
        let staged = update.join("staged");
        fs::create_dir_all(&staged).unwrap();
        fs::write(staged.join("package.zip"), b"leftover").unwrap();

        assert_eq!(
            confirm_journal_boot(&root, Some(&app), CURRENT).unwrap(),
            BootConfirmation::Confirmed {
                cleanup_warning: None
            }
        );
        assert!(!staged.exists());

        // Obsolete staged release (same version as CURRENT) is cleaned on startup without sticking in State::Error.
        let (pair, channel) = keypair();
        let zip = sample_zip_for_target();
        let manifest = make_manifest_for(CURRENT, TARGET.os, &zip);
        let (raw, sig) = sign_manifest(&pair, &manifest);
        fs::create_dir_all(&staged).unwrap();
        fs::write(staged.join("package.zip"), &zip).unwrap();
        let record = StagedRecord {
            signed: SignedManifest {
                manifest: String::from_utf8(raw).unwrap(),
                signature: hex(&sig),
            },
            origin: StageOrigin::Auto,
            files: vec!["rusty-plumber.exe".into()],
        };
        fs::write(
            staged.join("staged.json"),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        let hub =
            UpdateHub::new_with_app_dir(root, Some(app), Some(channel), true, MockTransport::new());
        assert_eq!(hub.status().state, State::Idle as u8);
        assert!(!staged.exists());
    }

    #[test]
    fn audit2_o3_m7_removed_file_hashes_checked_for_log_dir_collision() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let update = app.join("userdata/data/update");
        let work = app.join(".update-m7-log");
        fs::create_dir_all(&update).unwrap();
        fs::create_dir_all(app.join("platforms")).unwrap();
        fs::create_dir_all(work.join("extracted")).unwrap();

        fs::write(app.join("rusty-plumber.exe"), b"old-exe").unwrap();
        fs::write(app.join("platforms/qwindows.dll"), b"old-qwindows").unwrap();
        fs::write(work.join("extracted/rusty-plumber.exe"), b"new-static").unwrap();

        let err = apply_staged_files(
            &app,
            ".update-m7-log",
            &update,
            &next_version(1),
            &["rusty-plumber.exe".into()],
            app.join("platforms").to_str().unwrap(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("log folder"));
        assert!(app.join("platforms/qwindows.dll").exists());
    }

    #[test]
    fn audit2_o3_h2_m4_m6_powershell_strict_journal_and_work_pinning() {
        assert!(WINDOWS_RECOVERY_SCRIPT.contains("Missing required journal field"));
        assert!(WINDOWS_RECOVERY_SCRIPT.contains("Unknown journal field"));
        assert!(WINDOWS_RECOVERY_SCRIPT.contains("RP_UPDATE_EXPECTED_WORK"));
        assert!(
            WINDOWS_RECOVERY_SCRIPT
                .contains("Update journal work_name does not match expected transaction.")
        );
        assert!(WINDOWS_RECOVERY_SCRIPT.contains("$marker.work_name -cne $j.work_name"));
        assert!(WINDOWS_HELPER.contains("$header = \"`$pinnedWork = '$workName'`n\""));
        assert!(WINDOWS_HELPER.contains("4194304 - 256"));
        assert!(WINDOWS_HELPER.contains("if ($lockAcquired -and !$replaceStarted)"));
    }

    #[test]
    fn switch_update_channel_between_stable_and_beta() {
        let dir = tempfile::tempdir().unwrap();
        let (pair, stable_chan) = keypair();
        let beta_chan = Channel {
            manifest_url: "https://github.com/cinornu/Rusty-Plumber/releases/download/beta/release-manifest.json".into(),
            pubkey: stable_chan.pubkey,
            channel: "beta".into(),
        };
        let zip = sample_zip_for_target();
        let v_stable = next_version(1);
        let v_beta = next_version(2);
        let m_stable = make_manifest_for(&v_stable, TARGET.os, &zip);
        let mut m_beta = make_manifest_for(&v_beta, TARGET.os, &zip);
        m_beta.channel = "beta".into();
        let (sraw, ssig) = sign_manifest(&pair, &m_stable);
        let (braw, bsig) = sign_manifest(&pair, &m_beta);

        let transport = MockTransport::new();
        transport.set(&stable_chan.manifest_url, sraw);
        transport.set(&format!("{}.sig", stable_chan.manifest_url), ssig);
        transport.set(&beta_chan.manifest_url, braw);
        transport.set(&format!("{}.sig", beta_chan.manifest_url), bsig);

        let hub = UpdateHub::new_with_channels(
            dir.path().to_path_buf(),
            None,
            Some(stable_chan.clone()),
            Some(stable_chan),
            Some(beta_chan),
            true,
            transport,
        );
        let wait_ready = |hub: &UpdateHub| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let st = hub.status();
                if !st.busy {
                    return st;
                }
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        assert!(hub.check_now(true, true));
        let st = wait_ready(&hub);
        assert_eq!(st.state, State::Available as u8);
        assert_eq!(st.available_version, v_stable);

        hub.set_channel("beta".into());
        assert_eq!(hub.status().state, State::Idle as u8);
        assert!(hub.check_now(true, true));
        let st2 = wait_ready(&hub);
        assert_eq!(st2.state, State::Available as u8);
        assert_eq!(st2.available_version, v_beta);

        // Invalid channel name must be ignored.
        hub.set_channel("canary".into());
        assert_eq!(hub.status().available_version, v_beta);
    }
}
