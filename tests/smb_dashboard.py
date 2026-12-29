#!/usr/bin/env python3
"""Real API2 snapshots, old/fixed ARM64 providers on a synthetic loopback share."""
import asyncio
import json
from pathlib import Path
import sys
import tempfile

from smb_covers import launch, stop, scan


async def playing_snapshot(peer, track):
    await peer.music("play_id",id=track["ID"])
    for _ in range(100):
        state=await peer.music("state")
        if state["playing"]: break
        await asyncio.sleep(.05)
    assert state["playing"] and state["cur"]["Title"]=="Tagged Tone",state
    assert state["cur"]["Art"].startswith("data:image/jpeg;base64,")
    assert "track" not in state,"Remote state contract must remain cur-only"
    snap=await peer.music("snapshot")
    assert snap["playing"] and snap["cur"]["ID"]==track["ID"] and snap["cur"]["Art"]
    return snap


async def main():
    old,new,server,output=sys.argv[1:5]
    assert server.startswith("127.0.0.1:")
    settings={"smb_uri":f"smb://{server}/Music","username":"lab","password":"lab-test-only"}
    with tempfile.TemporaryDirectory() as work:
        p,peer,job=await launch(old,work,settings)
        try:
            assert "обложек 1" in await scan(peer)
            baseline_cache=(Path(work)/"library.json").read_bytes()
            track=(await peer.music("search",query="Tagged Tone"))["items"][0]
            before=await playing_snapshot(peer,track)
            assert "track" not in before,"0.1.2 signature must reproduce missing field"
            await peer.music("stop")
        finally:await stop(p,peer,job)
        p,peer,job=await launch(new,work,settings)
        try:
            assert (Path(work)/"library.json").read_bytes()==baseline_cache
            track=(await peer.music("search",query="Tagged Tone"))["items"][0]
            assert track["Thumb"],"0.1.2 thumbnail must survive update with no rescan"
            # Verify core Remote state and panel snapshot separately, including pause.
            after=await playing_snapshot(peer,track)
            assert after["track"]==after["cur"] and after["cur"]["ID"]==before["cur"]["ID"]
            await peer.music("pause")
            paused=await peer.music("snapshot")
            assert paused["paused"] and not paused["playing"] and paused["track"]==paused["cur"]
            await peer.music("resume")
            for _ in range(100):
                resumed=await peer.music("snapshot")
                if resumed["playing"]:break
                await asyncio.sleep(.05)
            assert resumed["playing"] and resumed["track"]==resumed["cur"]
            await peer.music("stop")
            assert (await peer.music("snapshot"))["track"]==(await peer.music("snapshot"))["cur"]
            assert (Path(work)/"library.json").read_bytes()==baseline_cache
            Path(output).write_text(json.dumps({"before":before,"after":after,"paused":paused},ensure_ascii=False))
            print("PASS old 0.1.2 cur-only actual snapshot, new 0.1.3 track=cur, pause/resume, old cache byte-identical/no scan",flush=True)
        finally:await stop(p,peer,job)


if __name__=="__main__":
    asyncio.run(main())
