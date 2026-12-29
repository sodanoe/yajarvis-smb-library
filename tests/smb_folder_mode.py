#!/usr/bin/env python3
"""Actual 0.1.4 -> 0.1.5 cache migration and reversible view-only switch."""
import asyncio
import json
from pathlib import Path
import tempfile
import sys
from smb_covers import launch,stop
from smb_grouping import fixture,track,matches


async def main():
    old,new,output=sys.argv[1:4]
    settings={"smb_uri":"smb://127.0.0.1:9/Music","username":"lab","password":"synthetic-only"}
    cache=fixture()
    guest=[]
    for n in range(1,41):
        folder=f"Guest Band/Live/CD {1 if n<=20 else 2}"
        tag=f"Guest Band feat. Artist {n}"
        guest.append(track(folder,tag,tag,"Wrong tagged album",n))
    cache["tracks"].extend(guest)
    expected={t["id"]:t for t in guest}
    with tempfile.TemporaryDirectory() as work:
        path=Path(work)/"library.json"
        path.write_text(json.dumps(cache,ensure_ascii=False))
        path.chmod(0o600)
        original=path.read_bytes()
        stamp=path.stat().st_mtime_ns
        p,peer,job=await launch(old,work,settings)
        try:
            before=await peer.music("library")
            assert len(matches(before["artists"],"guest band"))==40
            assert len(matches(before["albums"],"guest band"))==40
            print("RED tag mode: one physical album appears as 40 guest artist/album rows",flush=True)
        finally:await stop(p,peer,job)
        p,peer,job=await launch(new,work,settings)
        try:
            default=await peer.music("library")
            for key in ("albums","artists","playlists"):assert before[key]==default[key]
            await peer.call("configure",{**settings,"grouping_mode":"По папкам"})
            after=await peer.music("library")
            artists=matches(after["artists"],"guest band")
            albums=matches(after["albums"],"guest band")
            assert len(artists)==len(albums)==1
            artist=artists[0];album=albums[0]
            assert artist["Title"]=="Guest Band" and artist["Count"]==40
            assert album["Title"]=="Live" and album["Author"]=="Guest Band" and album["Count"]==40
            items=(await peer.music("playlist_items",id=artist["ID"]))["items"]
            album_items=(await peer.music("playlist_items",id=album["ID"]))["items"]
            assert len(items)==len(album_items)==40 and {t.get("RawID",t["ID"]) for t in items}==set(expected)
            assert [t.get("RawID",t["ID"]) for t in album_items]==[t["id"] for t in guest]
            for t in items:
                raw=expected[t.get("RawID",t["ID"])]
                assert t["Title"]==raw["title"] and t["Author"]==raw["artist"] and t["AlbumArtist"]==raw["album_artist"]
            assert len((await peer.music("search",query="feat."))["items"])==40
            assert next(a for a in after["albums"] if a["Title"]=="Release 1" and a["Author"]=="Anri")["Thumb"].startswith("data:image/jpeg;base64,")
            assert any(r["Title"]=="Без папки исполнителя" for r in after["artists"])
            assert len([r for r in after["artists"] if r["Title"]=="Same"])==2
            assert path.read_bytes()==original and path.stat().st_mtime_ns==stamp
            assert "группировка по папкам" in await peer.action("status")
            # A stale UI ID still resolves the same original selection.
            old_group=matches(before["artists"],"guest band")[0]
            assert len((await peer.music("playlist_items",id=old_group["ID"]))["items"])==1
            await peer.call("configure",{**settings,"grouping_mode":"По тегам (с алиасами)"})
            restored=await peer.music("library")
            for key in ("albums","artists","playlists"):assert before[key]==restored[key]
            assert path.read_bytes()==original and path.stat().st_mtime_ns==stamp
            print("GREEN folder mode: one artist/album, all 40 tracks exact/raw; cover/search/path preserved, switch reversible, index bytes/mtime unchanged",flush=True)
            Path(output).write_text(json.dumps({"before":before,"after":after,"artist_items":items,"album_items":{album["ID"]:album_items}},ensure_ascii=False))
        finally:await stop(p,peer,job)
        p,peer,job=await launch(new,work,{**settings,"grouping_mode":"По папкам"})
        try:
            assert len(matches((await peer.music("library"))["artists"],"guest band"))==1
            assert path.read_bytes()==original
            print("PASS folder mode persisted via actual settings on restart, no rescan",flush=True)
        finally:await stop(p,peer,job)


if __name__=="__main__":
    asyncio.run(main())
