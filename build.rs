#[path = "localization/build_check.rs"]
mod build_check;
#[path = "localization/extract.rs"]
mod extract;

fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
        && std::env::var("DEBUG").as_deref() == Ok("false")
    {
        println!("cargo:rustc-link-arg=/DEBUG:NONE");
    }

    // Rune's Windows DX12 first frame needs more than the default PE stack reserve.
    // Reserve virtual address space for this executable only; keep the GPU backend unchanged.
    if std::env::var_os("CARGO_FEATURE_RUNE_UI").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-link-arg-bin=neuromita=/STACK:8388608");
    }

    let root = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        embed_windows_icon(&root, &output);
    }
    println!("cargo:rerun-if-changed=localization");
    let source_roots: Vec<String> = serde_json::from_str(
        &std::fs::read_to_string(root.join("localization/sources.json")).unwrap(),
    )
    .expect("localization source roots");
    for path in source_roots {
        println!("cargo:rerun-if-changed={path}");
    }
    let messages = extract::extract_sources(&root).expect("extract localization declarations");
    let message_json = serde_json::to_string_pretty(&messages).unwrap();
    let mut catalogs = Vec::new();
    let mut bundled = String::new();
    for (constant, folder) in [
        ("BUNDLED_LEGACY", "localization/python"),
        ("BUNDLED_OVERRIDES", "localization/catalogs"),
    ] {
        bundled.push_str(&format!("const {constant}: &[(&str, &str)] = &[\n"));
        let mut paths = std::fs::read_dir(root.join(folder))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        paths.sort();
        for path in paths {
            let name = path.file_stem().unwrap().to_str().unwrap();
            if path.extension().is_none_or(|e| e != "json")
                || name.starts_with('_')
                || name == "manifest"
            {
                continue;
            }
            catalogs.push((name.to_owned(), std::fs::read_to_string(&path).unwrap()));
            bundled.push_str(&format!(
                "({:?}, include_str!({:?})),\n",
                name,
                path.to_str().unwrap()
            ));
        }
        bundled.push_str("];\n");
    }
    if let Err(error) = build_check::validate(messages, &catalogs) {
        eprintln!("bundled translations failed validation: {error}");
        std::process::exit(1);
    }
    std::fs::write(output.join("localization-messages.json"), message_json).unwrap();
    std::fs::write(output.join("localization-bundled.rs"), bundled).unwrap();
    bundle_files(
        &root.join("Prompts"),
        &output.join("bundled-prompts.rs"),
        "BUNDLED_PROMPTS",
    );
    bundle_files(
        &root.join("resources/native-workers/metadata"),
        &output.join("bundled-worker-metadata.rs"),
        "BUNDLED_WORKER_METADATA",
    );
}

fn embed_windows_icon(root: &std::path::Path, output: &std::path::Path) {
    let icon = root.join("assets/launcher_ui/NM_Logo.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let source = output.join("neuromita-icon.rc");
    let resource = output.join("neuromita-icon.res");
    let icon_path = icon
        .to_str()
        .expect("Unicode Windows icon path")
        .replace('\\', "/");
    std::fs::write(&source, format!("1 ICON \"{icon_path}\"\n"))
        .expect("write Windows icon resource script");

    let target = std::env::var("TARGET").expect("Cargo target");
    let mut compiler =
        find_msvc_tools::find(&target, "rc.exe").expect("Windows SDK resource compiler (rc.exe)");
    let status = compiler
        .arg("/nologo")
        .arg("/fo")
        .arg(&resource)
        .arg(&source)
        .status()
        .expect("run Windows resource compiler");
    assert!(
        status.success(),
        "compile NeuroMita icon resource: {status}"
    );
    println!("cargo:rustc-link-arg-bin=neuromita={}", resource.display());
}

fn bundle_files(root: &std::path::Path, output: &std::path::Path, constant: &str) {
    use std::fmt::Write;

    fn collect(directory: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(directory).expect("read bundled resource directory") {
            let entry = entry.expect("read bundled resource entry");
            let kind = entry.file_type().expect("read bundled resource entry type");
            if kind.is_dir() {
                collect(&entry.path(), files);
            } else if kind.is_file() {
                files.push(entry.path());
            }
        }
    }

    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    collect(root, &mut files);
    files.sort();
    assert!(!files.is_empty(), "bundled resource directory is empty");
    let mut source = format!("const {constant}: &[(&str, &[u8])] = &[\n");
    for path in files {
        let relative = path.strip_prefix(root).unwrap();
        writeln!(source, "({relative:?}, include_bytes!({path:?})),").unwrap();
    }
    source.push_str("];\n");
    std::fs::write(output, source).expect("write bundled resource index");
}
