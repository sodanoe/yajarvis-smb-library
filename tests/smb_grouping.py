#!/usr/bin/env python3
"""Real API2 0.1.3 → 0.1.4 snapshots using a wholly synthetic existing cache.

No SMB source, personal NAS, credentials or audio is accessed. Endpoint
127.0.0.1:9 is deliberately unreachable; these read-only library actions
must not open it. The fixture emulates the existing 8-release tag evidence.
"""
import asyncio
import base64
import hashlib
import io
import json
from pathlib import Path
import sys
import tempfile
import time

from PIL import Image
from smb_covers import launch, stop


def digest(s):
    return hashlib.sha256(s.encode()).hexdigest()


def track(folder, artist, aa, album, number, title=None):
    path=f"{folder}/{number:02}.flac"
    return {"id":digest(path),"path":path,"folder":folder,"title":title or f"{album} track {number}",
            "artist":artist,"album":album,"album_artist":aa,"genre":"","year":2026,"track":number,
            "disc":2 if folder.endswith("CD 2") else 1,"len":100,"written":100,"duration":2.0,"tagged":True}


def jpeg(size):
    buf=io.BytesIO()
    Image.new("RGB",(size,size),(60,110,210)).save(buf,"JPEG",quality=65)
    return "data:image/jpeg;base64,"+base64.b64encode(buf.getvalue()).decode()


def fixture():
    tracks=[]
    for album,(tag,count) in enumerate([("Anri",11),("ANRI",10)]+[("杏里",10)]*5+[("杏里",11)]):
        for i in range(1,count+1):
            folder=f"Anri/Release {album+1}"
            if album==7 and i>5:folder+="/CD 2"
            tracks.append(track(folder,tag,tag,f"Release {album+1}",i))
    tracks += [
        track("Root A/Same/Best","Same","Same","Best",1),
        track("Root B/Same/Best","SAME","SAME","Best",1),
        track("Various Artists/Compilation","Singer A","Various Artists","Compilation",1),
        track("Various Artists/Compilation","Singer B","Various Artists","Compilation",2),
        track("Case/Release","CASE","CASE","RELEASE",1),
        track("Case/Release","Case","Case","Release",2),
        track("Flat album","Unknown","Unknown","Flat album",1),
    ]
    # Same structure and path verification as the existing plugin cache.
    cover={"path":"Anri/Release 1/cover.jpg","len":3000,"written":100,"art":jpeg(192),"thumb":jpeg(64)}
    return {"config_key":digest("127.0.0.1:9\0Music\0\0lab"),"tracks":tracks,"skipped":0,
            "truncated":False,"covers":{"Anri/Release 1":cover}}


def matches(rows, needle):
    # This is the exact current panel collection filter contract.
    return [r for r in rows if needle.lower() in r["Title"].lower() or needle.lower() in r["Author"].lower()]


async def main():
    old,new,output=sys.argv[1:4]
    settings={"smb_uri":"smb://127.0.0.1:9/Music","username":"lab","password":"synthetic-only"}
    expected=fixture()
    originals={t["id"]:t for t in expected["tracks"]}
    anri={t["id"] for t in expected["tracks"] if t["folder"].startswith("Anri/")}
    assert len(anri)==82
    with tempfile.TemporaryDirectory() as work:
        cache=Path(work)/"library.json"
        cache.write_text(json.dumps(expected,ensure_ascii=False))
        cache.chmod(0o600)
        original=cache.read_bytes()
        p,peer,job=await launch(old,work,settings)
        try:
            before=await peer.music("library")
            assert len(matches(before["albums"],"anri"))==2
            assert len(matches(before["artists"],"anri"))==2
            assert len(matches(before["albums"],"杏里"))==6
            assert len((await peer.music("search",query="杏里"))["items"])==61
            old_album_ids={r["ID"] for r in before["albums"] if r["Title"].startswith("Release ") and r["Author"] in ("ANRI","Anri","杏里")}
            assert len(old_album_ids)==8
            print("RED actual 0.1.3: Latin filter 2 albums/2 artists, Japanese filter 6 albums",flush=True)
        finally:await stop(p,peer,job)
        p,peer,job=await launch(new,work,settings)
        try:
            start=time.monotonic()
            after=await peer.music("library")
            elapsed=time.monotonic()-start
            albums=matches(after["albums"],"anri")
            artists=matches(after["artists"],"anri")
            assert len(albums)==len(matches(after["albums"],"杏里"))==8
            assert len(artists)==len(matches(after["artists"],"杏里"))==1
            artist=artists[0]
            assert artist["Title"]=="Anri" and artist["Author"]=="杏里" and artist["Count"]==82
            assert {a["ID"] for a in albums}==old_album_ids
            all_members=[]
            album_items={}
            for album in albums:
                items=(await peer.music("playlist_items",id=album["ID"]))["items"]
                assert all(t["Album"]==album["Title"] for t in items)
                assert len(items)==album["Count"]
                all_members.extend(t.get("RawID",t["ID"]) for t in items)
                album_items[album["ID"]]=items
            assert len(all_members)==len(set(all_members))==82 and set(all_members)==anri
            items=(await peer.music("playlist_items",id=artist["ID"]))["items"]
            assert len(items)==82 and {t.get("RawID",t["ID"]) for t in items}==anri
            for t in items:
                raw=originals[t.get("RawID",t["ID"])]
                assert t["Title"]==raw["title"] and t["Author"]==raw["artist"] and t["AlbumArtist"]==raw["album_artist"]
            assert next(a for a in albums if a["Title"]=="Release 1")["Thumb"].startswith("data:image/jpeg;base64,")
            assert any(t.get("Thumb","").startswith("data:image/jpeg;base64,") for t in items)
            for q in ["Anri","杏里","ＡＮＲＩ"]:
                assert {t["ID"] for t in (await peer.music("search",query=q))["items"]}==anri
            # Distinct physical roots and compilation membership, case variants.
            assert len([a for a in after["albums"] if a["Title"]=="Best"])==2
            assert len([a for a in after["artists"] if a["Title"].lower()=="same"])==2
            va=next(a for a in after["albums"] if a["Title"]=="Compilation")
            assert va["Author"]=="Various Artists" and va["Count"]==2
            c=next(a for a in after["artists"] if a["Title"]=="Case")
            assert c["Count"]==2
            snap=await peer.music("snapshot")
            assert snap["track"]==snap["cur"]==None
            assert cache.read_bytes()==original
            print(f"GREEN actual 0.1.4: both filters 8 albums/1 artist, all 82 exact IDs and original tags, old album IDs retained, cover/URI/widget unchanged; library {elapsed:.3f}s in QEMU",flush=True)
            Path(output).write_text(json.dumps({"before":before,"after":after,"artist_items":items,"album_items":album_items},ensure_ascii=False))
        finally:await stop(p,peer,job)


if __name__=="__main__":
    asyncio.run(main())
