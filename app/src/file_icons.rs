//! The picture in front of a file name. One colored set for every list of
//! files, from Material Icon Theme (MIT, in `assets/licenses`).

use gpui::{AnyElement, IntoElement, Styled, px};

use crate::theme::Theme;

/// Icons too pale for a white page. Each has a deeper twin that ends in `-light`.
const PALE: &[&str] = &["bun", "database", "deno", "javascript", "json", "lock", "next", "nim", "objective-c", "pnpm", "svg", "toml", "tune", "zig"];

/// The icon of a file by its name, or `None` for a kind nobody would recognize.
pub fn name_of(path: &str) -> Option<&'static str> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_lowercase();
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    by_name(&name).or_else(|| by_ext(ext))
}

/// Names that say more than their ending does.
fn by_name(name: &str) -> Option<&'static str> {
    let stem = name.split('.').next().unwrap_or(name);
    // `license.md` is a license, `license.rs` is code.
    let prose = matches!(name.strip_prefix(stem), Some("" | ".md" | ".txt" | ".rst" | ".markdown"));
    Some(match name {
        "package.json" | ".nvmrc" | ".node-version" => "nodejs",
        "package-lock.json" | "npm-shrinkwrap.json" | ".npmrc" | ".npmignore" => "npm",
        "yarn.lock" | ".yarnrc" | ".yarnrc.yml" => "yarn",
        "pnpm-lock.yaml" | "pnpm-workspace.yaml" => "pnpm",
        "bun.lock" | "bun.lockb" | "bunfig.toml" => "bun",
        "deno.json" | "deno.jsonc" | "deno.lock" => "deno",
        "go.mod" | "go.sum" | "go.work" => "go",
        "gemfile" | "rakefile" | "podfile" => "ruby",
        "build.gradle" | "build.gradle.kts" | "settings.gradle" | "settings.gradle.kts" | "gradlew" | "gradlew.bat" => "gradle",
        "cmakelists.txt" => "cmake",
        "gnumakefile" | "justfile" => "makefile",
        "flake.lock" => "nix",
        "requirements.txt" | "pipfile" => "python",
        "nginx.conf" => "nginx",
        ".gitignore" | ".gitattributes" | ".gitmodules" | ".gitkeep" | ".gitconfig" | ".mailmap" => "git",
        ".dockerignore" | "compose.yml" | "compose.yaml" => "docker",
        ".editorconfig" | ".env" | ".envrc" | ".dev.vars" => "tune",
        ".bashrc" | ".bash_profile" | ".zshrc" | ".zprofile" | ".zshenv" | ".profile" => "console",
        "id_rsa" | "id_ed25519" | "id_ecdsa" => "key",
        _ if name.starts_with(".env.") => "tune",
        _ if name.starts_with("docker-compose.") => "docker",
        _ if stem == "dockerfile" || name.ends_with(".dockerfile") || name == "containerfile" => "docker",
        _ if stem == "makefile" => "makefile",
        _ if name.starts_with("tsconfig.") || name.starts_with("jsconfig.") => "tsconfig",
        _ if name.starts_with("vite.config.") || name.starts_with("vitest.config.") => "vite",
        _ if name.starts_with("next.config.") => "next",
        _ if name.starts_with("tailwind.config.") => "tailwindcss",
        _ if name.starts_with("eslint.config.") || name.starts_with(".eslint") => "eslint",
        _ if name.starts_with("prettier.config.") || name.starts_with(".prettier") => "prettier",
        _ if prose && matches!(stem, "license" | "licence" | "copying" | "notice" | "unlicense") || prose && stem.starts_with("license-") => "license",
        _ if prose && stem == "readme" => "readme",
        _ => return None,
    })
}

