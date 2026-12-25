use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.parent().unwrap().to_path_buf();
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("zig");
    let release = std::env::var("PROFILE").map(|p| p == "release").unwrap_or(false);
    let optimize = if release { "ReleaseFast" } else { "Debug" };

    println!("cargo:rerun-if-changed={}", root.join("build.zig").display());
    println!("cargo:rerun-if-changed={}", root.join("build_test_env.zig").display());
    println!("cargo:rerun-if-changed={}", root.join("src").display());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=VOUY_GOOGLE_OAUTH_CLIENT_SECRET");
    if root.join(".google-oauth-client-secret").exists() {
        println!("cargo:rerun-if-changed={}", root.join(".google-oauth-client-secret").display());
    }
    println!("cargo::rustc-check-cfg=cfg(vouy_fm)");
    println!("cargo::rustc-check-cfg=cfg(vouy_preview)");

    let mut cmd = Command::new("zig");
    cmd.current_dir(&root)
        .arg("build")
        .arg("app-lib")
        .arg(format!("-Doptimize={optimize}"))
        .arg("--prefix")
        .arg(&out);
    if let Ok(target) = std::env::var("VOUY_ZIG_TARGET") {
        cmd.arg(format!("-Dtarget={target}"));
    } else if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        cmd.arg("-Dtarget=x86_64-windows-msvc");
    } else if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
        && std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64")
    {
        // Keep the embedded core portable across x86-64 Linux machines. The
        // host-derived Zig target can enable instructions unavailable on the
        // machine that later runs the AppImage, which terminates as SIGILL.
        cmd.arg("-Dtarget=x86_64-linux-gnu");
    }
    let status = cmd.status().expect("failed to run zig, is Zig 0.17 installed and on PATH?");
    if !status.success() {
        panic!("zig build app-lib failed");
    }

    println!("cargo:rustc-link-search=native={}", out.join("lib").display());
    println!("cargo:rustc-link-lib=static=vouy_app");
    match std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default().as_str() {
        "linux" => {
            for lib in ["c", "m", "pthread", "dl", "rt"] {
                println!("cargo:rustc-link-lib={lib}");
            }
        }
        "windows" => {
            if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
                println!("cargo:rustc-link-arg=/STACK:67108864");
            }
            #[cfg(windows)]
            {
                println!("cargo:rerun-if-changed=windows_acl.c");
                cc::Build::new().file("windows_acl.c").compile("vouy_acl");
                let mut res = winresource::WindowsResource::new();
                res.set_icon(&manifest.join("assets/icon/vouy.ico").display().to_string());
                res.set("ProductName", "Vouy");
                res.set("FileDescription", "Vouy");
                res.set("CompanyName", "Woozlit");
                if let Err(e) = res.compile() {
                    println!("cargo:warning=could not embed the Windows icon: {e}");
                }
            }
            for lib in ["ws2_32", "advapi32", "kernel32", "ntdll", "userenv", "crypt32", "bcrypt", "ole32", "shell32", "user32", "gdi32", "oleaut32", "dwmapi", "shcore"] {
                println!("cargo:rustc-link-lib={lib}");
            }
        }
        "macos" => {
            for framework in ["CoreFoundation", "ApplicationServices", "Carbon", "CoreServices"] {
                println!("cargo:rustc-link-lib=framework={framework}");
            }
            build_apple_fm(&manifest);
            build_apple_preview(&manifest);
        }
        _ => {}
    }
}

