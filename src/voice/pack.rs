//! One opt-in language pack. Never load a model or executable library from
//! the working directory, PATH, a command string or a download URL.
use super::{active, AtomicBool};
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::CString,
    fs::{self, File, Metadata},
    io::Read,
    path::{Path, PathBuf},
};

const MISSING: &str = "Нет голосового пакета. Распакуйте папку voice рядом с приложением.";
const INVALID: &str = "Проверьте голосовой пакет: файлы отличаются от оригинала.";
const PATH_ERR: &str =
    "Переместите приложение и папку voice в локальную папку с коротким латинским именем.";

// Pinned, unmodified Vosk 0.3.45 runtime and vosk-model-small-ru-0.22.
// The first entry for each platform is the only library to load explicitly.
type Entry = (&'static str, u64, &'static str);
#[cfg(target_os = "linux")]
const RUNTIME: &[Entry] = &[(
    "libvosk.so",
    25986496,
    "85c4654de3acdeb99abab86eeb2a6e603927d37089597c0fcc33d8638dc2ccaf",
)];
#[cfg(target_os = "windows")]
const RUNTIME: &[Entry] = &[
    (
        "libvosk.dll",
        26447872,
        "9331c2f6a32cf77141af27c9750e79532718f51bbc2e3cea3c60f14ca4251e4e",
    ),
    (
        "libgcc_s_seh-1.dll",
        606425,
        "201bf8a54ebb490f93ea4beb20740a483bf67036b90b5720f32d0c746a72d1e9",
    ),
    (
        "libstdc++-6.dll",
        26619146,
        "a1d96a848a567d7657e152cfe92e2fd62da412968cc11ec8bdb04bf20ebc5747",
    ),
    (
        "libwinpthread-1.dll",
        366907,
        "92caeb8a4ea281c674003462a233f3b445b685b0a6f93eb11254feda2dda9cde",
    ),
];
const MODEL: &[Entry] = &[
    (
        "model/README",
        660,
        "b662517cacda14945e159538d6dd8faff23bd706e024c4fb338b6013c9939b9e",
    ),
    (
        "model/am/final.mdl",
        15862383,
        "36d67b53dc90d96ea48097f9e17e7c5937689ad76cb8bed25091317bbaf25919",
    ),
    (
        "model/conf/mfcc.conf",
        131,
        "1e2228006d01d805ad1c267fee9f79709ca87ac51bd82b0e3f5c69ba543f0fc4",
    ),
    (
        "model/conf/model.conf",
        289,
        "dd7178da0e99fdbe489816c1e9702c3daa28e02accacc2993e0becb7af33b80c",
    ),
    (
        "model/graph/Gr.fst",
        32288259,
        "189b4f67c69eb34b9d8b47b12f184665e5445667ca5264579b61c6b9eb2cef1e",
    ),
    (
        "model/graph/HCLr.fst",
        32993810,
        "0b096f4676f306aa3e60d2244ef1e24c5c699b8794acf3c3946b59bcc9dca831",
    ),
    (
        "model/graph/disambig_tid.int",
        25,
        "c3af3dbc5eb301c4b282480d785c04b1642a8db83210a12332e9790e50146fd2",
    ),
    (
        "model/graph/phones/word_boundary.int",
        2166,
        "23081404fe1cc7338c013a4beec133637147d60472c06ab64ff88ee3d028a7b5",
    ),
    (
        "model/ivector/final.dubm",
        168048,
        "7dffe22bd992d7274fba925632bded4756d82dfd9b962d3c703110251fdf35b8",
    ),
    (
        "model/ivector/final.ie",
        9927287,
        "94f2558d00fe199ac01409281352eb16707ec075baaf9cc0d7b53011583cfa0e",
    ),
    (
        "model/ivector/final.mat",
        44975,
        "956577d396b636fe359b4321f10df5ed6a76bdfdec366b4a2b7d3242e524f04f",
    ),
    (
        "model/ivector/global_cmvn.stats",
        1077,
        "c600cbf4acfbfac99d587040d48dc31129cd635b112ff15bfa2e9d3b0cece1f8",
    ),
    (
        "model/ivector/online_cmvn.conf",
        95,
        "a2f3571754b64297cb7efb2e7ca3df61995c5a45fcbb97188f90613552bb2dfe",
    ),
    (
        "model/ivector/splice.conf",
        35,
        "9f0c5f7c82d18eaf25d8bce470efa9f7741f88411fe428774bc0a9bb69a24756",
    ),
];
const DIRS: &[&str] = &[
    "model",
    "model/am",
    "model/conf",
    "model/graph",
    "model/graph/phones",
    "model/ivector",
];

pub(super) struct Pack(PathBuf);

