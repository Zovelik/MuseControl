//! New versions: the latest GitHub release, compared with this one; its package for
//! this installation downloaded, checked against the release's SHA256SUMS.txt and
//! installed.
//!
//! Nothing here may stop the application: without a network, with GitHub refusing or
//! answering nonsense, the check gives an error that is only logged.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Where the latest release is described.
pub const LATEST_URL: &str = "https://api.github.com/repos/Zovelik/MuseControl/releases/latest";
/// Longest wait for GitHub's answer when checking.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(5);
/// A check at most this often at start (another start soon after asks nothing).
pub const CHECK_EVERY: Duration = Duration::from_secs(24 * 3600);

/// This program's version.
pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// A version as `major.minor.patch`, compared field by field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl Version {
    /// "v1.2.3", "1.2.3" or "1.2" ("-beta" and "+build" suffixes are left out).
    pub fn parse(text: &str) -> Option<Version> {
        let core = text.trim().trim_start_matches(['v', 'V']);
        let core = core.split(['-', '+']).next()?;
        let mut parts = core.split('.').map(|p| p.parse::<u64>());
        let major = parts.next()?.ok()?;
        let minor = parts.next().unwrap_or(Ok(0)).ok()?;
        let patch = parts.next().unwrap_or(Ok(0)).ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Version(major, minor, patch))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// A file attached to a release.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Asset {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub url: String,
}

/// The latest release, as GitHub describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: Version,
    pub page: String,
    pub assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct ReleaseJson {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

/// Reads GitHub's description of a release.
pub fn parse_release(json: &str) -> Result<Release> {
    let r: ReleaseJson = serde_json::from_str(json).context("unreadable release")?;
    if r.draft || r.prerelease {
        bail!("not a final release");
    }
    let version = Version::parse(&r.tag_name)
        .ok_or_else(|| anyhow!("no version in the tag {:?}", r.tag_name))?;
    Ok(Release {
        version,
        page: r.html_url,
        assets: r.assets,
    })
}

/// The latest release if it is newer than `current`.
pub fn newer(release: Release, current: &str) -> Option<Release> {
    let current = Version::parse(current)?;
    (release.version > current).then_some(release)
}

/// An HTTP client for GitHub: TLS with ring (its own provider, nothing global), the
/// certificates of the web's usual authorities; `timeout` bounds the whole exchange.
fn agent(timeout: Option<Duration>) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(std::sync::Arc::new(
            #[allow(deprecated)]
            rustls::crypto::ring::default_provider(),
        ))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .user_agent(format!("MuseControl/{}", current()))
        .timeout_global(timeout)
        .timeout_connect(Some(CHECK_TIMEOUT))
        .http_status_as_error(false)
        .build()
        .into()
}

/// Asks `url` (GitHub's latest release) what the latest release is. Blocks: run it
/// away from the window's thread.
pub fn latest(url: &str, timeout: Duration) -> Result<Release> {
    let mut answer = agent(Some(timeout))
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .call()?;
    let status = answer.status();
    if !status.is_success() {
        bail!("GitHub answered {status}");
    }
    parse_release(&answer.body_mut().read_to_string()?)
}

/// How this copy was installed, which says what an update is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Install {
    /// By the Windows installer, for this user only or for all (in Program Files): the
    /// new .msi replaces it, in the same place.
    Msi {
        // Read only where the installer exists.
        #[cfg_attr(not(windows), allow(dead_code))]
        per_user: bool,
    },
    /// An AppImage (its path): the new one takes its place.
    AppImage(PathBuf),
    /// Anything else (portable .zip, archive, package, a build): the release page.
    Other,
}

impl Install {
    pub fn detect() -> Install {
        if let Some(path) = std::env::var_os("APPIMAGE") {
            return Install::AppImage(PathBuf::from(path));
        }
        let Ok(exe) = std::env::current_exe() else {
            return Install::Other;
        };
        Install::of(&exe, dirs::data_local_dir().as_deref())
    }

    /// The installer puts the program in `<local data>\Programs\MuseControl` (per user)
    /// or `Program Files\MuseControl` (all users).
    pub fn of(exe: &Path, local_data: Option<&Path>) -> Install {
        let Some(dir) = exe.parent() else {
            return Install::Other;
        };
        let per_user = local_data.map(|d| d.join("Programs").join("MuseControl"));
        let in_program_files = dir.file_name().is_some_and(|n| n == "MuseControl")
            && dir
                .parent()
                .and_then(|p| p.file_name())
                .is_some_and(|n| n.to_string_lossy().starts_with("Program Files"));
        if per_user.as_deref() == Some(dir) {
            Install::Msi { per_user: true }
        } else if in_program_files {
            Install::Msi { per_user: false }
        } else {
            Install::Other
        }
    }

    /// The file of the release that updates this installation.
    pub fn asset<'a>(&self, release: &'a Release) -> Option<&'a Asset> {
        let suffix = match self {
            Install::Msi { .. } => "-x64.msi",
            Install::AppImage(_) => "-x86_64.AppImage",
            Install::Other => return None,
        };
        release.assets.iter().find(|a| a.name.ends_with(suffix))
    }
}

