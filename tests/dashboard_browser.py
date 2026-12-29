#!/usr/bin/env python3
"""Render unmodified YaJarvis 0.11.7 HomePlayer component with real provider snapshots.

Vite harness imports the exact HomePlayer.svelte and its state/player.js and
CSS. We simulate only the core /api/music forwarding of provider snapshot,
plus its source metadata; no user account, station, or NAS is reachable.
"""
import functools
from http.server import SimpleHTTPRequestHandler,ThreadingHTTPServer
import json
from pathlib import Path
import sys
import threading
from urllib.parse import urlparse
from playwright.sync_api import expect,sync_playwright

folder=Path(sys.argv[1])
payload=json.loads(Path(sys.argv[2]).read_text())
out=Path(sys.argv[3])
out.mkdir(exist_ok=True,parents=True)
handler=functools.partial(SimpleHTTPRequestHandler,directory=str(folder))
server=ThreadingHTTPServer(("127.0.0.1",0),handler)
threading.Thread(target=server.serve_forever,daemon=True).start()
base=f"http://127.0.0.1:{server.server_port}"
try:
    with sync_playwright() as pw:
        browser=pw.chromium.launch(executable_path="/usr/bin/google-chrome")
        try:
            page=browser.new_page(viewport={"width":900,"height":700})
            errors=[]
            page.on("pageerror",lambda e:errors.append(str(e)))
            state={"key":"before"}
            hits=[]
            def route(r):
                u=urlparse(r.request.url)
                if f"{u.scheme}://{u.netloc}"!=base:
                    r.abort()
                    return
                if u.path=="/api/music":
                    hits.append(state["key"])
                    # Exact core snapshot projection: return provider "value",
                    # plus source/source_name/sources/preferred. Never manufacture
                    # the missing "track" field in the harness.
                    value={**payload[state["key"]],"source":"smb-library",
                           "source_name":"Локальная медиатека SMB",
                           "sources":[{"id":"smb-library","name":"Локальная медиатека SMB"}],
                           "preferred":"smb-library"}
                    r.fulfill(json=value)
                elif u.path=="/api/state":
                    r.fulfill(json={"speaker":{"volume":5,"volume_pct":50},"settings":{"onboarded":True}})
                elif u.path=="/api/audio-bridge/outputs":
                    r.fulfill(json={"available":False,"outputs":[]})
                elif u.path.startswith("/api/"):
                    r.fulfill(json={})
                else:
                    r.continue_()
            page.route("**/*",route)
            page.goto(base)
            widget=page.locator("#np")
            title=widget.locator("#np-title")
            art=widget.locator("#np-art")
            expect(widget).to_have_attribute("data-state","playing")
            expect(title).to_have_text("…")
            assert not art.get_attribute("src")
            expect(widget.locator("#np-artist")).to_have_text("Локальная медиатека SMB")
            widget.screenshot(path=str(out/"dashboard-012-red.png"))
            print("RED actual HomePlayer: title ellipsis and missing art from real 0.1.2 cur-only RPC",flush=True)
            state["key"]="after"
            page.evaluate("()=>window.refreshMusic()")
            expect(title).to_have_text("Tagged Tone")
            expect(widget.locator("#np-artist")).to_have_text("Forest Band")
            expect(art).to_have_class("ok")
            assert art.evaluate("img=>img.complete&&img.naturalWidth===192")
            widget.screenshot(path=str(out/"dashboard-013-green.png"))
            state["key"]="paused"
            page.evaluate("()=>window.refreshMusic()")
            expect(widget).to_have_attribute("data-state","paused")
            expect(title).to_have_text("Tagged Tone")
            expect(art).to_have_class("ok")
            assert hits==["before","after","paused"],hits
            assert not errors,errors
            print("GREEN actual HomePlayer: title, author, decoded 192px cover retained on pause",flush=True)
        finally:browser.close()
finally:
    server.shutdown()
    server.server_close()