impl Pack {
    pub(super) fn locate() -> Result<Self, String> {
        if !cfg!(target_arch = "x86_64") {
            return Err("Русский голосовой пакет доступен только на x86-64.".into());
        }
        let exe = env::current_exe().map_err(|_| MISSING)?;
        let dir = exe.parent().ok_or(MISSING)?.join("voice");
        #[cfg(windows)]
        {
            use std::path::{Component, Prefix};
            let Some(Component::Prefix(prefix)) = dir.components().next() else {
                return Err(PATH_ERR.into());
            };
            if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
                return Err(PATH_ERR.into());
            }
        }
        let pack = Self(dir);
        pack.check_layout()?;
        Ok(pack)
    }

    fn check_layout(&self) -> Result<(), String> {
        for dir in std::iter::once("").chain(DIRS.iter().copied()) {
            let path = if dir.is_empty() {
                self.0.clone()
            } else {
                self.0.join(dir)
            };
            let meta = fs::symlink_metadata(&path).map_err(|_| MISSING)?;
            if !meta.is_dir() || linked(&meta) {
                return Err(INVALID.into());
            }
            // Kaldi may read additional configuration if present. Reject
            // unknown model files and unpinned side-by-side DLLs.
            for child in fs::read_dir(&path).map_err(|_| INVALID)? {
                let name = child.map_err(|_| INVALID)?.file_name();
                let name = name.to_str().ok_or(INVALID)?;
                if dir.is_empty() && matches!(name, "LICENSES" | "README.txt" | "SHA256SUMS") {
                    continue;
                }
                let rel = if dir.is_empty() {
                    name.to_owned()
                } else {
                    format!("{dir}/{name}")
                };
                if !DIRS.contains(&rel.as_str()) && !entries().any(|e| e.0 == rel) {
                    return Err(INVALID.into());
                }
            }
        }
        for &(name, len, _) in entries() {
            let meta = fs::symlink_metadata(self.0.join(name)).map_err(|_| MISSING)?;
            if !meta.is_file() || linked(&meta) || meta.len() != len {
                return Err(INVALID.into());
            }
        }
        Ok(())
    }

    pub(super) fn verify(&self, cancel: &AtomicBool) -> Result<(), String> {
        active(cancel)?;
        self.check_layout()?;
        for &(name, size, hash) in entries() {
            verify_file(&self.0.join(name), size, hash, cancel)?;
        }
        active(cancel)
    }

    pub(super) fn library(&self) -> PathBuf {
        self.0.join(RUNTIME[0].0)
    }

    pub(super) fn model_path(&self) -> Result<CString, String> {
        narrow_path(&self.0.join("model"))
    }
}

fn entries() -> impl Iterator<Item = &'static Entry> {
    MODEL.iter().chain(RUNTIME.iter())
}

fn linked(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reject directory junctions and reparse points as well as symlinks.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn verify_file(path: &Path, size: u64, hash: &str, cancel: &AtomicBool) -> Result<(), String> {
    let mut file = File::open(path).map_err(|_| INVALID)?.take(size + 1);
    let mut digest = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0;
    loop {
        active(cancel)?;
        let n = file.read(&mut buf).map_err(|_| INVALID)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
        total += n as u64;
    }
    if total != size || format!("{:x}", digest.finalize()) != hash {
        return Err(INVALID.into());
    }
    Ok(())
}

#[cfg(unix)]
fn narrow_path(path: &Path) -> Result<CString, String> {
    use std::os::unix::ffi::OsStrExt;
    CString::new(path.as_os_str().as_bytes()).map_err(|_| PATH_ERR.to_string())
}

#[cfg(windows)]
fn narrow_path(path: &Path) -> Result<CString, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    // The pinned MinGW build opens model files using narrow CRT paths.
    // Avoid a lossy encoding that could silently address a different folder.
    let ascii = |s: &str| {
        let s = s.strip_prefix(r"\\?\").unwrap_or(s);
        if s.is_ascii() && s.len() < 220 {
            CString::new(s).ok()
        } else {
            None
        }
    };
    if let Some(p) = path.to_str().and_then(ascii) {
        return Ok(p);
    }
    let input: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut short = [0u16; 260];
    // SAFETY: NUL-terminated input and separate writable output with its
    // length in UTF-16 code units.
    let n = unsafe { GetShortPathNameW(input.as_ptr(), short.as_mut_ptr(), short.len() as u32) }
        as usize;
    if n == 0 || n >= short.len() {
        return Err(PATH_ERR.into());
    }
    let s = String::from_utf16(&short[..n]).map_err(|_| PATH_ERR)?;
    ascii(&s).ok_or_else(|| PATH_ERR.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn manifest_contains_only_unique_relative_paths_and_pinned_hashes() {
        let mut names = BTreeSet::new();
        for &(name, size, sha) in entries() {
            assert!(names.insert(name));
            assert!(Path::new(name)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_))));
            assert!(size > 0 && size <= 40_000_000);
            assert_eq!(sha.len(), 64);
            assert!(sha.bytes().all(|b| b.is_ascii_hexdigit()));
        }
        assert!(RUNTIME[0].0.starts_with("libvosk."));
    }

    #[test]
    fn checksum_failure_and_cancellation_stop_verification() {
        let path = env::current_exe().unwrap();
        let stop = AtomicBool::new(true);
        assert_eq!(
            verify_file(&path, 4, "bogus", &stop).unwrap_err(),
            super::super::CANCELLED
        );
        assert_eq!(
            verify_file(&path, 4, "bogus", &AtomicBool::new(false)).unwrap_err(),
            INVALID
        );
    }
}
