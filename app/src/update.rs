use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const SITE: &str = "https://vo.uy/agents";

fn trusted(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:")
}

/// How curl may fetch it. The checksum comes from the same place as the update, so
/// a redirect must never take either one to plain HTTP, and a `.curlrc` that skips
/// certificate checks must not count here.
fn secure(url: &str) -> [&'static str; 5] {
    let only = if url.starts_with("https://") { "=https" } else { "=http,https" };
    ["-q", "--proto", only, "--proto-redir", only]
}

pub fn site() -> String {
    std::env::var("VOUY_SITE").ok().filter(|s| trusted(s)).unwrap_or_else(|| SITE.to_string()).trim_end_matches('/').to_string()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub notes: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Idle,
    Checking,
    Latest,
    Available(Release),
    Installing,
    Failed(String),
}

pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn parts(v: &str) -> Vec<u64> {
    v.trim_start_matches('v').split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect()
}

pub fn newer(candidate: &str, than: &str) -> bool {
    let (a, b) = (parts(candidate), parts(than));
    if a.is_empty() {
        return false;
    }
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

pub fn pick(manifest: &Value, platform: &str, current: &str) -> Option<Release> {
    let version = manifest["version"].as_str()?;
    if !newer(version, current) {
        return None;
    }
    let file = &manifest["files"][platform];
    let url = file["url"].as_str()?;
    let sha256 = file["sha256"].as_str()?;
    if !trusted(url) || sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(Release { version: version.into(), url: url.into(), sha256: sha256.to_ascii_lowercase(), notes: manifest["notes"].as_str().unwrap_or_default().into() })
}

pub fn auto() -> bool {
    crate::db::pref("auto_update").and_then(|v| v.as_bool()).unwrap_or(true)
}

pub fn check() -> Result<Option<Release>, String> {
    let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let url = format!("{}/latest.json?t={ts}", site());
    let out = crate::engine::silent_cmd("curl")
        .args(secure(&url))
        .args(["-fsSL", "--max-time", "20", "-H", "Cache-Control: no-cache", &url])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| "Could not check for updates".to_string())?;
    if !out.status.success() {
        return Err("Could not check for updates".into());
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| "Could not check for updates".to_string())?;
    Ok(pick(&v, &platform(), current()))
}

fn sha256_file(path: &Path) -> Option<String> {
    use sha2_legacy::{Digest, Sha256};
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h).ok()?;
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn download(r: &Release) -> Result<PathBuf, String> {
    let dir = crate::config::dir().join("updates");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = r.url.rsplit('/').next().filter(|n| !n.is_empty() && !n.contains("..")).unwrap_or("update");
    let file = dir.join(name);
    let ok = crate::engine::silent_cmd("curl").args(secure(&r.url)).args(["-fsSL", "--max-time", "900", "-o"]).arg(&file).arg(&r.url).stdin(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
    if !ok {
        return Err("Could not download the update".into());
    }
    if sha256_file(&file).as_deref() != Some(r.sha256.as_str()) {
        let _ = std::fs::remove_file(&file);
        return Err("The update did not match its checksum, so it was not installed".into());
    }
    Ok(file)
}

fn bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let app = exe.parent()?.parent()?.parent()?;
    (app.extension().is_some_and(|e| e == "app")).then(|| app.to_path_buf())
}

const MAC_SCRIPT: &str = r#"
pid="$1"; target="$2"; fresh="$3"; log="$4"
exec >>"$log" 2>&1
echo "=== $(date -u +%Y-%m-%dT%H:%M:%SZ) macOS update pid=$pid target=$target ==="
i=0
while kill -0 "$pid" 2>/dev/null && [ $i -lt 150 ]; do sleep 0.2; i=$((i+1)); done
rm -rf "$target.old" 2>/dev/null || true
moved=0
mv "$target" "$target.old" && moved=1
if ditto "$fresh" "$target" || ditto "$fresh" "$target"; then
    [ $moved = 1 ] && rm -rf "$target.old" 2>/dev/null
    xattr -cr "$target" 2>/dev/null || true
else
    echo "Update failed, keeping the installed version"
    if [ $moved = 1 ]; then rm -rf "$target"; mv "$target.old" "$target"; fi
fi
echo "Relaunching $target"
open -n "$target"
"#;

