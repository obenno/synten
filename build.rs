//! Embeds a Windows UTF-8 / longPathAware manifest and VERSIONINFO metadata into `synten.exe`
//! when compiling for Windows targets, with zero third-party build dependencies.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=SYNTEN_REQUIRE_WIN32_RESOURCE");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR not set"));
    let pkg_version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let (major, minor, patch) = parse_version_triple(&pkg_version);
    let require_res = env::var("SYNTEN_REQUIRE_WIN32_RESOURCE").as_deref() == Ok("1");

    let manifest_path = out_dir.join("win32-synten.manifest");
    let rc_path = out_dir.join("win32-synten.rc");

    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
</assembly>
"#;

    let rc_body = format!(
        r#"1 24 "win32-synten.manifest"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "synten contributors"
      VALUE "FileDescription", "synten comparative-genomics synteny engine"
      VALUE "FileVersion", "{pkg_version}"
      VALUE "InternalName", "synten"
      VALUE "LegalCopyright", "Copyright synten contributors - MIT OR Apache-2.0"
      VALUE "OriginalFilename", "synten.exe"
      VALUE "ProductName", "synten"
      VALUE "ProductVersion", "{pkg_version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#
    );

    fs::write(&manifest_path, manifest_xml).expect("write win32-synten.manifest");
    fs::write(&rc_path, rc_body).expect("write win32-synten.rc");

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_env == "msvc" {
        let res_path = out_dir.join("synten.res");
        if let Some(rc_exe) = find_windows_sdk_rc() {
            let status = Command::new(&rc_exe)
                .arg("/nologo")
                .arg("/c65001")
                .arg("/fo")
                .arg(&res_path)
                .arg(&rc_path)
                .current_dir(&out_dir)
                .status();
            match status {
                Ok(s) if s.success() => {
                    println!("cargo:rustc-link-arg-bin=synten={}", res_path.display());
                    return;
                }
                Ok(s) => {
                    fail_or_warn(
                        require_res,
                        &format!("Windows resource compiler {:?} failed with {s}", rc_exe),
                    );
                    return;
                }
                Err(e) => {
                    fail_or_warn(require_res, &format!("failed to spawn {:?}: {e}", rc_exe));
                    return;
                }
            }
        }
        fail_or_warn(
            require_res,
            "Windows SDK rc.exe not found; skipping synten.exe VERSIONINFO/UTF-8 manifest embedding",
        );
    } else if target_env == "gnu" {
        let obj_path = out_dir.join("synten-res.o");
        let status = Command::new("windres")
            .current_dir(&out_dir)
            .args([
                "--use-temp-file",
                "-O",
                "coff",
                "-c",
                "65001",
                "-I",
                ".",
                "win32-synten.rc",
                "-o",
                "synten-res.o",
            ])
            .status();
        match status {
            Ok(s) if s.success() => {
                println!("cargo:rustc-link-arg-bin=synten={}", obj_path.display());
            }
            Ok(s) => fail_or_warn(require_res, &format!("windres failed with {s}")),
            Err(e) => fail_or_warn(require_res, &format!("windres unavailable: {e}")),
        }
    }
}

fn fail_or_warn(require: bool, msg: &str) {
    if require {
        panic!("SYNTEN_REQUIRE_WIN32_RESOURCE=1: {msg}");
    } else {
        println!("cargo:warning={msg}");
    }
}

fn parse_version_triple(ver: &str) -> (u16, u16, u16) {
    let core = ver.split(['-', '+']).next().unwrap_or("0.0.0");
    let mut parts = core.split('.').map(|p| p.parse::<u16>().unwrap_or(0));
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    (major, minor, patch)
}

fn find_windows_sdk_rc() -> Option<PathBuf> {
    if Command::new("rc.exe")
        .arg("/?")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok()
    {
        return Some(PathBuf::from("rc.exe"));
    }

    let arch_dir = match env::consts::ARCH {
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => "x64",
    };

    let mut kit_roots: Vec<PathBuf> = Vec::new();
    if let Some(sdk_dir) = env::var_os("WindowsSdkDir") {
        kit_roots.push(PathBuf::from(sdk_dir).join("bin"));
    }
    for env_key in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(pf) = env::var_os(env_key) {
            kit_roots.push(
                PathBuf::from(pf)
                    .join("Windows Kits")
                    .join("10")
                    .join("bin"),
            );
        }
    }

    for bin_root in kit_roots {
        if let Some(found) = newest_rc_under(&bin_root, arch_dir) {
            return Some(found);
        }
    }
    None
}

fn newest_rc_under(bin_root: &Path, arch_dir: &str) -> Option<PathBuf> {
    let direct = bin_root.join(arch_dir).join("rc.exe");
    if direct.is_file() {
        return Some(direct);
    }
    let entries = fs::read_dir(bin_root).ok()?;
    let mut versioned: Vec<(Vec<u64>, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("10.") {
            continue;
        }
        let candidate = entry.path().join(arch_dir).join("rc.exe");
        if candidate.is_file() {
            let key: Vec<u64> = name_str
                .split('.')
                .map(|part| part.parse::<u64>().unwrap_or(0))
                .collect();
            versioned.push((key, candidate));
        }
    }
    versioned.sort_by(|a, b| a.0.cmp(&b.0));
    versioned.pop().map(|(_, p)| p)
}
