#!/usr/bin/env python3
"""Collect resolved crate authorship/license files from Cargo's local verified cache."""
import json, pathlib, re, shutil, subprocess
P=pathlib.Path(__file__).resolve().parents[1]
OUT=P/'THIRD-PARTY'
OUT.mkdir(exist_ok=True)
notices=['Rust dependencies resolved in Cargo.lock', 'Licenses and upstream authorship of third-party packages are separate from the Okno source.', '']
data={}
for triple in ('x86_64-unknown-linux-gnu','x86_64-pc-windows-gnu'):
    metadata=json.loads(subprocess.check_output(['cargo','metadata','--locked','--offline','--format-version','1','--filter-platform',triple],cwd=P))
    keep={x['id'] for x in metadata['resolve']['nodes']}
    data.update({p['id']:p for p in metadata['packages'] if p['id'] in keep and p.get('source')})
for p in sorted(data.values(),key=lambda x:(x['name'],x['version'])):
    base=pathlib.Path(p['manifest_path']).parent
    dst=OUT/f"{p['name']}-{p['version']}"
    files=set(x for x in base.iterdir() if x.is_file() and re.match(r'^(license|licence|copying|notice|copyright|unlicense)([_.-]|$)',x.name,re.I))
    if p.get('license_file'):
        f=(base/p['license_file']).resolve()
        if f.is_file() and f.is_relative_to(base.resolve()):files.add(f)
    if files:
        dst.mkdir(exist_ok=True)
        for f in files:
            shutil.copyfile(f,dst/f.name)
    notices += [f"{p['name']} {p['version']}",f"  {p.get('license') or 'See upstream license file'} | {p.get('repository') or p.get('homepage') or 'https://crates.io/crates/'+p['name']}",
                f"  Text files: {', '.join(sorted(x.name for x in files))}" if files else "  License specified by upstream Cargo metadata.",'']
(P/'THIRD-PARTY-NOTICES.txt').write_text('\n'.join(notices),encoding='utf-8')
print(f"{len(data)} crate records")
