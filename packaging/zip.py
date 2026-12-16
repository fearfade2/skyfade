"""Generate reproducible portable ZIP metadata without executing archive content."""
import os, pathlib, stat, sys, zipfile
target=pathlib.Path(sys.argv[1])
root=pathlib.Path(sys.argv[2]).resolve()
with zipfile.ZipFile(target,'w',compression=zipfile.ZIP_DEFLATED,compresslevel=9) as z:
    for p in sorted(root.rglob('*')):
        if p.is_symlink():raise RuntimeError('invalid package link')
        if not p.is_file():continue
        rel=p.relative_to(root.parent).as_posix()
        a=zipfile.ZipInfo(rel,(2026,1,1,0,0,0))
        a.create_system=3
        a.external_attr=(stat.S_IFREG | (0o755 if os.access(p,os.X_OK) else 0o644))<<16
        z.writestr(a,p.read_bytes(),compress_type=zipfile.ZIP_DEFLATED,compresslevel=9)
