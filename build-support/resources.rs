// Shared by the build scripts. Writes a Windows .res file with the icon,
// version details and manifest, so building needs no resource compiler and no
// extra crates. The formats are documented on Microsoft Learn under
// "Resource File Formats" and "VS_VERSIONINFO".

use std::path::{Path, PathBuf};
use std::{env, fs};

pub struct Program<'a> {
    pub description: &'a str,
    pub file_name: &'a str,
    pub icons: &'a [(u16, &'a str)],
}

const LANGUAGE_EN_US: u16 = 0x0409;

fn align(out: &mut Vec<u8>) {
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes).collect()
}

fn entry(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    align(out);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for value in [0xffff, kind, 0xffff, id] {
        out.extend(value.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes());
    out.extend(0x1030u16.to_le_bytes());
    out.extend(if kind == 0 { 0 } else { LANGUAGE_EN_US }.to_le_bytes());
    out.extend([0; 8]);
    out.extend(data);
}

fn version_node(
    key: &str,
    value: &[u8],
    value_length: u16,
    text: bool,
    rest: &[Vec<u8>],
) -> Vec<u8> {
    let mut out = vec![0, 0];
    out.extend(value_length.to_le_bytes());
    out.extend(u16::from(text).to_le_bytes());
    out.extend(wide(key));
    align(&mut out);
    out.extend(value);
    for child in rest {
        align(&mut out);
        out.extend(child);
    }
    let length = out.len() as u16;
    out[..2].copy_from_slice(&length.to_le_bytes());
    out
}

fn version_info(program: &Program, version: &str) -> Vec<u8> {
    let mut parts = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    let mut part = || parts.next().unwrap_or(0);
    let (high, low) = (part() << 16 | part(), part() << 16);
    let mut fixed = Vec::new();
    for value in [0xfeef_04bd, 0x1_0000, high, low, high, low, 0x3f, 0, 0x4_0004, 1, 0, 0, 0u32] {
        fixed.extend(value.to_le_bytes());
    }
    let strings: Vec<Vec<u8>> = [
        ("CompanyName", "Positron"),
        ("FileDescription", program.description),
        ("FileVersion", version),
        ("InternalName", program.file_name),
        ("OriginalFilename", program.file_name),
        ("ProductName", "Positron"),
        ("ProductVersion", version),
    ]
    .iter()
    .map(|(key, value)| {
        let length = value.encode_utf16().count() as u16 + 1;
        version_node(key, &wide(value), length, true, &[])
    })
    .collect();
    let table = version_node("040904b0", &[], 0, true, &strings);
    let translation: Vec<u8> =
        [LANGUAGE_EN_US, 0x04b0].iter().flat_map(|v| v.to_le_bytes()).collect();
    let children = [
        version_node("StringFileInfo", &[], 0, true, &[table]),
        version_node(
            "VarFileInfo",
            &[],
            0,
            true,
            &[version_node("Translation", &translation, 4, false, &[])],
        ),
    ];
    version_node("VS_VERSION_INFO", &fixed, fixed.len() as u16, false, &children)
}

fn manifest(name: &str, version: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="PositronRAM.{name}" version="{version}.0" processorArchitecture="amd64"/>
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="amd64" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
    <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
  </application></compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
  </windowsSettings></application>
</assembly>"#
    )
}

fn add_icon(out: &mut Vec<u8>, group: u16, next_image: &mut u16, path: &Path) {
    let file = fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let count = u16::from_le_bytes([file[4], file[5]]);
    let mut directory = file[..6].to_vec();
    for index in 0..usize::from(count) {
        let at = 6 + index * 16;
        let number =
            |o: usize| u32::from_le_bytes(file[at + o..at + o + 4].try_into().unwrap()) as usize;
        let (size, offset) = (number(8), number(12));
        directory.extend(&file[at..at + 12]);
        directory.extend(next_image.to_le_bytes());
        entry(out, 3, *next_image, &file[offset..offset + size]);
        *next_image += 1;
    }
    entry(out, 14, group, &directory);
}

/// Writes the resources and returns the path to hand to the linker.
pub fn write(root: &Path, program: &Program) -> PathBuf {
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let mut out = Vec::new();
    entry(&mut out, 0, 0, &[]);
    out[24..32].fill(0);
    out[20..24].fill(0);
    let mut next_image = 1;
    for (id, file) in program.icons {
        let path = root.join("assets").join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        add_icon(&mut out, *id, &mut next_image, &path);
    }
    entry(&mut out, 16, 1, &version_info(program, &version));
    let name = program.file_name.trim_end_matches(".exe");
    entry(&mut out, 24, 1, manifest(name, &version).as_bytes());
    align(&mut out);
    let path = PathBuf::from(env::var("OUT_DIR").unwrap()).join(format!("{name}.res"));
    fs::write(&path, out).unwrap();
    path
}

/// Flags every Positron program is linked with: no generated manifest, and
/// DLLs only from System32 so a file in the download folder is never loaded.
pub const LINK_FLAGS: [&str; 2] = ["/MANIFEST:NO", "/DEPENDENTLOADFLAG:0x800"];
