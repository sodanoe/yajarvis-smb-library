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
new_dir=Path(sys.argv[2])
payload=json.loads(Path(sys.argv[3]).read_text())
out=Path(sys.argv[4])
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
            value=payload["pages"].get(f"{ident}:{offset}")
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

def no_folder(browser,base,provider):
    page,errors,_,_=page_for(browser,base,provider)
    expect(page.locator('[data-tree-item="folders"]')).to_have_count(0)
    assert not errors,errors
    page.close()

def actual_tree(browser,base,mobile):
    page,errors,requests,posts=page_for(browser,base,"after",mobile)
    locator=page.locator('[data-tree-item="folders"]')
    expect(locator).to_be_visible()
    locator.tap() if mobile else locator.click()
    tree=page.get_by_role("region",name="Дерево папок")
    expect(tree).to_be_visible()
    child=tree.locator("[data-folder-id]")
    files=tree.locator("[data-file-id]")
    expect(child).to_have_count(50)
    expect(files).to_have_count(0)
    page.screenshot(path=str(out/f"root-{'mobile' if mobile else 'desktop'}.png"))
    tree.get_by_role("button",name="Открыть папку Anri",exact=True).click()
    expect(tree.get_by_role("heading",name="Anri",exact=True)).to_be_visible()
    expect(child).to_have_count(2)
    album=tree.get_by_role("button",name="Открыть папку Album A",exact=True)
    expect(album.locator("img")).to_be_visible()
    album.locator("img").evaluate("img=>img.decode()")
    assert album.locator("img").evaluate("img=>img.naturalWidth===64")
    album.click()
    expect(tree.get_by_role("heading",name="Album A",exact=True)).to_be_visible()
    expect(child).to_have_count(2)
    expect(files).to_have_count(1)
    expect(files.first).to_contain_text("Direct album track")
    page.screenshot(path=str(out/f"album-{'mobile' if mobile else 'desktop'}.png"))
    filt=tree.get_by_role("searchbox",name="Фильтр папки")
    filt.fill("CD 10")
    expect(child).to_have_count(1);expect(files).to_have_count(0)
    tree.get_by_role("button",name="Открыть папку CD 10").click()
    expect(tree.get_by_role("heading",name="CD 10",exact=True)).to_be_visible()
    expect(files).to_have_count(1)
    expect(filt).to_have_value("")
    back=tree.get_by_role("button",name="На уровень выше")
    if mobile:back.tap()
    else:back.focus();back.press("Enter")
    heading=tree.get_by_role("heading",name="Album A",exact=True)
    expect(heading).to_be_visible()
    if not mobile:expect(heading).to_be_focused()
    tree.get_by_role("navigation",name="Путь к папке").get_by_role("button",name="Папки",exact=True).click()
    expect(child).to_have_count(50)
    tree.get_by_role("button",name="Показать ещё").click()
    expect(child).to_have_count(60);expect(files).to_have_count(1)
    filt.fill("Large Album")
    expect(child).to_have_count(1);expect(files).to_have_count(0)
    tree.get_by_role("button",name="Открыть папку Large Album").click()
    expect(files).to_have_count(50)
    tree.get_by_role("button",name="Показать ещё").click()
    expect(files).to_have_count(61)
    assert files.evaluate_all("nodes=>new Set(nodes.map(x=>x.dataset.fileId)).size")==61
    # Native UI browsing is silent; only explicit play actions issue a POST.
    assert not posts,posts
    tree.get_by_role("button",name="Слушать папку").click()
    page.wait_for_function("()=>true")
    assert posts and posts[-1]["action"]=="playlist" and posts[-1]["id"].startswith("d-"),posts
    expected=files.first.get_attribute("data-file-id")
    files.first.click()
    assert posts[-1]["action"]=="id" and posts[-1]["query"]==expected,posts[-1]
    assert all("refresh" not in q for _,q in requests),requests
    assert all(q.get("limit")==["50"] for path,q in requests if path.startswith("/api/music/playlist/"))
    assert page.evaluate("document.documentElement.scrollWidth<=innerWidth+1")
    assert not errors,errors
    print("GREEN actual full /player", "mobile touch" if mobile else "desktop", "root/CD/breadcrumb/back/cover/filter/pagination/play actions, no scan",flush=True)
    page.close()

old_server,old_base=serve(old_dir)
new_server,new_base=serve(new_dir)
try:
    with sync_playwright() as pw:
        browser=pw.chromium.launch(executable_path="/usr/bin/google-chrome")
        try:
            no_folder(browser,old_base,"after")
            no_folder(browser,new_base,"before")
            print("PASS old panel/new provider and new panel/old provider compatibility (no fake tree)",flush=True)
            actual_tree(browser,new_base,False)
            actual_tree(browser,new_base,True)
        finally:browser.close()
finally:
    old_server.shutdown();old_server.server_close()
    new_server.shutdown();new_server.server_close()