pub fn install(r: &Release) -> Result<(), String> {
    let file = download(r)?;
    let pid = std::process::id().to_string();
    match std::env::consts::OS {
        "macos" => {
            let target = bundle().ok_or("Install the update from vo.uy/agents, this copy is not an app bundle")?;
            let dir = file.parent().unwrap_or(Path::new(".")).join("unpacked");
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let ok = Command::new("ditto").args(["-x", "-k"]).arg(&file).arg(&dir).status().map(|s| s.success()).unwrap_or(false);
            let fresh = dir.join("Vouy.app");
            if !ok || !fresh.is_dir() {
                return Err("Could not unpack the update".into());
            }
            let log = crate::config::dir().join("update.log");
            Command::new("sh")
                .args(["-c", MAC_SCRIPT, "sh", &pid])
                .arg(&target)
                .arg(&fresh)
                .arg(&log)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        "linux" => {
            let target = std::env::var_os("APPIMAGE").map(PathBuf::from).ok_or("Run the install command from vo.uy/agents again to update")?;
            let log = crate::config::dir().join("update.log");
            let script = r#"
pid="$1"; target="$2"; file="$3"; log="$4"
exec >>"$log" 2>&1
echo "=== $(date -u +%Y-%m-%dT%H:%M:%SZ) Linux update pid=$pid target=$target ==="
i=0
while kill -0 "$pid" 2>/dev/null && [ $i -lt 150 ]; do sleep 0.2; i=$((i+1)); done
chmod +x "$file"
cp -f "$file" "$target.new" && mv -f "$target.new" "$target"
nohup "$target" >/dev/null 2>&1 &
"#;
            Command::new("sh")
                .args(["-c", script, "sh", &pid])
                .arg(&target)
                .arg(&file)
                .arg(&log)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        "windows" => {
            let target = std::env::current_exe().map_err(|e| e.to_string())?;
            let apply = file.parent().unwrap_or(Path::new(".")).join("apply-update.ps1");
            std::fs::write(&apply, windows_apply_script()).map_err(|e| e.to_string())?;
            crate::engine::silent_cmd("powershell.exe")
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
                .arg(apply)
                .arg(pid)
                .arg(file)
                .arg(target)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        _ => return Err("Updates are not available on this system".into()),
    }
    Ok(())
}

fn windows_apply_script() -> &'static str {
    r#"$ErrorActionPreference = 'Stop'
$processId = [int]$args[0]
$source = $args[1]
$target = $args[2]

$logDir = Join-Path $env:LOCALAPPDATA 'Vouy'
New-Item -ItemType Directory -Force -Path $logDir | Out-Null
$log = Join-Path $logDir 'update.log'

function Write-Log([string]$msg) {
    Add-Content -Path $log -Value ("$(Get-Date -Format o) " + $msg)
}

# Windows won't overwrite a program that is running, but it lets you rename it.
# A helper that is still closing keeps the old file under its new name.
function Move-Aside([string]$path) {
    Get-ChildItem -LiteralPath (Split-Path -Parent $path) -Filter ((Split-Path -Leaf $path) + '.old-*') -File -ErrorAction SilentlyContinue |
        Remove-Item -Force -ErrorAction SilentlyContinue
    if (-not (Test-Path -LiteralPath $path)) { return $null }
    $old = "$path.old-$([DateTime]::Now.Ticks)"
    Move-Item -LiteralPath $path -Destination $old -Force
    return $old
}

function Replace-Binary([string]$from, [string]$to) {
    $new = "$to.new"
    $lastErr = $null
    for ($attempt = 1; $attempt -le 10; $attempt++) {
        try {
            Copy-Item -LiteralPath $from -Destination $new -Force
            $old = Move-Aside $to
            try {
                Move-Item -LiteralPath $new -Destination $to -Force
            } catch {
                if ($old) { Move-Item -LiteralPath $old -Destination $to -Force }
                throw
            }
            return
        } catch {
            $lastErr = $_
            Write-Log "Replace attempt $attempt failed: $_"
            Start-Sleep -Milliseconds 500
        }
    }
    throw "Failed to replace $to after 10 attempts: $lastErr"
}

try {
    Write-Log "Starting update: pid=$processId source=$source target=$target"
    $waitUntil = (Get-Date).AddSeconds(60)
    while ((Get-Process -Id $processId -ErrorAction SilentlyContinue) -and ((Get-Date) -lt $waitUntil)) {
        Start-Sleep -Milliseconds 200
    }

    $leaf = Split-Path -Leaf $source
    if ($leaf -imatch 'setup.*\.exe$') {
        Write-Log "Running Inno Setup installer silently: $source"
        $begun = Get-Date
        $old = Move-Aside $target
        $proc = Start-Process -FilePath $source -ArgumentList '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/CLOSEAPPLICATIONS' -Wait -PassThru
        Write-Log "Installer exited with code $($proc.ExitCode)"
        if ($proc.ExitCode -ne 0) {
            if ($old -and -not (Test-Path -LiteralPath $target)) { Move-Item -LiteralPath $old -Destination $target -Force }
            throw "Installer exited with code $($proc.ExitCode)"
        }
        # The installer opens the app itself. Only one started since then counts:
        # an old helper has the same name, and used to stop the app from reopening.
        if (-not (Get-Process -Name 'Vouy' -ErrorAction SilentlyContinue | Where-Object { $_.StartTime -gt $begun })) {
            Start-Process -FilePath $target
        }
    } elseif ($leaf -imatch '\.zip$') {
        $extractDir = Join-Path (Split-Path -Parent $source) 'unpacked'
        if (Test-Path -LiteralPath $extractDir) {
            Remove-Item -LiteralPath $extractDir -Recurse -Force
        }
        Write-Log "Extracting zip archive to $extractDir"
        Expand-Archive -LiteralPath $source -DestinationPath $extractDir -Force
        $exe = Get-ChildItem -LiteralPath $extractDir -Recurse -Filter 'Vouy.exe' -File | Select-Object -First 1
        if (-not $exe) {
            $exe = Get-ChildItem -LiteralPath $extractDir -Recurse -Filter '*.exe' -File | Where-Object { $_.Name -inotmatch 'setup' } | Select-Object -First 1
        }
        if (-not $exe) {
            throw "No Vouy executable found in $source"
        }
        Replace-Binary $exe.FullName $target
        Start-Process -FilePath $target
    } else {
        Replace-Binary $source $target
        Start-Process -FilePath $target
    }
    Write-Log "Update completed successfully"
} catch {
    Write-Log "ERROR: $_"
    # The app already closed for this update, so bring the old version back.
    if (-not (Get-Process -Id $processId -ErrorAction SilentlyContinue) -and (Test-Path -LiteralPath $target)) {
        Start-Process -FilePath $target
    }
    exit 1
}
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A site that answers with a redirect to plain HTTP must not be followed.
    #[test]
    fn an_update_never_leaves_https() {
        assert_eq!(secure("https://vo.uy/x"), ["-q", "--proto", "=https", "--proto-redir", "=https"]);
        assert!(!trusted("http://vo.uy/x"));
        // curl itself refuses, before it connects.
        let out = Command::new("curl").args(secure("https://vo.uy/x")).args(["-fsS", "--max-time", "5", "http://127.0.0.1:9/"]).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{}", String::from_utf8_lossy(&out.stderr));
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_mac_update_opens_the_old_app_again() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("vouy-mac-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (bin, target, fresh) = (dir.join("bin"), dir.join("Vouy.app"), dir.join("fresh/Vouy.app"));
        for d in [&bin, &target, &fresh] {
            std::fs::create_dir_all(d).unwrap();
        }
        let tool = |name: &str, body: &str| {
            std::fs::write(bin.join(name), format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let opened = dir.join("opened");
        tool("open", &format!("echo \"$2\" > '{}'", opened.display()));
        tool("xattr", "exit 0");
        std::fs::write(fresh.join("v"), "new").unwrap();
        let run = |ditto: &str| {
            tool("ditto", ditto);
            std::fs::write(target.join("v"), "old").unwrap();
            let _ = std::fs::remove_file(&opened);
            Command::new("sh").args(["-c", MAC_SCRIPT, "sh", "99999999"]).arg(&target).arg(&fresh).arg(dir.join("log")).env("PATH", format!("{}:/usr/bin:/bin", bin.display())).status().unwrap();
            (std::fs::read_to_string(target.join("v")).unwrap_or_default(), opened.is_file(), dir.join("Vouy.app.old").exists())
        };
        assert_eq!(run("mkdir -p \"$2\"; exit 1"), ("old".into(), true, false));
        assert_eq!(run("cp -R \"$1\" \"$2\""), ("new".into(), true, false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn compares_versions() {
        assert!(newer("0.2.0", "0.1.9"));
        assert!(newer("v1.0", "0.9.9"));
        assert!(newer("0.1.10", "0.1.9"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0-beta", "0.1.0"));
        assert!(!newer("junk", "0.1.0"));
    }

    #[test]
    fn picks_this_platform() {
        let sha = "a".repeat(64);
        let m = serde_json::json!({"version": "0.2.0", "notes": "n", "files": {"macos-aarch64": {"url": "https://vo.uy/agents/files/0.2.0/Vouy-macos-aarch64.zip", "sha256": sha}, "linux-x86_64": {"url": "http://bad", "sha256": sha}}});
        assert_eq!(pick(&m, "macos-aarch64", "0.1.0").map(|r| r.version), Some("0.2.0".into()));
        assert_eq!(pick(&m, "macos-aarch64", "0.2.0"), None);
        assert_eq!(pick(&m, "linux-x86_64", "0.1.0"), None);
        assert_eq!(pick(&m, "windows-x86_64", "0.1.0"), None);
    }

    #[test]
    #[ignore]
    fn reads_a_live_feed() {
        let r = check().expect("feed").expect("an update");
        assert!(newer(&r.version, current()));
        let file = download(&r).expect("download");
        assert!(file.is_file());
    }
}
