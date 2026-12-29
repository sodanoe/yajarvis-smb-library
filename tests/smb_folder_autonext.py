#!/usr/bin/env python3
"""Combined 0.1.7: actual disposable Samba + contextual folder row + natural EOF."""
import asyncio
from pathlib import Path
import tempfile
import sys
from smb_covers import launch,stop,scan
from smb_autonext import until,plays

async def main():
    binary,server=sys.argv[1:3]
    assert server.startswith("127.0.0.1:")
    settings={"smb_uri":f"smb://{server}/Music","username":"lab","password":"lab-test-only","grouping_mode":"По папкам"}
    with tempfile.TemporaryDirectory() as work:
        p,peer,job=await launch(binary,work,settings)
        try:
            await scan(peer)
            cache=Path(work)/"library.json";original=cache.read_bytes()
            root=(await peer.music("library"))["folder_tree"]["root"]
            async def page(node):return await peer.music("playlist_items",id=node["ID"],offset=0,limit=50)
            other=next(f for f in (await page(root))["folders"] if f["Title"]=="Other Artist")
            album=next(f for f in (await page(other))["folders"] if f["Title"]=="Untitled")
            rows=(await page(album))["tracks"]
            assert len(rows)==2
            ids=[r["RawID"] for r in rows]
            assert all(r["ID"]==f"c:{album['ID']}:{r['RawID']}" and r["Thumb"] and r["FileName"].endswith(".flac") for r in rows)
            assert not (await peer.music("state"))["active"] and not plays(peer),"navigation must not play"
            # Exact native FolderBrowser play_id. The queue and raw ID must persist.
            await peer.music("play_id",id=rows[0]["ID"],title=rows[0]["Title"],author=rows[0]["Author"])
            first=await until(peer,lambda s:s["playing"])
            assert first["cur"]["ID"]==ids[0] and first["track"]==first["cur"] and first["cur"]["Art"]
            assert [x["ID"] for x in first["next"]]==ids[1:]
            second=await until(peer,lambda s:s["playing"] and s["cur"]["ID"]==ids[1])
            assert second["track"]==second["cur"] and second["cur"]["Title"]==rows[1]["Title"] and second["cur"]["Art"] and second["dur"]>first["dur"]
            await until(peer,lambda s:not s["active"])
            assert plays(peer)==ids and (await peer.music("state"))["status"]=="Воспроизведение завершено"
            print("PASS folder-row click preserves ordered queue; natural EOF, title/art/duration, last stops",flush=True)
            # Last row and raw search selection cannot jump to unrelated tracks.
            for id_,wanted in ((rows[1]["ID"],ids[1]),(ids[0],ids[0])):
                peer.events.clear();await peer.music("play_id",id=id_);await until(peer,lambda s:not s["active"])
                assert plays(peer)==[wanted]
            # Explicit folder play remains same order and enqueuing a row means one track.
            peer.events.clear();await peer.music("play_playlist",id=album["ID"])
            await until(peer,lambda s:not s["active"]);assert plays(peer)==ids
            peer.events.clear();await peer.music("play_id",id=ids[1]);await until(peer,lambda s:s["playing"])
            await peer.music("enqueue",id=rows[0]["ID"])
            assert [x["ID"] for x in (await peer.music("snapshot"))["next"]]==[ids[0]]
            await peer.music("stop");count=len(plays(peer));n=len(peer.pcm);await asyncio.sleep(.5)
            assert count==len(plays(peer)) and n==len(peer.pcm) and not (await peer.music("state"))["active"]
            print("PASS raw search/last row/explicit folder play/one-row enqueue/stop",flush=True)
            # Reject context forged from another folder; do not start playback.
            foreign=next(x["ID"] for x in (await peer.music("search",query=""))["items"] if x["ID"] not in ids)
            try:await peer.music("play_id",id=f"c:{album['ID']}:{foreign}")
            except RuntimeError as err:assert "Трек не найден" in str(err)
            else:raise AssertionError("foreign folder row accepted")
            # Repeat all should wrap exactly to the first direct row.
            peer.events.clear();await peer.music("repeat",mode="all");await peer.music("play_id",id=rows[1]["ID"])
            await until(peer,lambda s:len(plays(peer))>=2);assert plays(peer)[:2]==[ids[1],ids[0]]
            await peer.music("stop");await peer.music("repeat",mode="off")
            assert cache.read_bytes()==original
            print("PASS folder membership validation, repeat all, unchanged index",flush=True)
        finally:await stop(p,peer,job)
if __name__=="__main__":asyncio.run(main())
