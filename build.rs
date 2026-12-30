use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=src/ui.rc");
    println!("cargo:rerun-if-changed=src/ramdrive.ico");
    println!("cargo:rerun-if-env-changed=RC");
    let rc = env::var_os("RC")
        .map(PathBuf::from)
        .or_else(|| {
            let bin = PathBuf::from(env::var_os("ProgramFiles(x86)")?).join(r"Windows Kits\10\bin");
            bin.read_dir()
                .ok()?
                .flatten()
                .map(|e| e.path().join(r"x64\rc.exe"))
                .filter(|p| p.is_file())
                .max()
        })
        .unwrap_or_else(|| "rc.exe".into());
    let res = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("ui.res");
    assert!(Command::new(rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res)
        .arg("src/ui.rc")
        .status()
        .expect("Windows SDK rc.exe")
        .success());
    println!("cargo:rustc-link-arg-bin=ramdrive={}", res.display());
}