/// The SHA-256 of `name` in a SHA256SUMS.txt (`<hex>  <name>` or `<hex> *<name>`).
pub fn checksum_of(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.trim().split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Downloads `asset` into `dir`, telling the progress (0 to 1), and checks it against
/// the release's SHA256SUMS.txt. Returns the file. Blocks.
pub fn download(
    release: &Release,
    asset: &Asset,
    dir: &Path,
    progress: impl Fn(f32),
) -> Result<PathBuf> {
    use std::io::Read;
    let sums = release
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt")
        .ok_or_else(|| anyhow!("the release has no SHA256SUMS.txt"))?;
    // The download itself may take minutes: only the connection is limited.
    let agent = agent(None);
    let get = |url: &str| -> Result<ureq::http::Response<ureq::Body>> {
        let answer = agent.get(url).call()?;
        if !answer.status().is_success() {
            bail!("GitHub answered {} for {url}", answer.status());
        }
        Ok(answer)
    };
    let sums = get(&sums.url)?.body_mut().read_to_string()?;
    let expected = checksum_of(&sums, &asset.name)
        .ok_or_else(|| anyhow!("{} is not in SHA256SUMS.txt", asset.name))?;

    let mut answer = get(&asset.url)?;
    let total = answer.body().content_length().unwrap_or(0);
    let mut reader = answer
        .body_mut()
        .with_config()
        .limit(512 * 1024 * 1024)
        .reader();
    let mut bytes = Vec::with_capacity(total as usize);
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n]);
        if total > 0 {
            progress(bytes.len() as f32 / total as f32);
        }
    }
    let got = sha256_hex(&bytes);
    if got != expected {
        bail!("the downloaded file is damaged (SHA-256 {got}, expected {expected})");
    }
    std::fs::create_dir_all(dir)?;
    let path = dir.join(&asset.name);
    std::fs::write(&path, &bytes)?;
    Ok(path)
}

/// Starts the update with the downloaded file; the program must quit right after, so
/// that its files can be replaced. It starts again once updated.
pub fn apply(install: &Install, file: &Path) -> Result<()> {
    match install {
        #[cfg(windows)]
        Install::Msi { per_user } => {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let exe = std::env::current_exe()?;
            // A pause for this program to end, the installer with its progress bar,
            // waited for (`start /wait`: msiexec is not a console program), then the
            // program again, updated or not. Installed for this user only, the update
            // must say so, or the installer would aim at Program Files (and ask for
            // the administrator's rights). Its log stays beside the package.
            let scope = if *per_user {
                " ALLUSERS=2 MSIINSTALLPERUSER=1"
            } else {
                ""
            };
            // Started again as it was: same arguments (--host…).
            let args: String = std::env::args()
                .skip(1)
                .map(|a| format!(" \"{}\"", a.replace('"', "")))
                .collect();
            let line = format!(
                "/c ping -n 3 127.0.0.1 >nul & start \"\" /wait msiexec /i \"{}\" /passive /norestart{scope} /l \"{}\" & start \"\" \"{}\"{args}",
                file.display(),
                file.with_extension("log").display(),
                exe.display()
            );
            std::process::Command::new("cmd.exe")
                .raw_arg(line)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()?;
            Ok(())
        }
        #[cfg(unix)]
        Install::AppImage(target) => {
            use std::os::unix::fs::PermissionsExt;
            // The new image beside the old one, then put in its place: a running
            // AppImage can be replaced, it keeps its own copy until it ends.
            let next = target.with_extension("new");
            std::fs::copy(file, &next)?;
            std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o755))?;
            std::fs::rename(&next, target)?;
            std::process::Command::new(target)
                .args(std::env::args_os().skip(1))
                .spawn()?;
            Ok(())
        }
        _ => bail!("no update for this installation"),
    }
}

