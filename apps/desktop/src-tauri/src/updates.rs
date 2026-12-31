//! Updates use the same stable Release, installers and SHA256SUMS as manual downloads.
//! The renderer requests a version; the repository, filename and hash stay native.
use crate::Reply;
use reqwest::{Client, redirect::Policy};
use semver::Version;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{io::Write, sync::Mutex, time::Duration};
use tauri_plugin_opener::OpenerExt;

const LATEST: &str = "https://api.github.com/repos/allocnode/oh-my-sage/releases/latest";
const RELEASES: &str = "https://github.com/allocnode/oh-my-sage/releases";
const NETWORK: &str = "update_network";
const INVALID: &str = "update_invalid";
const UNAVAILABLE: &str = "update_unavailable";
const INSTALL: &str = "update_install";
const BUSY: &str = "update_busy";
const MAX_EXE: u64 = 256 * 1024 * 1024;

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
}
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

fn stable(tag: &str) -> Reply<Version> {
    Version::parse(tag.strip_prefix('v').ok_or(INVALID)?)
        .ok()
        .filter(|v| v.pre.is_empty() && v.build.is_empty())
        .ok_or(INVALID)
}

impl Release {
    fn version(&self) -> Reply<Version> {
        if self.draft || self.prerelease {
            return Err(INVALID);
        }
        stable(&self.tag_name)
    }
    fn asset(&self, name: &str, max: u64) -> Reply<&Asset> {
        let mut matched = self.assets.iter().filter(|a| a.name == name);
        let asset = matched.next().ok_or(UNAVAILABLE)?;
        if matched.next().is_some() || asset.size == 0 || asset.size > max {
            return Err(INVALID);
        }
        Ok(asset)
    }
    fn package(&self, arch: &str) -> Reply<(&Asset, &Asset)> {
        let platform = match arch {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            _ => return Err(UNAVAILABLE),
        };
        let name = format!("Oh-My-Sage_{}_windows-{platform}.exe", self.version()?);
        Ok((
            self.asset(&name, MAX_EXE)?,
            self.asset("SHA256SUMS", 128 * 1024)?,
        ))
    }
}

fn client() -> Reply<Client> {
    Client::builder()
        .https_only(true)
        .user_agent(concat!("Oh-My-Sage/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .redirect(Policy::custom(|attempt| {
            let url = attempt.url();
            if attempt.previous().len() < 5
                && url.scheme() == "https"
                && url.port().is_none()
                && matches!(
                    url.host_str(),
                    Some(
                        "github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                    )
                )
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|_| NETWORK)
}

async fn fetch(
    client: &Client,
    url: &str,
    asset: Option<&Asset>,
    mut output: impl Write,
) -> Reply<String> {
    let limit = asset.map_or(2 * 1024 * 1024, |a| a.size);
    let mut res = client
        .get(url)
        .timeout(Duration::from_secs(if limit > 2 * 1024 * 1024 {
            240
        } else {
            25
        }))
        .send()
        .await
        .map_err(|_| NETWORK)?;
    if !res.status().is_success() {
        return Err(NETWORK);
    }
    let mut hash = Sha256::new();
    let mut len = 0;
    while let Some(chunk) = res.chunk().await.map_err(|_| NETWORK)? {
        len += chunk.len() as u64;
        if len > limit {
            return Err(INVALID);
        }
        hash.update(&chunk);
        output.write_all(&chunk).map_err(|_| INSTALL)?;
    }
    let digest = format!("{:x}", hash.finalize());
    if let Some(a) = asset
        && (len != a.size
            || a.digest
                .as_ref()
                .is_some_and(|d| d != &format!("sha256:{digest}")))
    {
        return Err(INVALID);
    }
    Ok(digest)
}

async fn latest(client: &Client) -> Reply<Release> {
    let mut body = Vec::new();
    fetch(client, LATEST, None, &mut body).await?;
    serde_json::from_slice(&body).map_err(|_| INVALID)
}

fn checksum<'a>(body: &'a [u8], name: &str) -> Reply<&'a str> {
    let mut rows = std::str::from_utf8(body)
        .map_err(|_| INVALID)?
        .lines()
        .filter_map(|l| l.split_once("  "))
        .filter(|(_, file)| *file == name);
    let (value, _) = rows.next().ok_or(INVALID)?;
    if rows.next().is_some() || value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(INVALID);
    }
    Ok(value)
}