fn by_ext(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "txt" | "text" | "rtf" | "rst" | "adoc" | "tex" | "org" | "srt" | "vtt" => "document",
        "log" | "out" => "log",
        "md" | "mdx" | "markdown" => "markdown",
        "pdf" => "pdf",
        "csv" | "tsv" | "xls" | "xlsx" | "xlsm" | "ods" | "numbers" | "parquet" => "table",
        "doc" | "docx" | "odt" | "pages" => "word",
        "ppt" | "pptx" | "odp" => "powerpoint",
        "svg" => "svg",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "icns" | "avif" | "heic" | "heif" | "tif" | "tiff" | "psd" | "ai" | "fig" | "sketch" | "xcf" | "raw" => "image",
        "mp3" | "wav" | "ogg" | "oga" | "flac" | "m4a" | "aac" | "opus" | "aif" | "aiff" | "mid" | "midi" => "audio",
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "ogv" | "wmv" | "mpg" | "mpeg" => "video",
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" | "br" | "jar" | "dmg" | "iso" | "deb" | "rpm" | "pkg" | "apk" | "ipa" => "zip",
        "ttf" | "otf" | "woff" | "woff2" | "eot" | "ttc" => "font",
        "env" | "ini" | "cfg" | "conf" | "config" | "properties" | "prefs" | "rc" | "desktop" | "service" => "tune",
        "lock" => "lock",
        "json" | "jsonc" | "json5" | "jsonl" | "ndjson" | "geojson" | "webmanifest" | "map" => "json",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "xml" | "plist" | "xsd" | "xsl" | "xslt" | "entitlements" | "storyboard" | "xib" | "csproj" | "rss" => "xml",
        "sql" | "db" | "db3" | "sqlite" | "sqlite3" | "mdb" | "dump" => "database",
        "crt" | "cer" | "csr" | "pem" | "der" => "certificate",
        "key" | "p12" | "pfx" | "p8" | "jks" | "keystore" | "gpg" | "asc" | "pub" => "key",
        "patch" | "diff" => "git",
        "mk" | "mak" => "makefile",
        "cmake" => "cmake",
        "sh" | "bash" | "zsh" | "fish" | "bat" | "cmd" | "command" | "ksh" | "awk" => "console",
        "ps1" | "psm1" | "psd1" => "powershell",
        "rs" => "rust",
        "zig" | "zon" => "zig",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "react-ts",
        "jsx" => "react",
        "js" | "mjs" | "cjs" => "javascript",
        "vue" => "vue",
        "svelte" => "svelte",
        "astro" => "astro",
        "html" | "htm" | "xhtml" => "html",
        "css" | "less" => "css",
        "scss" | "sass" => "sass",
        "py" | "pyi" | "pyw" => "python",
        "ipynb" => "jupyter",
        "go" => "go",
        "swift" => "swift",
        "m" | "mm" => "objective-c",
        "c" => "c",
        "h" => "h",
        "cpp" | "cc" | "cxx" | "ino" => "cpp",
        "hpp" | "hh" | "hxx" => "hpp",
        "cs" => "csharp",
        "fs" | "fsx" | "fsi" => "fsharp",
        "java" | "class" => "java",
        "kt" | "kts" => "kotlin",
        "groovy" => "groovy",
        "gradle" => "gradle",
        "scala" | "sc" | "sbt" => "scala",
        "clj" | "cljs" | "cljc" | "edn" => "clojure",
        "rb" | "erb" | "gemspec" => "ruby",
        "php" => "php",
        "pl" | "pm" => "perl",
        "lua" | "luau" => "lua",
        "dart" => "dart",
        "r" | "rmd" => "r",
        "jl" => "julia",
        "hs" | "lhs" => "haskell",
        "ml" | "mli" => "ocaml",
        "ex" | "exs" | "heex" => "elixir",
        "erl" | "hrl" => "erlang",
        "nim" => "nim",
        "nix" => "nix",
        "sol" => "solidity",
        "asm" | "s" => "assembly",
        "wasm" | "wat" => "webassembly",
        "graphql" | "gql" => "graphql",
        "proto" => "proto",
        "prisma" => "prisma",
        "tf" | "tfvars" | "hcl" => "terraform",
        _ => return None,
    })
}

fn asset(name: &str, dark: bool) -> String {
    let twin = if !dark && PALE.contains(&name) { "-light" } else { "" };
    format!("icons/files/{name}{twin}.svg")
}

