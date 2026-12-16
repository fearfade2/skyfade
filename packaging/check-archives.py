#!/usr/bin/env python3
"""Verify product archive shape, executable signatures and SHA256 receipt."""
from pathlib import Path, PurePosixPath
import hashlib, sys, tarfile, zipfile

root = Path(sys.argv[1]) if len(sys.argv)>1 else Path("dist")
version = sys.argv[2] if len(sys.argv)>2 else "0.1.0"
base = f"skyfade-{version}"
linux = f"{base}-linux-x86_64.tar.gz"
windows = f"{base}-windows-x86_64.zip"
source = f"{base}-source.tar.gz"
known = {linux, windows, source}
receipts = {}
for row in (root/f"{base}-SHA256.txt").read_text().splitlines():
    digest, filename = row.split(maxsplit=1)
    if filename in known:
        if filename in receipts: raise SystemExit(f"Duplicate receipt: {filename}")
        with (root/filename).open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != digest: raise SystemExit(f"Invalid digest: {filename}")
        receipts[filename] = digest
assert set(receipts)==known, f"incomplete release: {known-set(receipts)}"

def entry(part: str, expected_root: str) -> str:
    q=PurePosixPath(part)
    assert q.parts and q.parts[0]==expected_root and ".." not in q.parts and "\\" not in part
    return "/".join(q.parts[1:])

def check_tar(filename: str, folder: str, required: set[str], executable: str | None = None):
    with tarfile.open(root/filename,"r:gz") as t:
        items={}
        for m in t.getmembers():
            path=entry(m.name,folder)
            assert m.isfile() or m.isdir(),m.name
            if m.isfile():
                assert path not in items,path
                items[path]=m
        # Release QA logs and built distributions must never leak into sources.
        assert not any(p.startswith(("local/","target/","dist/")) or p.endswith((".log",".pyc")) for p in items)
        assert required.issubset(items),required-items.keys()
        if executable:
            m=items[executable]
            assert m.mode & 0o100
            assert t.extractfile(m).read(4)==b"\x7fELF"
        print(filename,len(items),"files",receipts[filename])

check_tar(linux,base+"-linux",{"skyfade","okno-fixture","README.md","docs/TESTING.md"},"skyfade")
check_tar(source,base+"-source",{"Cargo.toml","Cargo.lock","build.rs","src/main.rs","src/theme.rs","src/chat.rs","docs/TESTING.md"})

with zipfile.ZipFile(root/windows) as z:
    assert z.testzip() is None
    names={}
    for m in z.infolist():
        p=entry(m.filename,base+"-windows")
        assert p not in names,p
        assert not m.is_dir(), p
        names[p]=m.filename
    for p in ["skyfade.exe","okno-fixture.exe"]:
        with z.open(names[p]) as f: assert f.read(2)==b"MZ"
    assert {"README.md","docs/WINDOWS.md"} <= names.keys()
    print(windows,len(names),"files",receipts[windows])
