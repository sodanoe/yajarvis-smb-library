#!/usr/bin/env python3
"""Actual 0.1.5/0.1.6 API2 folder hierarchy from a wholly synthetic cache."""
import asyncio
import json
from pathlib import Path
import tempfile
import sys
from smb_covers import launch,stop
from smb_grouping import digest,track,jpeg


def fixture():
    tracks=[]
    def add(folder,num,title=None):
        t=track(folder,"Raw tagged artist","Raw album artist","Raw tagged album",num,title)
        t["path"]="Collection/"+t["path"]
        t["id"]=digest(t["path"])
        tracks.append(t)
        return t
    root_track=add("",1,"Root file")
    root_track["path"]="Collection/root 01.flac";root_track["folder"]="";root_track["id"]=digest(root_track["path"])
    add("Anri/Album A",1,"Direct album track")
    add("Anri/Album A/CD 2",1)
    add("Anri/Album A/CD 10",1)
    add("Anri/Album B",1)
    add("Other/Same/Album A",1)
    for n in range(1,58):
        add(f"Folder {n}",1)
    for n in range(1,62):
        add("Large Album",n)
    cover={"path":"Collection/Anri/Album A/cover.jpg","len":3000,"written":100,"art":jpeg(192),"thumb":jpeg(64)}
    return {"config_key":digest("127.0.0.1:9\0Music\0Collection\0lab"),"tracks":tracks,"skipped":0,
            "truncated":False,"covers":{"Anri/Album A":cover}}


async def main():
    old,new,output=sys.argv[1:4]
    settings={"smb_uri":"smb://127.0.0.1:9/Music/Collection","username":"lab","password":"synthetic-only","grouping_mode":"По папкам"}
    data=fixture()
    with tempfile.TemporaryDirectory() as work:
        cache=Path(work)/"library.json"
        cache.write_text(json.dumps(data,ensure_ascii=False));cache.chmod(0o600)
        original=cache.read_bytes()
        p,peer,job=await launch(old,work,settings)
        try:
            before=await peer.music("library")
            assert "folder_tree" not in before
        finally:await stop(p,peer,job)
        p,peer,job=await launch(new,work,settings)
        try:
            after=await peer.music("library")
            for k in ("albums","artists","playlists"):assert before[k]==after[k]
            capability=after["folder_tree"]
            assert capability["version"]==1 and capability["root"]["Count"]==len(data["tracks"])
            pages={}
            async def page(id,offset=0):
                value=await peer.music("playlist_items",id=id,offset=offset,limit=50)
                assert value["folder"]["ID"]==id and value["offset"]==offset
                assert len(value["folders"])+len(value["tracks"])<=50
                assert value["items"]==value["tracks"]
                assert all(x["ID"].startswith("d-") for x in value["folders"])
                assert all(x["ID"]==f"c:{id}:{x['RawID']}" and len(x["RawID"])==64 for x in value["tracks"])
                assert len(json.dumps(value).encode())<4*1024*1024
                pages[f"{id}:{offset}"]=value
                return value
            root=capability["root"]["ID"]
            first=await page(root)
            assert first["next_offset"]==50 and len(first["folders"])==50 and not first["tracks"]
            rest=await page(root,50)
            assert rest["next_offset"] is None
            folders=first["folders"]+rest["folders"]
            assert len({f["ID"] for f in folders})==len(folders)==60
            assert rest["tracks"][0]["FileName"]=="root 01.flac"
            assert folders[0]["Title"]=="Anri" and folders[1]["Title"]=="Folder 1" and folders[2]["Title"]=="Folder 2"
            anri=next(f for f in folders if f["Title"]=="Anri")
            assert anri["Count"]==4 and anri["Thumb"].startswith("data:image/jpeg;base64,")
            a=await page(anri["ID"])
            assert [x["Title"] for x in a["folders"]]==["Album A","Album B"]
            album=a["folders"][0]
            assert album["Count"]==3 and album["Thumb"]
            details=await page(album["ID"])
            assert [c["Title"] for c in details["breadcrumbs"]]==["Папки","Anri","Album A"]
            assert [f["Title"] for f in details["folders"]]==["CD 2","CD 10"]
            assert details["direct_count"]==1 and details["tracks"][0]["Title"]=="Direct album track"
            assert details["tracks"][0]["FileName"]=="01.flac"
            assert details["tracks"][0]["Author"]=="Raw tagged artist"
            for cd in details["folders"]:
                part=await page(cd["ID"])
                assert len(part["tracks"])==1 and not part["folders"] and part["next_offset"] is None
                assert part["breadcrumbs"][-2]["ID"]==album["ID"]
            # Album B and other paths remain distinct even if visible names coincide.
            await page(a["folders"][1]["ID"])
            other=await page(next(x["ID"] for x in folders if x["Title"]=="Other"))
            same=await page(other["folders"][0]["ID"])
            assert same["folders"][0]["Title"]=="Album A" and same["folders"][0]["ID"]!=album["ID"]
            await page(same["folders"][0]["ID"])
            large=next(x for x in folders if x["Title"]=="Large Album")
            l1=await page(large["ID"]);l2=await page(large["ID"],50)
            assert len(l1["tracks"])==50 and len(l2["tracks"])==11 and l2["next_offset"] is None
            joined=l1["tracks"]+l2["tracks"]
            assert len({t["ID"] for t in joined})==61
            assert [t["FileName"] for t in joined]==[f"{i:02}.flac" for i in range(1,62)]
            try:await peer.music("playlist_items",id="d-"+("0"*64))
            except RuntimeError as err:assert "Папка не найдена" in str(err)
            else:raise AssertionError("unknown folder accepted")
            assert len((await peer.music("search",query="Anri"))["items"])==4
            assert cache.read_bytes()==original
            print("PASS real RPC tree hierarchy/pagination/root/direct files/CD/cover, no duplicates, old groups/search/cache preserved",flush=True)
            Path(output).write_text(json.dumps({"before":before,"after":after,"pages":pages},ensure_ascii=False))
        finally:await stop(p,peer,job)


if __name__=="__main__":
    asyncio.run(main())
