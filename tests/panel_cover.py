#!/usr/bin/env python3
"""Actual 0.11.7 panel artwork helpers + Chromium decoding of real SDK output."""
import json
import re
import sys
from pathlib import Path
from playwright.sync_api import sync_playwright

source=Path(sys.argv[1]).read_text()
payload=json.loads(Path(sys.argv[2]).read_text())
# Use the exact source functions, without recreating their selection logic.
helpers=[]
for name in ("setArt","artOf"):
    match=re.search(r"export function "+name+r"\([\s\S]+?\n\}",source)
    assert match,name
    helpers.append(match.group().removeprefix("export "))
with sync_playwright() as pw:
    browser=pw.chromium.launch(executable_path="/usr/bin/google-chrome")
    page=browser.new_page()
    # Data URI must not cause any HTTP request, and the original SMB path or
    # credentials must never appear in the API value.
    page.route("**/*",lambda route:route.abort())
    page.set_content('<img id="current"><img id="album"><img id="track">')
    sizes=page.evaluate("""async ({code,payload})=>{
      const fn=new Function("payload",code+`
       const cur=document.getElementById("current");
       const album=document.getElementById("album"), track=document.getElementById("track");
       setArt(cur,artOf(payload.current,true,{}),artOf(payload.current,false,{}));
       album.src=payload.album.Thumb||payload.album.Art;
       track.src=artOf(payload.track,false,{});
       return [cur,album,track];`);
      const images=fn(payload);
      await Promise.all(images.map(img=>img.decode()));
      await new Promise(resolve=>requestAnimationFrame(resolve));
      return images.map(img=>({width:img.naturalWidth,height:img.naturalHeight,decoded:img.complete,src:img.src.slice(0,23),ok:img.classList.contains("ok")}));
    }""",{"code":"\n".join(helpers),"payload":payload})
    assert sizes[0]["ok"] and sizes[0]["width"]==192 and sizes[1]["width"]==64 and sizes[2]["width"]==64,sizes
    assert all(x["decoded"] and x["src"]=="data:image/jpeg;base64," for x in sizes),sizes
    print("PASS exact panel artOf/setArt + browser decoding of real RPC artwork",sizes)
    browser.close()
