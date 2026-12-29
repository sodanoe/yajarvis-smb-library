#!/usr/bin/env python3
"""Actual recursive folder playback of wholly synthetic local SMB media."""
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
            root=(await peer.music("library"))["folder_tree"]["root"]
            async def page(node):
                return await peer.music("playlist_items",id=node["ID"],offset=0,limit=50)
            forest=next(f for f in (await page(root))["folders"] if f["Title"]=="Forest Band")
            album=next(f for f in (await page(forest))["folders"] if f["Title"]=="Moss Songs")
            cd=next(f for f in (await page(album))["folders"] if f["Title"]=="CD 1")
            tagged=(await page(cd))["tracks"][0]
            assert tagged["Title"]=="Tagged Tone" and tagged["Thumb"]
            await peer.music("play_playlist",id=album["ID"])
            for _ in range(100):
                state=await peer.music("snapshot")
                if state["playing"] and state["pos"]>.15:break
                await asyncio.sleep(.05)
            assert state["playing"] and state["track"]==state["cur"]
            assert state["cur"]["ID"]==tagged["RawID"] and state["cur"]["Art"]
            assert len(peer.pcm)>0
            assert cache.read_bytes()==original
            print("PASS actual SMB recursive folder play emits real tagged track, cover and PCM, index unchanged",flush=True)
            await peer.music("stop")
        finally:await stop(p,peer,job)

if __name__=="__main__":
    asyncio.run(main())