struct Package {
    version: Version,
    path: tempfile::TempPath,
    digest: String,
}

async fn download(client: &Client, release: &Release) -> Reply<Package> {
    let version = release.version()?;
    let (exe, manifest) = release.package(std::env::consts::ARCH)?;
    let url = |a: &Asset| format!("{RELEASES}/download/{}/{}", release.tag_name, a.name);
    let mut body = Vec::new();
    fetch(client, &url(manifest), Some(manifest), &mut body).await?;
    let expected = checksum(&body, &exe.name)?;
    let mut tmp = tempfile::Builder::new()
        .prefix("OhMySage-")
        .suffix(".exe")
        .tempfile()
        .map_err(|_| INSTALL)?;
    let digest = fetch(client, &url(exe), Some(exe), &mut tmp).await?;
    if !expected.eq_ignore_ascii_case(&digest) {
        return Err(INVALID);
    }
    tmp.as_file().sync_all().map_err(|_| INSTALL)?;
    Ok(Package {
        version,
        path: tmp.into_temp_path(),
        digest,
    })
}

#[cfg(windows)]
fn installed() -> Option<()> {
    use std::path::Path;
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Oh My Sage")
        .ok()?;
    let dir: String = key.get_value("InstallLocation").ok()?;
    let root = Path::new(dir.trim_matches('"'));
    let running = std::env::current_exe().ok()?.canonicalize().ok()?;
    (root.is_absolute()
        && root.join("uninstall.exe").is_file()
        && running == root.join("oh-my-sage-desktop.exe").canonicalize().ok()?)
    .then_some(())
}

#[tauri::command]
pub fn update_supported() -> bool {
    #[cfg(windows)]
    {
        matches!(std::env::consts::ARCH, "x86_64" | "aarch64") && installed().is_some()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
fn launch(mut package: Package, restart: bool) -> Reply<()> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    // Wait for the process to release both binaries. Re-check the staged file
    // after waiting, and pass paths as environment data rather than script text.
    const APPLY: &str = r#"
$ErrorActionPreference='Stop'
$file=$env:SAGE_UPDATE_FILE
try {
  $app=Get-Process -Id $env:SAGE_UPDATE_PID -ErrorAction SilentlyContinue
  if($app -and !$app.WaitForExit(60000)){exit 1}
  if((Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash -ne $env:SAGE_UPDATE_DIGEST){exit 1}
  $flags=@('/S','/UPDATE')
  if($env:SAGE_UPDATE_REOPEN -eq 'yes'){$flags+='/R'}
  $installer=Start-Process -FilePath $file -ArgumentList $flags -WindowStyle Hidden -PassThru
  $installer.WaitForExit()
  exit $installer.ExitCode
} finally {
  Remove-Item -LiteralPath $file -Force -ErrorAction SilentlyContinue
}
"#;
    let shell = std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or(INSTALL)?)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    if !update_supported() || !shell.is_absolute() {
        return Err(UNAVAILABLE);
    }
    Command::new(shell)
        .creation_flags(0x0800_0000)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            APPLY,
        ])
        .env("SAGE_UPDATE_PID", std::process::id().to_string())
        .env("SAGE_UPDATE_FILE", package.path.as_os_str())
        .env("SAGE_UPDATE_DIGEST", &package.digest)
        .env("SAGE_UPDATE_REOPEN", if restart { "yes" } else { "no" })
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| INSTALL)?;
    package.path.disable_cleanup(true);
    Ok(())
}

#[cfg(not(windows))]
fn launch(package: Package, _restart: bool) -> Reply<()> {
    drop((package.path, package.digest));
    Err(UNAVAILABLE)
}

#[derive(Default)]
struct Queue {
    generation: u64,
    package: Option<Package>,
}
static PENDING: Mutex<Queue> = Mutex::new(Queue {
    generation: 0,
    package: None,
});
fn pending() -> Reply<std::sync::MutexGuard<'static, Queue>> {
    PENDING.lock().map_err(|_| BUSY)
}

#[tauri::command]
pub async fn check_update() -> Reply<Value> {
    let release = latest(&client()?).await?;
    let version = release.version()?;
    let available = version > Version::parse(env!("CARGO_PKG_VERSION")).map_err(|_| INVALID)?;
    let can_install = update_supported() && release.package(std::env::consts::ARCH).is_ok();
    let staged = pending()?
        .package
        .as_ref()
        .is_some_and(|p| p.version == version);
    Ok(
        json!({"version":version.to_string(),"available":available,"canInstall":can_install,"staged":staged}),
    )
}

