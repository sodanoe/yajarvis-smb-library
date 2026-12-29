#!/usr/bin/env python3
"""Actual unchanged 0.11.7 panel with recorded tag/folder grouping responses."""
import functools
from http.server import SimpleHTTPRequestHandler,ThreadingHTTPServer
import json
from pathlib import Path
import re
import sys
import threading
from urllib.parse import urlparse,unquote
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
            for stage in ("before","after"):
                for tab in ("albums","artists"):
                    page=browser.new_page(viewport={"width":900,"height":920})
                    errors=[]
                    page.on("pageerror",lambda e:errors.append(str(e)))
                    def route(r):
                        u=urlparse(r.request.url)
                        if f"{u.scheme}://{u.netloc}"!=base:
                            r.abort();return
                        if u.path=="/api/music/library":
                            r.fulfill(json=payload[stage])
                        elif u.path.startswith("/api/music/playlist/"):
                            ident=unquote(u.path.rsplit("/",1)[1])
                            rows=payload["album_items"].get(ident,payload["artist_items"])
                            r.fulfill(json={"items":rows,"tracks":rows})
                        elif u.path.startswith("/api/"):
                            r.fulfill(json={})
                        else:r.continue_()
                    page.route("**/*",route)
                    page.goto(base+"?tab="+tab)
                    filterbox=page.get_by_role("textbox",name="Фильтр в медиатеке")
                    expect(filterbox).to_be_visible()
                    filterbox.fill("Guest Band")
                    group=page.get_by_role("button",name=re.compile("^Открыть плейлист"))
                    n=40 if stage=="before" else 1
                    expect(group).to_have_count(n)
                    page.locator("#qa-library").screenshot(path=str(out/f"{stage}-{tab}.png"))
                    if stage=="after" and tab=="artists":
                        filterbox.fill("Guest Band")
                        group.click()
                        # The actual parent changes externalPlaylist, resetting
                        # the collection filter before revealing all 82 tracks.
                        expect(filterbox).to_have_value("")
                        tracks=page.get_by_role("button",name=re.compile("^Включить «Wrong tagged album"))
                        expect(tracks).to_have_count(40)
                        assert page.get_by_text("Guest Band feat. Artist 1",exact=True).count()>0
                        page.locator("#qa-library").screenshot(path=str(out/"after-artist-open.png"))
                    assert not errors,errors
                    print(stage,tab,"actual PluginLibrary filter OK",flush=True)
                    page.close()
            print("PASS exact unchanged panel tag/folder mode filter and opening all 40 tracks",flush=True)
        finally:browser.close()
finally:
    server.shutdown()
    server.server_close()
