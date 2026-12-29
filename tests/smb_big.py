#!/usr/bin/env python3
"""Real SMB 7,601-file fixture with 5,000 old-format cached tracks."""
import asyncio, json, os, sys, tempfile, pathlib, hashlib, time
from smb_rpc import Peer
def hash_(s):return hashlib.sha256(s.encode()).hexdigest()
async def main():
 bin,server,fixture=sys.argv[1:4]; fixture=pathlib.Path(fixture)
 with tempfile.TemporaryDirectory() as work:
  old=[]
  for f in sorted(fixture.glob('*.wav'))[:5000]:
   path='Artist/Album/'+f.name; st=f.stat()
   old.append(dict(id=hash_(path),path=path,folder='Artist/Album',title=f.stem,artist='Artist',album='Album',album_artist='Artist',genre='',year=0,track=0,disc=0,len=st.st_size,written=int(st.st_mtime),duration=0.,tagged=False))
  assert len(old)==5000
  cache=pathlib.Path(work,'library.json');cache.write_text(json.dumps(dict(config_key=hash_('\0'.join([server,'Big','','lab'])),tracks=old,skipped=0,truncated=True)))
  p=await asyncio.create_subprocess_exec(os.path.abspath(bin),cwd=work,stdin=asyncio.subprocess.PIPE,stdout=asyncio.subprocess.PIPE,stderr=asyncio.subprocess.PIPE)
  peer=Peer(p);job=asyncio.create_task(peer.read())
  try:
   await peer.call('init',{'api':2,'settings':{'server':server,'share':'Big','root':'','username':'lab','password':'lab-test-only'},'info':{}})
   print('init cache:',await peer.action('status'),flush=True)
   await peer.action('scan')
   live=False;start=time.monotonic()
   for _ in range(600):
    s=await peer.action('status')
    if s.startswith(('Ищу файлы','Теги:')):
     if '7601' in s:live=True
     if _%5==0:print(s,flush=True)
    else:break
    await asyncio.sleep(.2)
   print('FINAL',s,'elapsed',round(time.monotonic()-start,1),flush=True)
   assert 'треков 7601' in s and 'из кеша 5000' in s and 'ошибок 0' in s,s
   assert live, 'no live progress at full discovered count'
   idx=json.loads(cache.read_text())
   assert len(idx['tracks'])==7601 and idx['truncated'] is False
   print('7,601 indexed, 5,000 reused, exactly 2,601 newly read, progress and cache PASS',flush=True)
   await peer.call('shutdown')
  finally:
   try:await asyncio.wait_for(p.wait(),4)
   except asyncio.TimeoutError:p.kill();await p.wait()
   job.cancel()
asyncio.run(main())