#[tauri::command]
pub async fn install_update(app: tauri::AppHandle, version: String, restart: bool) -> Reply<()> {
    static DOWNLOAD: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let _permit = DOWNLOAD.try_acquire().map_err(|_| BUSY)?;
    if !update_supported() {
        return Err(UNAVAILABLE);
    }
    let requested = Version::parse(&version).map_err(|_| INVALID)?;
    if requested <= Version::parse(env!("CARGO_PKG_VERSION")).map_err(|_| INVALID)? {
        return Err(UNAVAILABLE);
    }
    let (generation, staged) = {
        let queue = pending()?;
        (
            queue.generation,
            queue
                .package
                .as_ref()
                .is_some_and(|p| p.version == requested),
        )
    };
    if !staged {
        let client = client()?;
        let release = latest(&client).await?;
        if release.version()? != requested {
            return Err(UNAVAILABLE);
        }
        let item = download(&client, &release).await?;
        let mut queue = pending()?;
        if queue.generation != generation {
            return Err(UNAVAILABLE);
        }
        queue.package = Some(item);
    }
    if restart {
        let item = pending()?.package.take().ok_or(UNAVAILABLE)?;
        launch(item, true)?;
        app.exit(0);
    }
    Ok(())
}

#[tauri::command]
pub fn cancel_update() -> Reply<()> {
    let mut queue = pending()?;
    queue.generation = queue.generation.wrapping_add(1);
    queue.package = None;
    Ok(())
}

pub fn on_exit(_app: &tauri::AppHandle) {
    if let Ok(mut queue) = pending()
        && let Some(item) = queue.package.take()
    {
        let _ = launch(item, false);
    }
}

#[tauri::command]
pub fn open_releases(app: tauri::AppHandle) -> Reply<()> {
    app.opener()
        .open_url(RELEASES, None::<&str>)
        .map_err(|_| UNAVAILABLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release() -> Release {
        let asset = |name: &str| Asset {
            name: name.into(),
            size: 80,
            digest: None,
        };
        Release {
            tag_name: "v0.10.1".into(),
            prerelease: false,
            draft: false,
            assets: vec![
                asset("Oh-My-Sage_0.10.1_windows-x64.exe"),
                asset("SHA256SUMS"),
                asset("Oh-My-Sage_0.10.1_windows-arm64.exe"),
            ],
        }
    }
    #[test]
    fn only_stable_official_assets_on_the_native_architecture() {
        let mut r = release();
        assert!(r.version().unwrap() > Version::new(0, 9, 9));
        assert!(r.package("x86_64").unwrap().0.name.ends_with("x64.exe"));
        assert!(r.package("aarch64").unwrap().0.name.ends_with("arm64.exe"));
        assert!(r.package("arm").is_err());
        r.assets[0].size = MAX_EXE + 1;
        assert!(r.package("x86_64").is_err());
        r.prerelease = true;
        assert!(r.package("aarch64").is_err());
        for tag in ["v0.8.0-preview.7", "0.8.1", "v1.2.3+test", "v1.2.3/../test"] {
            assert!(stable(tag).is_err());
        }
    }

    #[test]
    fn checksum_is_exact_and_unambiguous() {
        let hash = "4".repeat(64);
        let name = "application.exe";
        let row = format!("{hash}  {name}\n");
        assert_eq!(checksum(row.as_bytes(), name).unwrap(), hash);
        for body in [
            row.repeat(2),
            format!("{hash}  {name}.bak"),
            format!("invalid  {name}"),
        ] {
            assert!(checksum(body.as_bytes(), name).is_err());
        }
    }

    #[tokio::test]
    #[ignore = "Queries the public release endpoint"]
    async fn official_release() {
        let report = check_update().await.unwrap();
        println!("{}", report);
        assert!(report["version"].is_string());
    }

    #[tokio::test]
    #[ignore = "Downloads and checks the public Windows package without executing it"]
    async fn official_package() {
        let client = client().unwrap();
        let release = latest(&client).await.unwrap();
        let package = download(&client, &release).await.unwrap();
        let p = package.path.to_owned();
        println!(
            "Windows package {} verified, {} bytes",
            package.version,
            p.metadata().unwrap().len()
        );
        drop(package);
        assert!(!p.exists());
    }
}