/// The icon itself. A kind without one gets the plain page.
pub fn mark(path: &str, size: f32, t: &Theme) -> AnyElement {
    if path.to_lowercase().contains(".vouyboard") {
        return crate::ui::icon("st-board", size, t.soft).into_any_element();
    }
    match name_of(path) {
        Some(name) => gpui::img(asset(name, t.is_dark())).size(px(size)).flex_none().into_any_element(),
        None => crate::ui::icon("file", size, t.muted).into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::Assets;

    #[test]
    fn common_files_have_an_icon() {
        for (file, want) in [
            ("notes.txt", "document"),
            ("a/b/server.LOG", "log"),
            ("CHANGELOG.md", "markdown"),
            ("README.md", "readme"),
            ("LICENSE", "license"),
            ("LICENSE-MIT.txt", "license"),
            ("license.rs", "rust"),
            ("data.csv", "table"),
            ("book.xlsx", "table"),
            ("letter.docx", "word"),
            ("deck.pptx", "powerpoint"),
            ("paper.pdf", "pdf"),
            ("photo.JPEG", "image"),
            ("logo.svg", "svg"),
            ("song.mp3", "audio"),
            ("clip.mov", "video"),
            ("backup.tar.gz", "zip"),
            ("Geist.woff2", "font"),
            (".env", "tune"),
            (".env.local", "tune"),
            ("setup.ini", "tune"),
            ("Cargo.lock", "lock"),
            ("yarn.lock", "yarn"),
            ("Cargo.toml", "toml"),
            ("a.json", "json"),
            ("ci.yml", "yaml"),
            ("Info.plist", "xml"),
            ("app.sqlite", "database"),
            ("site.crt", "certificate"),
            ("server.key", "key"),
            (".gitignore", "git"),
            ("Dockerfile.dev", "docker"),
            ("Makefile", "makefile"),
            ("CMakeLists.txt", "cmake"),
            ("run.sh", "console"),
            ("C:\\x\\Main.java", "java"),
            ("Program.cs", "csharp"),
            ("main.rs", "rust"),
        ] {
            assert_eq!(name_of(file), Some(want), "{file}");
        }
        assert_eq!(name_of("what.ever"), None);
        assert_eq!(name_of("folder.d/plain"), None);
    }

    /// Every icon named above exists, and none is left over. Each is drawn as
    /// the app draws it and must stand out from the page, dark and light.
    #[test]
    fn every_icon_can_be_seen_on_every_page() {
        let source = include_str!("file_icons.rs").split("#[cfg(test)]").next().unwrap();
        let named: std::collections::BTreeSet<&str> = source.lines().filter_map(|l| l.split_once("=> \"")?.1.split('"').next()).collect();
        assert!(named.len() > 80);
        let files: std::collections::BTreeSet<String> = Assets::iter().filter_map(|p| Some(p.strip_prefix("icons/files/")?.strip_suffix(".svg")?.to_string())).filter(|n| !n.contains(' ') && !n.ends_with("-light")).collect();
        assert_eq!(named.iter().map(|n| n.to_string()).collect::<std::collections::BTreeSet<_>>(), files);

        let renderer = gpui::SvgRenderer::new(std::sync::Arc::new(Assets));
        let light = |c: [f32; 3]| {
            let v = c.map(|x| if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) });
            0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2]
        };
        let mut weak = vec![];
        for name in &named {
            for (dark, page) in [(true, 0x14 as f32 / 255.), (false, 1.)] {
                let path = asset(name, dark);
                let bytes = Assets::get(&path).unwrap_or_else(|| panic!("no {path}")).data;
                let image = renderer.render_single_frame(&bytes, 1.0).unwrap();
                assert_eq!(image.size(0).width.0, 32, "{path} is drawn at its own size");
                let ground = light([page; 3]);
                // Pixels that differ clearly from the page, of 32 by 32.
                let seen = image
                    .as_bytes(0)
                    .unwrap()
                    .chunks(4)
                    .filter(|p| p[3] > 128)
                    .filter(|p| {
                        let l = light([p[2] as f32 / 255., p[1] as f32 / 255., p[0] as f32 / 255.]);
                        (l.max(ground) + 0.05) / (l.min(ground) + 0.05) >= 2.
                    })
                    .count();
                if seen < 80 {
                    weak.push(format!("{path}: {seen}"));
                }
            }
        }
        assert!(weak.is_empty(), "{}", weak.join("\n"));
    }
}
