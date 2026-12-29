#!/usr/bin/env python3
"""Exercise 0.1.1 -> 0.1.2 cache compatibility and covers using local Samba."""
import asyncio
import base64
import io
import json
import os
from pathlib import Path
import sys
import tempfile

from PIL import Image
from smb_rpc import Peer


def color(uri, expected, max_dimension):
    assert uri.startswith("data:image/jpeg;base64,")
    data = base64.b64decode(uri.split(",", 1)[1], validate=True)
    with Image.open(io.BytesIO(data)) as im:
        assert im.format == "JPEG" and max(im.size) <= max_dimension
        pixel = im.convert("RGB").getpixel((im.width // 2, im.height // 2))
    assert all(abs(a - b) < 16 for a, b in zip(pixel, expected)), (pixel, expected)


async def launch(binary, work, settings):
    p = await asyncio.create_subprocess_exec(os.path.abspath(binary), cwd=work, stdin=asyncio.subprocess.PIPE,
                                               stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE)
    peer = Peer(p)
    job = asyncio.create_task(peer.read())
    assert (await peer.call("init", {"api": 2, "settings": settings, "info": {}}))["api"] == 2
    return p, peer, job


async def stop(p, peer, job):
    try:
        if p.returncode is None:
            await peer.call("shutdown")
            p.stdin.close()
        await asyncio.wait_for(p.wait(), 8)
    finally:
        if p.returncode is None:
            p.kill()
            await p.wait()
        job.cancel()
        err = await p.stderr.read()
        if err:
            print("plugin stderr:", err.decode(errors="replace")[:2000])


async def scan(peer):
    assert "запущено" in await peer.action("scan")
    for _ in range(250):
        status = await peer.action("status")
        if not status.startswith(("Сканирую", "Ищу файлы", "Теги:")):
            assert status.startswith("Готово:"), status
            print(status, flush=True)
            return status
        await asyncio.sleep(.2)
    raise AssertionError("scan did not finish")


async def main():
    old, new, server, fixture_dir, output = sys.argv[1:6]
    assert server.startswith("127.0.0.1:"), "Only disposable loopback Samba allowed"
    fixture = Path(fixture_dir).resolve()
    assert (fixture / ".synthetic-cover-fixture").is_file()
    settings = {"server": server, "share": "Music", "root": "", "username": "lab", "password": "lab-test-only"}
    with tempfile.TemporaryDirectory() as work:
        cache_path = Path(work) / "library.json"
        p, peer, job = await launch(old, work, settings)
        try:
            await scan(peer)
            baseline = json.loads(cache_path.read_text())
            assert len(baseline["tracks"]) == 4 and "covers" not in baseline
        finally:
            await stop(p, peer, job)

        p, peer, job = await launch(new, work, {**settings,"smb_uri":""})
        try:
            before = (await peer.music("search", query=""))["items"]
            assert len(before) == 4 and all("Art" not in t and "Thumb" not in t for t in before)
            await peer.call("configure",{**settings,"smb_uri":f"smb://{server}/Music/"})
            assert cache_path.exists() and (await peer.music("search",query=""))["items"]==before
            print("PASS blank migrated URI and equivalent full URI keep old cache intact",flush=True)
            status = await scan(peer)
            assert "из кеша 4" in status and "обложек 3" in status
            current = json.loads(cache_path.read_text())
            assert current["tracks"] == baseline["tracks"], "old audio metadata was changed"
            assert len(current["covers"]) == 3 and cache_path.stat().st_mode & 0o077 == 0
            assert "lab-test-only" not in cache_path.read_text()
            tracks = (await peer.music("search", query=""))["items"]
            tagged = next(t for t in tracks if t["Title"] == "Tagged Tone")
            color(tagged["Thumb"], (210,20,20),64)
            color(next(t for t in tracks if t["Title"] == "Folder Tone")["Thumb"], (20,180,30),64)
            color(next(t for t in tracks if t["Title"] == "Тест")["Thumb"], (220,180,20),64)
            library = await peer.music("library")
            album = next(a for a in library["albums"] if a["Title"]=="Moss Songs")
            color(album["Thumb"], (210,20,20),64)
            tracks_from_album=(await peer.music("playlist_items",id=album["ID"]))["items"]
            color(tracks_from_album[0]["Thumb"], (210,20,20),64)
            await peer.music("play_id",id=tagged["ID"])
            for _ in range(100):
                state=await peer.music("state")
                if state["playing"]: break
                await asyncio.sleep(.1)
            assert state["playing"], state
            color(state["cur"]["Art"], (210,20,20),192)
            snap=await peer.music("snapshot")
            color(snap["cur"]["Art"], (210,20,20),192)
            assert any(event=="music.play" and params["track"].get("Art") for event,params in peer.events)
            Path(output).write_text(json.dumps({"album":album,"track":tagged,"current":snap["cur"]},ensure_ascii=False))
            await peer.music("stop")
            print("PASS real SDK search, library album/folder, playlist items, playing state/snapshot/host event",flush=True)
            # Unchanged image fingerprint reuses exact encoded cache.
            await scan(peer)
            unchanged=json.loads(cache_path.read_text())
            assert unchanged["covers"] == current["covers"] and unchanged["tracks"]==baseline["tracks"]
            # The first choice is removed, then the second changes, then no
            # good artwork is left. The old cache must never retain stale art.
            parent=fixture/"Music/Forest Band/Moss Songs"
            (parent/"cover.JPG").unlink()
            await scan(peer)
            found=(await peer.music("search",query="Tagged Tone"))["items"][0]
            color(found["Thumb"],(20,20,210),64)
            alternate=parent/"folder.jpg"
            stamp=alternate.stat().st_mtime+2
            Image.new("RGB",(500,500),(160,20,160)).save(alternate,"JPEG")
            os.utime(alternate,(stamp,stamp))
            await scan(peer)
            found=(await peer.music("search",query="Tagged Tone"))["items"][0]
            color(found["Thumb"],(160,20,160),64)
            alternate.unlink()
            await scan(peer)
            found=(await peer.music("search",query="Tagged Tone"))["items"][0]
            assert "Thumb" not in found
            assert json.loads(cache_path.read_text())["tracks"]==baseline["tracks"]
            print("PASS priority, case-insensitive JPEG, corrupt local fallback to CD parent, changed/deleted cover, old tracks exact",flush=True)
        finally:
            await stop(p, peer, job)

        p, peer, job = await launch(new, work, {"smb_uri":f"smb://{server}/Music","username":"lab","password":"lab-test-only"})
        try:
            found=(await peer.music("search",query="Folder Tone"))["items"][0]
            color(found["Thumb"],(20,180,30),64)
            print("PASS persisted thumbnail after restart",flush=True)
            await peer.call("configure",{**settings,"smb_uri":f"smb://{server}/Music/Forest%20Band"})
            assert "SMB2/3" in await peer.action("test")
            await scan(peer)
            subtree=(await peer.music("search",query=""))["items"]
            assert len(subtree)==1 and subtree[0]["Title"]=="Tagged Tone",subtree
            await peer.call("configure",{**settings,"smb_uri":f"smb://{server}/Music/%2e%2e"})
            try:await peer.action("test")
            except RuntimeError as err:assert "Некорректный SMB-путь" in str(err)
            else:raise AssertionError("invalid URI accepted")
            assert not (await peer.music("search",query=""))["items"]
            print("PASS actual encoded subtree and invalid URI fail-closed without legacy fallback",flush=True)
            await peer.call("configure",{**settings,"password":"incorrect"})
            assert not (await peer.music("search",query=""))["items"] and not cache_path.exists()
            print("PASS cover cache cleared on settings change",flush=True)
        finally:
            await stop(p, peer, job)


if __name__=="__main__":
    asyncio.run(main())
