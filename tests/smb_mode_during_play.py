#!/usr/bin/env python3
"""Real SMB playback + view mode switch must not cancel the worker."""
import asyncio
from pathlib import Path
import tempfile
import sys
from smb_covers import launch,stop,scan

async def main():
    binary,server=sys.argv[1:3]
    assert server.startswith("127.0.0.1:")
    settings={"smb_uri":f"smb://{server}/Music","username":"lab","password":"lab-test-only"}
    with tempfile.TemporaryDirectory() as work:
        p,peer,job=await launch(binary,work,settings)
        try:
            await scan(peer)
            cache=Path(work)/"library.json"
            original=cache.read_bytes()
            # Longer synthetic FLAC makes the active switch deterministic.
            track=(await peer.music("search",query="Partial Tag"))["items"][0]
            await peer.music("play_id",id=track["ID"])
            for _ in range(100):
                before=await peer.music("snapshot")
                if before["playing"] and before["pos"]>.25:break
                await asyncio.sleep(.05)
            assert before["playing"] and before["track"]==before["cur"]
            pcm_before=len(peer.pcm)
            await peer.call("configure",{**settings,"grouping_mode":"По папкам"})
            after=await peer.music("snapshot")
            assert after["playing"] and after["cur"]["ID"]==before["cur"]["ID"]
            assert after["track"]==after["cur"] and after["cur"]["Title"]=="Partial Tag"
            assert after["pos"]>=before["pos"]
            await asyncio.sleep(.25)
            assert len(peer.pcm)>pcm_before
            assert cache.read_bytes()==original
            await peer.music("stop")
            print("PASS real PCM continues across folder-mode configure; current track/widget unchanged, cache bytes intact",flush=True)
        finally:await stop(p,peer,job)

if __name__=="__main__":
    asyncio.run(main())
