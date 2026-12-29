#!/usr/bin/env python3
"""Real SMB smoke test; the simulated YaJarvis host consumes synthetic PCM only."""
import asyncio, json, struct, tempfile, pathlib, os, sys, base64, time
class Peer:
 def __init__(self,p):
  self.p=p;self.pending={};self.id=1000;self.events=[];self.pcm=bytearray();self.write_lock=asyncio.Lock()
 async def send(self,m):
  b=json.dumps(m,ensure_ascii=False).encode()
  async with self.write_lock:
   self.p.stdin.write(struct.pack("<I",len(b))+b);await self.p.stdin.drain()
 async def read(self):
  try:
   while True:
    n=struct.unpack("<I",await self.p.stdout.readexactly(4))[0]
    assert 0<n<=4*1024*1024
    m=json.loads(await self.p.stdout.readexactly(n))
    if "method" in m:
     if m["method"]=="music.pcm":
      raw=base64.b64decode(m["params"]["pcm"])
      assert len(raw)%4==0 and len(m["params"]["pcm"])<=30720
      self.pcm.extend(raw)
      await self.send({"id":m["id"],"result":{"active":bool(raw),"paced":True,"pcm":""}})
      if raw: await asyncio.sleep(len(raw)/192000)
     else:
      self.events.append((m["method"],m.get("params")))
      await self.send({"id":m["id"],"result":None})
    elif m["id"] in self.pending:
     self.pending.pop(m["id"]).set_result(m)
  except asyncio.IncompleteReadError:
   for f in self.pending.values(): 
    if not f.done():f.set_exception(RuntimeError("plugin exited"))
 async def call(self,method,params=None):
  self.id+=1;i=self.id;f=asyncio.get_running_loop().create_future();self.pending[i]=f
  await self.send({"id":i,"method":method,"params":params})
  m=await asyncio.wait_for(f,20)
  if "error" in m:raise RuntimeError(m["error"])
  return m["result"]
 async def music(self,op,**args):
  r=await self.call("music",{"op":op,"args":args})
  if "error" in r:raise RuntimeError(r["error"])
  return r["value"]
 async def action(self,a):return (await self.call("panel.action",{"action":a}))["message"]
async def main():
 bin,server=sys.argv[1:3]
 with tempfile.TemporaryDirectory() as work:
  p=await asyncio.create_subprocess_exec(os.path.abspath(bin),cwd=work,stdin=asyncio.subprocess.PIPE,stdout=asyncio.subprocess.PIPE,stderr=asyncio.subprocess.PIPE)
  peer=Peer(p);job=asyncio.create_task(peer.read())
  try:
   settings={"server":server,"share":"Music","root":"","username":"lab","password":"lab-test-only"}
   init=await peer.call("init",{"api":2,"settings":settings,"info":{}})
   assert init["api"]==2
   print("RPC init",flush=True)
   print(await peer.action("test"),flush=True)
   print(await peer.action("scan"),flush=True)
   for x in range(80):
    status=await peer.action("status")
    if not status.startswith(("Сканирую","Ищу файлы","Теги:")):break
    await asyncio.sleep(.2)
   print("scan",status,flush=True)
   found=await peer.music("search",query="")
   tracks=found["items"]
   print("tracks",[(t["Title"],t["Author"],t["Album"]) for t in tracks],flush=True)
   assert len(tracks)==4,found
   tag=next(t for t in tracks if t["Title"]=="Tagged Tone")
   assert tag["Author"]=="Forest Band" and tag["Album"]=="Moss Songs"
   assert any(t["Title"]=="Folder Tone" and t["Author"]=="Other Artist" and t["Album"]=="Untitled" for t in tracks)
   assert any(t["Title"]=="Тест" and t["Author"]=="Клён" for t in tracks)
   partial=next(t for t in tracks if t["Title"]=="Partial Tag"); assert partial["Author"]=="Other Artist" and partial["Album"]=="Untitled" and partial["Genre"]=="Test"
   lib=await peer.music("library")
   assert len(lib["playlists"])==3 and len(lib["albums"])==3 and len(lib["artists"])==3
   files=await peer.music("playlist_items",id=lib["playlists"][0]["ID"])
   assert files["items"]
   print("tag and folder fallback, Cyrillic, playlists PASS",flush=True)
   await peer.music("play_id",id=tag["ID"])
   for i in range(120):
    st=await peer.music("state")
    if not st["active"] and not st["playing"]:break
    await asyncio.sleep(.1)
   print("stream bytes",len(peer.pcm),"events",len(peer.events),"state",st,flush=True)
   assert len(peer.pcm)>180000 and any(peer.pcm),len(peer.pcm)
   assert len(peer.pcm)<600000
   assert not st["active"] and st["status"]=="Воспроизведение завершено",st
   # Folder-derived FLAC streaming is a different codec.
   f=next(t for t in tracks if t["Title"]=="Folder Tone")
   before=len(peer.pcm);await peer.music("play_id",id=f["ID"])
   for i in range(100):
    st=await peer.music("state")
    if not st["active"] and not st["playing"]:break
    await asyncio.sleep(.1)
   assert len(peer.pcm)-before>=190000,st
   print("MP3 + FLAC real remote read/decode PASS",flush=True)
   before=len(peer.pcm);await peer.music("play_id",id=partial["ID"])
   for i in range(100):
    st=await peer.music("state")
    if st["playing"] and st["pos"]>0.3:break
    await asyncio.sleep(.05)
   await peer.music("pause")
   paused=await peer.music("state");assert paused["paused"] and not paused["playing"] and paused["pos"]>0
   at_pause=len(peer.pcm)
   await asyncio.sleep(.25);assert len(peer.pcm)==at_pause
   await peer.music("resume")
   await asyncio.sleep(.3)
   assert (await peer.music("state"))["active"]
   await peer.music("seek",delta=2.0,abs=True)
   for i in range(50):
    st=await peer.music("state")
    if st["playing"] and st["pos"]>1.8:break
    await asyncio.sleep(.1)
   assert st["active"] and st["pos"]>1.8,st
   await peer.music("stop")
   stopped=await peer.music("state");assert not stopped["active"] and not stopped["playing"]
   print("pause/resume/seek/stop on remote FLAC PASS",flush=True)
   w=next(t for t in tracks if t["Title"]=="Тест");before=len(peer.pcm)
   await peer.music("play_id",id=w["ID"])
   for i in range(80):
    st=await peer.music("state")
    if not st["active"] and not st["playing"]:break
    await asyncio.sleep(.1)
   assert 185000<len(peer.pcm)-before<200000,st
   print("WAV direct stream PASS",flush=True)
   cache=pathlib.Path(work,"library.json")
   assert cache.exists() and cache.stat().st_mode&0o077==0
   assert "lab-test-only" not in cache.read_text()
   await peer.call("configure",{**settings,"password":"incorrect"})
   try:await peer.action("test")
   except RuntimeError as err:assert "SMB" in str(err) and "incorrect" not in str(err)
   else:raise AssertionError("wrong password accepted")
   assert not (await peer.music("search",query=""))["items"]
   print("credential failure and old cache isolation PASS",flush=True)
   await peer.call("shutdown")
  finally:
   try:await asyncio.wait_for(p.wait(),4)
   except asyncio.TimeoutError:p.kill();await p.wait()
   job.cancel()
   err=await p.stderr.read()
   if err:print("plugin stderr:",err.decode(errors="replace")[:2000])
if __name__ == "__main__": asyncio.run(main())
