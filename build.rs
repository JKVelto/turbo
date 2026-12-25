//! Antes de compilar: junta os ícones num arquivo só e põe ícone, versão e manifesto no .exe.

use std::fmt::Write as _;
use std::path::Path;
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=build.rs");
    let out = env::var("OUT_DIR").unwrap();
    let mut names = String::new();
    let mut list = String::new();
    let mut n = 0u16;
    for (dir, prefix) in [("assets/icones", "I"), ("assets/arquivos", "A")] {
        let mut files: Vec<_> =
            fs::read_dir(dir).unwrap().filter_map(|f| f.ok().map(|f| f.path())).filter(|p| p.extension().is_some_and(|e| e == "svg")).collect();
        files.sort();
        for f in files {
            let stem = f.file_stem().unwrap().to_string_lossy().to_string();
            let id = stem.to_uppercase().replace(['-', '.'], "_");
            let svg = fs::read_to_string(&f).unwrap();
            let svg = svg.split_whitespace().collect::<Vec<_>>().join(" ").replace("> <", "><");
            writeln!(names, "#[allow(dead_code)] pub const {prefix}_{id}: Icon = Icon({n});").unwrap();
            writeln!(list, "    ({stem:?}, {svg:?}),").unwrap();
            n += 1;
        }
    }
    let code = format!("{names}\npub static ICONS: [(&str, &str); {n}] = [\n{list}];\n");
    fs::write(Path::new(&out).join("icones.rs"), code).unwrap();

    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // As bibliotecas do Windows só podem vir da pasta do Windows. Sem isto, um "dwmapi.dll" falso
        // largado ao lado do Turbo.exe (na pasta Downloads, por exemplo) rodaria junto com o programa.
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut r = winresource::WindowsResource::new();
        if Path::new("assets/turbo.ico").exists() {
            r.set_icon("assets/turbo.ico");
        }
        r.set("ProductName", "Turbo");
        r.set("FileDescription", "Turbo");
        r.set("CompanyName", "JKVelto");
        r.set("LegalCopyright", "Licença MIT");
        r.set("OriginalFilename", "Turbo.exe");
        r.set_language(0x0416);
        r.set_manifest(MANIFEST);
        if let Err(e) = r.compile() {
            println!("cargo:warning=recursos do Windows não entraram no programa: {e}");
        }
    }
}

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
    <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
  </application></compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
    <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
  </windowsSettings></application>
</assembly>
"#;
