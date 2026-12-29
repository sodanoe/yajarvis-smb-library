#!/usr/bin/env python3
"""Native library play_id action and actual synthetic SMB playback."""
import asyncio
import json
from pathlib import Path
import tempfile
import sys
from smb_covers import launch,stop,scan

async def until(peer,predicate,timeout=18):
    for _ in range(int(timeout/.08)):
        s=await peer.music("snapshot")
        if predicate(s):return s
        await asyncio.sleep(.08)
    raise AssertionError(f"timeout: {s['status']} {s['pos']}")

def plays(peer):
    return [p["track"]["ID"] for m,p in peer.events if m=="music.play"]

async def main():
    binary,server=sys.argv[1:3]
    assert server.startswith("127.0.0.1:")
    settings={"smb_uri":f"smb://{server}/Music","username":"lab","password":"lab-test-only","grouping_mode":"По папкам"}
    with tempfile.TemporaryDirectory() as work:
        p,peer,job=await launch(binary,work,settings)
        try:
            await scan(peer)
            cache=Path(work)/"library.json"
            original=cache.read_bytes()
            library=await peer.music("library")
            album=next(a for a in library["albums"] if a["Title"]=="Untitled")
            rows=(await peer.music("playlist_items",id=album["ID"]))["items"]
            raw=(await peer.music("search",query=""))["items"]
            ids=[next(x["ID"] for x in raw if x["Title"]==r["Title"]) for r in rows]
            assert len(ids)==2
            if len(sys.argv)>3:
                Path(sys.argv[3]).write_text(json.dumps({"library":library,"album":album,"rows":rows,"raw":raw},ensure_ascii=False))
            # Exact native PluginLibrary playFrom -> core play_id.
            await peer.music("play_id",id=rows[0]["ID"],title=rows[0]["Title"],author=rows[0]["Author"])
            s=await until(peer,lambda s:s["playing"])
            assert s["track"]["ID"]==ids[0]
            print("native row queue:",[x["ID"] for x in s["next"]],flush=True)
            assert [x["ID"] for x in s["next"]]==ids[1:],"individual album row lost its queue"
            await until(peer,lambda s:not s["active"])
            assert plays(peer)==ids and (await peer.music("state"))["status"]=="Воспроизведение завершено"
            print("PASS natural EOF advances exactly once, last track stops",flush=True)
            # Selecting last, and raw search ID, each stays single-track.
            for action in (rows[1]["ID"],ids[0]):
                peer.events.clear()
                await peer.music("play_id",id=action)
                await until(peer,lambda s:not s["active"])
                assert plays(peer)==[ids[1] if action==rows[1]["ID"] else ids[0]]
            print("PASS last row and raw search selection stop without unrelated tracks",flush=True)
            # Explicit album play is also unchanged.
            peer.events.clear()
            await peer.music("play_playlist",id=album["ID"],index=0)
            await until(peer,lambda s:not s["active"])
            assert plays(peer)==ids
            # Enqueue a contextual row means a single track, not its entire group.
            peer.events.clear()
            await peer.music("play_id",id=ids[1])
            await until(peer,lambda s:s["playing"])
            await peer.music("enqueue",id=rows[0]["ID"])
            assert [x["ID"] for x in (await peer.music("snapshot"))["next"]]==[ids[0]]
            await peer.music("stop")
            n=len(peer.pcm); count=len(plays(peer))
            await asyncio.sleep(.5)
            assert len(peer.pcm)==n and len(plays(peer))==count and not (await peer.music("state"))["active"]
            print("PASS explicit album/queue-one/manual stop without late advance",flush=True)
            # Pause/resume and seek cancel old generation; then natural next.
            peer.events.clear()
            await peer.music("play_id",id=rows[0]["ID"])
            await until(peer,lambda s:s["playing"])
            await peer.music("pause")
            n=len(peer.pcm); count=len(plays(peer))
            await asyncio.sleep(.4)
            assert len(peer.pcm)==n and len(plays(peer))==count
            assert (await peer.music("state"))["paused"]
            await peer.music("resume")
            await until(peer,lambda s:s["playing"])
            await peer.music("seek",delta=.1,abs=True)
            await until(peer,lambda s:not s["active"])
            assert plays(peer)[-1]==ids[1] and plays(peer).count(ids[1])==1
            print("PASS pause/resume/seek natural next exactly once",flush=True)
            # Switching to raw single track supersedes previous queue.
            peer.events.clear()
            await peer.music("play_id",id=rows[0]["ID"])
            await until(peer,lambda s:s["playing"])
            await peer.music("play_id",id=ids[1])
            await until(peer,lambda s:not s["active"])
            assert plays(peer)==ids
            # Repeat one/all use the same natural EOF path and retain raw identity.
            for mode,wanted in (("one",[ids[0],ids[0]]),("all",[ids[1],ids[0]])):
                peer.events.clear()
                await peer.music("repeat",mode=mode)
                await peer.music("play_id",id=rows[0 if mode=="one" else 1]["ID"])
                await until(peer,lambda s:len(plays(peer))>=2)
                assert plays(peer)[:2]==wanted
                await peer.music("stop")
            await peer.music("repeat",mode="off")
            # Cross-group contextual action must not select a foreign track.
            foreign=next(x["ID"] for x in raw if x["ID"] not in ids)
            forged=rows[0]["ID"].rsplit(":",1)[0]+":"+foreign
            try:await peer.music("play_id",id=forged)
            except RuntimeError as err:assert "Трек не найден" in str(err)
            else:raise AssertionError("foreign member accepted")
            assert cache.read_bytes()==original
            print("PASS repeat one/all and foreign membership rejected",flush=True)
            print("PASS play replacement cancels old queue, cache unchanged",flush=True)
        finally:await stop(p,peer,job)

if __name__=="__main__":
    asyncio.run(main())