/// Opens a page in the browser.
pub fn open_page(url: &str) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn versions_compare_field_by_field() {
        assert_eq!(Version::parse("v0.10.0"), Some(Version(0, 10, 0)));
        assert_eq!(Version::parse("1.2"), Some(Version(1, 2, 0)));
        assert_eq!(Version::parse("1.2.3-beta.1"), Some(Version(1, 2, 3)));
        assert_eq!(Version::parse("1.x"), None);
        assert_eq!(Version::parse("1.2.3.4"), None);
        assert!(Version(0, 10, 0) > Version(0, 9, 9));
        assert!(Version(1, 0, 0) > Version(0, 99, 99));
    }

    fn release(tag: &str) -> Release {
        Release {
            version: Version::parse(tag).unwrap(),
            page: "https://example.test/r".into(),
            assets: [
                "MuseControl-0.3.0-x64.msi",
                "MuseControl-0.3.0-x64-portable.zip",
                "MuseControl-0.3.0-x86_64.AppImage",
                "MuseControl-0.3.0-x86_64-linux.tar.gz",
                "SHA256SUMS.txt",
            ]
            .map(|n| Asset {
                name: n.into(),
                url: format!("https://example.test/{n}"),
            })
            .to_vec(),
        }
    }

    #[test]
    fn only_a_newer_release_is_offered() {
        assert!(newer(release("v0.3.0"), "0.2.0").is_some());
        assert!(newer(release("v0.2.0"), "0.2.0").is_none());
        assert!(newer(release("v0.1.9"), "0.2.0").is_none());
    }

    #[test]
    fn the_release_is_read_from_githubs_answer() {
        let json = r#"{"tag_name":"v0.3.0","html_url":"https://example.test/r","draft":false,
            "prerelease":false,"assets":[{"name":"a.msi","browser_download_url":"https://x/a.msi","size":3}]}"#;
        let r = parse_release(json).unwrap();
        assert_eq!(r.version, Version(0, 3, 0));
        assert_eq!(r.assets[0].url, "https://x/a.msi");
        assert!(
            parse_release(r#"{"tag_name":"v1.0.0","html_url":"x","prerelease":true}"#).is_err()
        );
        assert!(parse_release("<html>rate limited</html>").is_err());
        assert!(parse_release(r#"{"message":"Not Found"}"#).is_err());
    }

    #[test]
    fn each_installation_gets_its_own_file() {
        let r = release("v0.3.0");
        let name = |i: Install| i.asset(&r).map(|a| a.name.clone());
        assert_eq!(
            name(Install::Msi { per_user: true }).as_deref(),
            Some("MuseControl-0.3.0-x64.msi")
        );
        assert_eq!(
            name(Install::AppImage("/opt/m.AppImage".into())).as_deref(),
            Some("MuseControl-0.3.0-x86_64.AppImage")
        );
        assert_eq!(name(Install::Other), None);
    }

    /// Windows paths: read as such only on Windows.
    #[cfg(windows)]
    #[test]
    fn the_installers_folders_are_recognised() {
        let local = Path::new(r"C:\Users\u\AppData\Local");
        let of = |exe: &str| Install::of(Path::new(exe), Some(local));
        assert_eq!(
            of(r"C:\Users\u\AppData\Local\Programs\MuseControl\musecontrol.exe"),
            Install::Msi { per_user: true }
        );
        assert_eq!(
            of(r"C:\Program Files\MuseControl\musecontrol.exe"),
            Install::Msi { per_user: false }
        );
        assert_eq!(
            of(r"D:\Tools\MuseControl-0.2.0\musecontrol.exe"),
            Install::Other
        );
        assert_eq!(of(r"C:\src\target\release\musecontrol.exe"), Install::Other);
    }

    #[test]
    fn checksums_are_found_by_name() {
        let sums = "482c07ae008f0ba905f5e742dd9549275f0693d1e6bda05f435bf400e0bbc4ac  MuseControl-0.2.0-x64.msi\n\
                    AB12  short.txt\n\
                    0000000000000000000000000000000000000000000000000000000000000001 *other.zip\n";
        assert_eq!(
            checksum_of(sums, "MuseControl-0.2.0-x64.msi").as_deref(),
            Some("482c07ae008f0ba905f5e742dd9549275f0693d1e6bda05f435bf400e0bbc4ac")
        );
        assert!(checksum_of(sums, "other.zip").is_some());
        assert_eq!(checksum_of(sums, "short.txt"), None);
        assert_eq!(checksum_of(sums, "missing.msi"), None);
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    /// A one-request HTTP server on 127.0.0.1: answers `body` with `status` after
    /// `delay` (none: it never answers).
    fn server(status: &'static str, body: &'static str, delay: Option<Duration>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            match delay {
                Some(d) => std::thread::sleep(d),
                None => std::thread::sleep(Duration::from_secs(30)),
            }
            let _ = write!(
                s,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        });
        format!("http://{addr}/latest")
    }

    /// Asks the real GitHub (needs the network): `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn github_answers() {
        let r = latest(LATEST_URL, CHECK_TIMEOUT).unwrap();
        assert!(r.version >= Version(0, 2, 0));
        assert!(Install::Msi { per_user: true }.asset(&r).is_some());
        assert!(r.assets.iter().any(|a| a.name == "SHA256SUMS.txt"));
    }

    #[test]
    fn no_network_bad_answers_and_silence_are_errors_not_crashes() {
        let short = Duration::from_millis(500);
        // Nothing listens there.
        let closed = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        assert!(latest(&format!("http://{closed}/x"), short).is_err());
        // Rate limited, nonsense, no answer at all.
        let limited = server(
            "403 Forbidden",
            r#"{"message":"rate limit"}"#,
            Some(Duration::ZERO),
        );
        assert!(latest(&limited, short).is_err());
        let nonsense = server("200 OK", "{not json", Some(Duration::ZERO));
        assert!(latest(&nonsense, short).is_err());
        let silent = server("200 OK", "{}", None);
        let started = std::time::Instant::now();
        assert!(latest(&silent, short).is_err());
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the wait is bounded"
        );
        // And a good answer.
        let good = server(
            "200 OK",
            r#"{"tag_name":"v9.0.0","html_url":"https://example.test/r","assets":[]}"#,
            Some(Duration::ZERO),
        );
        assert_eq!(latest(&good, short).unwrap().version, Version(9, 0, 0));
    }
}