fn build_apple_preview(manifest: &PathBuf) {
    println!("cargo:rerun-if-changed=apple/preview.swift");
    println!("cargo:rerun-if-changed=apple/glide_hud.swift");
    println!("cargo:rerun-if-changed=apple/pet.swift");
    println!("cargo:rerun-if-changed=apple/voice.swift");
    println!("cargo:rerun-if-changed=apple/window_glass.swift");
    println!("cargo:rerun-if-changed=apple/objc_try.m");
    let query = |program: &str, args: &[&str]| -> Option<String> {
        let out = Command::new(program).args(args).output().ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if text.is_empty() { None } else { Some(text) }
    };
    let Some(sdk) = query("xcrun", &["--show-sdk-path"]) else { return };
    let Some(swiftc) = query("xcrun", &["--find", "swiftc"]) else { return };
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        _ => return,
    };
    let deployment = std::env::var("MACOSX_DEPLOYMENT_TARGET").ok().and_then(|v| v.split('.').next().and_then(|m| m.parse::<u32>().ok())).unwrap_or(12).max(12);
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("apple");
    let _ = std::fs::create_dir_all(&out);
    let source = manifest.join("apple/preview.swift");
    let glide_source = manifest.join("apple/glide_hud.swift");
    let status = Command::new(&swiftc)
        .args(["-emit-library", "-static", "-parse-as-library", "-swift-version", "5", "-O", "-module-name", "vouy_preview"])
        .arg("-target")
        .arg(format!("{arch}-apple-macos{deployment}.0"))
        .arg("-sdk")
        .arg(&sdk)
        .arg(&source)
        .arg(&glide_source)
        .arg(manifest.join("apple/pet.swift"))
        .arg(manifest.join("apple/voice.swift"))
        .arg(manifest.join("apple/window_glass.swift"))
        .arg("-o")
        .arg(out.join("libvouypreview.a"))
        .status();
    if !status.is_ok_and(|s| s.success()) {
        println!("cargo:warning=Native browser preview skipped: swiftc failed");
        return;
    }
    let objc_src = manifest.join("apple/objc_try.m");
    let objc_obj = out.join("objc_try.o");
    let objc_lib = out.join("libvouyobjctry.a");
    let clang_ok = Command::new("xcrun")
        .args(["clang", "-c", "-O2", "-fobjc-arc", "-fobjc-exceptions"])
        .arg("-target")
        .arg(format!("{arch}-apple-macos{deployment}.0"))
        .arg("-isysroot")
        .arg(&sdk)
        .arg(&objc_src)
        .arg("-o")
        .arg(&objc_obj)
        .status()
        .is_ok_and(|s| s.success());
    let ar_ok = clang_ok
        && Command::new("ar")
            .args(["rcs"])
            .arg(&objc_lib)
            .arg(&objc_obj)
            .status()
            .is_ok_and(|s| s.success());
    if !ar_ok {
        println!("cargo:warning=Native browser preview skipped: objc_try.m compile failed");
        return;
    }
    let toolchain_libs = PathBuf::from(&swiftc).parent().and_then(|p| p.parent()).map(|p| p.join("lib/swift/macosx"));
    println!("cargo:rustc-cfg=vouy_preview");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=vouypreview");
    println!("cargo:rustc-link-lib=static=vouyobjctry");
    println!("cargo:rustc-link-search=native=/usr/lib/swift");
    println!("cargo:rustc-link-search=native={}/usr/lib/swift", sdk);
    if let Some(dir) = toolchain_libs {
        println!("cargo:rustc-link-search=native={}", dir.display());
    }
    swift_rpath();
    println!("cargo:rustc-link-arg=-Wl,-framework,WebKit");
    println!("cargo:rustc-link-arg=-Wl,-framework,UserNotifications");
    println!("cargo:rustc-link-arg=-Wl,-framework,AppKit");
    println!("cargo:rustc-link-arg=-Wl,-framework,Speech");
    println!("cargo:rustc-link-arg=-Wl,-framework,AVFoundation");
    println!("cargo:rustc-link-arg=-Wl,-framework,CoreAudio");
    println!("cargo:rustc-link-arg=-Wl,-framework,CoreGraphics");
    println!("cargo:rustc-link-arg=-Wl,-framework,ApplicationServices");
}

fn build_apple_fm(manifest: &PathBuf) {
    println!("cargo:rerun-if-changed=apple/fm.swift");
    let query = |program: &str, args: &[&str]| -> Option<String> {
        let out = Command::new(program).args(args).output().ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if text.is_empty() { None } else { Some(text) }
    };
    let Some(sdk) = query("xcrun", &["--show-sdk-path"]) else { return };
    if !PathBuf::from(&sdk).join("System/Library/Frameworks/FoundationModels.framework").exists() {
        return;
    }
    let Some(swiftc) = query("xcrun", &["--find", "swiftc"]) else { return };
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        _ => return,
    };
    let deployment = std::env::var("MACOSX_DEPLOYMENT_TARGET").ok().and_then(|v| v.split('.').next().and_then(|m| m.parse::<u32>().ok())).unwrap_or(12).max(12);
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("apple");
    let _ = std::fs::create_dir_all(&out);
    let source = manifest.join("apple/fm.swift");
    let status = Command::new(&swiftc)
        .args(["-emit-library", "-static", "-parse-as-library", "-swift-version", "5", "-O", "-module-name", "vouy_fm"])
        .arg("-target")
        .arg(format!("{arch}-apple-macos{deployment}.0"))
        .arg("-sdk")
        .arg(&sdk)
        .arg(&source)
        .arg("-o")
        .arg(out.join("libvouyfm.a"))
        .status();
    if !status.is_ok_and(|s| s.success()) {
        println!("cargo:warning=Apple Intelligence support skipped: swiftc failed");
        return;
    }
    let toolchain_libs = PathBuf::from(&swiftc).parent().and_then(|p| p.parent()).map(|p| p.join("lib/swift/macosx"));
    println!("cargo:rustc-cfg=vouy_fm");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=vouyfm");
    println!("cargo:rustc-link-search=native=/usr/lib/swift");
    println!("cargo:rustc-link-search=native={}/usr/lib/swift", sdk);
    if let Some(dir) = toolchain_libs {
        println!("cargo:rustc-link-search=native={}", dir.display());
    }
    swift_rpath();
    println!("cargo:rustc-link-arg=-Wl,-weak_framework,FoundationModels");
    println!("cargo:rustc-link-arg=-Wl,-framework,Foundation");
}

/// Two Swift libraries need this path, and the linker warns when it is given twice.
fn swift_rpath() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift"));
}
