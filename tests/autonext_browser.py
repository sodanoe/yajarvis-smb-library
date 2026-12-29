#!/usr/bin/env python3
"""Actual unmodified and patched complete YaJarvis 0.11.7 /player route.
Only the local API is fixture-backed, using real 0.1.5/0.1.6 RPC snapshots.
"""
import functools
from http.server import SimpleHTTPRequestHandler,ThreadingHTTPServer
import json
from pathlib import Path
import re
import sys
import threading
from urllib.parse import urlparse,unquote,parse_qs
from playwright.sync_api import expect,sync_playwright

old_dir=Path(sys.argv[1])
payload=json.loads(Path(sys.argv[2]).read_text())
out=Path(sys.argv[3])
out.mkdir(exist_ok=True,parents=True)

class Handler(SimpleHTTPRequestHandler):
    def do_GET(self):
        path=urlparse(self.path).path
        if not Path(self.translate_path(path)).exists() and not path.startswith("/_app/"):
            self.path="/index.html"
        super().do_GET()

def serve(folder):
    h=functools.partial(Handler,directory=str(folder))
    server=ThreadingHTTPServer(("127.0.0.1",0),h)
    threading.Thread(target=server.serve_forever,daemon=True).start()
    return server,f"http://127.0.0.1:{server.server_port}"

idle={"source":"smb-library","source_name":"Локальная медиатека SMB","playing":False,"paused":False,
      "active":False,"track":None,"cur":None,"next":[],"history":[],
      "sources":[{"id":"smb-library","name":"Локальная медиатека SMB"}],"preferred":"smb-library"}
def page_for(browser,base,provider,mobile=False):
    page=browser.new_page(viewport={"width":360,"height":780} if mobile else {"width":1366,"height":900},
                          is_mobile=mobile,has_touch=mobile)
    errors=[];requests=[];posts=[]
    page.on("pageerror",lambda e:errors.append(str(e)))
    def route(r):
        u=urlparse(r.request.url)
        if f"{u.scheme}://{u.netloc}"!=base:r.abort();return
        if u.path=="/api/state":
            r.fulfill(json={"version":"0.11.7","settings":{"onboarded":True,"music_source":"smb-library"},
                  "speaker":{"volume":5,"volume_pct":50,"mic":True,"talking":False,"muted":False},
                  "profiles":[],"sys":{},"standalone":{},"active":""})
        elif u.path=="/api/journal":
            r.fulfill(json={"version":"0.11.7","items":[],"mic":True,"talking":False,"muted":False,"volume":5,"volume_pct":50})
        elif u.path=="/api/music":
            if r.request.method=="POST":posts.append(r.request.post_data_json)
            r.fulfill(json=idle)
        elif u.path=="/api/music/library":
            requests.append((u.path,parse_qs(u.query)))
            r.fulfill(json=payload[provider])
        elif u.path.startswith("/api/music/playlist/"):
            args=parse_qs(u.query)
            ident=unquote(u.path.rsplit("/",1)[1])
            offset=int(args.get("offset",["0"])[0])
            requests.append((u.path,args))
            rows=payload["album_items"].get(ident)
            value={"items":rows,"tracks":rows} if rows is not None else None
            if value is None:r.fulfill(status=404,json={"error":"Fixture folder page missing"})
            else:r.fulfill(json=value)
        elif u.path=="/api/audio-bridge/outputs":r.fulfill(json={"available":False,"outputs":[]})
        elif u.path.startswith("/api/"):r.fulfill(json={})
        else:r.continue_()
    page.route("**/*",route)
    page.goto(base+"/player")
    if mobile:page.get_by_role("button",name="Мои треки",exact=True).click()
    expect(page.locator('[data-tree-item="albums"]')).to_be_visible(timeout=12000)
    return page,errors,requests,posts


server,base=serve(old_dir)
try:
    with sync_playwright() as pw:
        browser=pw.chromium.launch(executable_path="/usr/bin/google-chrome")
        try:
            for mobile in (False,True):
                page,errors,requests,posts=page_for(browser,base,"after",mobile)
                page.locator('[data-tree-item="albums"]').click()
                album=page.get_by_role("button",name="Открыть плейлист «Live»")
                expect(album).to_be_visible()
                album.click()
                rows=next(iter(payload["album_items"].values()))
                track=page.get_by_role("button",name=f"Включить «{rows[1]['Title']}»").first
                # Several fixture titles may be identical; choose exact row index.
                track=page.get_by_role("button",name=re.compile("^Включить «")).nth(1)
                expect(track).to_be_visible()
                track.click()
                assert posts[-1]["action"]=="id" and posts[-1]["query"]==rows[1]["ID"],posts
                queue=page.get_by_role("button",name=re.compile("^Добавить в очередь «")).nth(1)
                queue.click()
                assert posts[-1]["action"]=="queue" and posts[-1]["id"]==rows[1]["ID"],posts
                assert not errors,errors
                print("PASS original full /player", "mobile" if mobile else "desktop", "context play and queue actions",flush=True)
                page.close()
        finally:browser.close()
finally:server.shutdown();server.server_close()
