fn main() {
    println!("cargo:rerun-if-changed=assets/juniper.ico");
    translations();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/juniper.ico")
            .set_manifest(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="Sulfurite.JuniperMusic" version="1.0.0.0" processorArchitecture="*"/>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
</assembly>"#)
            .compile()
            .expect("Windows icon resource");
    }
}

/// Turns each `src/i18n/<code>.tsv` (`Russian<TAB>translation` per line) into a
/// sorted static array for `src/i18n.rs`.
fn translations() {
    use std::fmt::Write as _;
    let mut out = String::new();
    for (code, name) in [("en", "EN")] {
        let path = format!("src/i18n/{code}.tsv");
        println!("cargo:rerun-if-changed={path}");
        let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
        let unescape = |text: &str| text.replace("\\n", "\n").replace("\\t", "\t");
        let mut pairs = Vec::new();
        for (number, line) in text.lines().enumerate() {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('\t') else {
                panic!("{path}:{}: expected `Russian<TAB>translation`", number + 1);
            };
            assert!(!value.contains('\t'), "{path}:{}: more than one tab", number + 1);
            pairs.push((unescape(key), unescape(value), number + 1));
        }
        pairs.sort_by(|a, b| a.0.cmp(&b.0));
        for pair in pairs.windows(2) {
            assert!(pair[0].0 != pair[1].0, "{path}:{}: {:?} is also on line {}", pair[1].2, pair[1].0, pair[0].2);
        }
        let _ = writeln!(out, "static {name}: &[(&str, &str)] = &[");
        for (key, value, _) in &pairs {
            let _ = writeln!(out, "    ({key:?}, {value:?}),");
        }
        let _ = writeln!(out, "];");
    }
    let target = std::path::Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("i18n_tables.rs");
    std::fs::write(target, out).expect("write i18n tables");
}
