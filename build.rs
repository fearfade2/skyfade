//! Optional file icon/version metadata on GNU Windows builds; no runtime behavior.
use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=packaging/okno.rc");
    println!("cargo:rerun-if-changed=packaging/okno.ico");
    if env::var("TARGET").as_deref() != Ok("x86_64-pc-windows-gnu") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR")).join("okno-res.o");
    match Command::new("x86_64-w64-mingw32-windres")
        .args(["packaging/okno.rc", "-O", "coff", "-o"])
        .arg(&out)
        .status()
    {
        Ok(status) if status.success() => {
            println!("cargo:rustc-link-arg-bin=okno-assistant={}", out.display())
        }
        _ => println!("cargo:warning=Windows metadata icon not compiled; windres unavailable"),
    }
}
