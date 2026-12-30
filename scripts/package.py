#!/usr/bin/env python3
"""Package only explicit public files; validate ELF architecture and ZIP limits."""
import argparse,json,stat,struct,zipfile
from pathlib import Path
p=argparse.ArgumentParser();p.add_argument('arch',choices=('arm64','armv7','android-arm64'));p.add_argument('binary',type=Path);p.add_argument('output',type=Path);a=p.parse_args()
root=Path(__file__).resolve().parents[1]
binary=a.binary.read_bytes();assert binary[:4]==b'\x7fELF' and binary[5]==1
assert (binary[4],struct.unpack_from('<H',binary,18)[0])==((2,183) if a.arch in ('arm64','android-arm64') else (1,40))
if a.arch=='armv7':assert struct.unpack_from('<I',binary,36)[0]&0x400,'expected hard-float ELF ABI'
manifest=json.loads((root/'plugin.json').read_text());assert manifest['kind']=='rust' and manifest['main']=='smb-library';manifest['arch']=a.arch
files={'smb-library':(binary,0o755),'plugin.json':((json.dumps(manifest,ensure_ascii=False,indent=2)+'\n').encode(),0o644)}
for name in ['README.md','LICENSE','THIRD_PARTY_NOTICES.txt','SOURCE-PROVENANCE.md','MPL-SOURCE-AVAILABILITY.md','DEPENDENCIES.json']:
 p=root/name;assert p.is_file() and not p.is_symlink();files[name]=(p.read_bytes(),0o644)
for p in sorted((root/'third-party-licenses').rglob('*')):
 assert not p.is_symlink()
 if p.is_file():files[p.relative_to(root).as_posix()]=(p.read_bytes(),0o644)
assert sum(len(data) for data,_ in files.values())<=48*1024*1024
with zipfile.ZipFile(a.output,'w',compression=zipfile.ZIP_DEFLATED,compresslevel=9) as z:
 for name,(data,mode) in sorted(files.items()):
  info=zipfile.ZipInfo(name,date_time=(1980,1,1,0,0,0));info.create_system=3;info.external_attr=(stat.S_IFREG|mode)<<16;info.compress_type=zipfile.ZIP_DEFLATED;z.writestr(info,data,compress_type=zipfile.ZIP_DEFLATED,compresslevel=9)
assert a.output.stat().st_size<=24*1024*1024
