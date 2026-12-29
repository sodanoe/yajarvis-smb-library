#!/usr/bin/env python3
"""Generate a fresh throwaway Samba cover fixture: original test tones + colored JPEGs."""
import subprocess
import sys
from pathlib import Path
from PIL import Image,ImageDraw

root=Path(sys.argv[1]).resolve()
root.mkdir(parents=True,exist_ok=False)
(root/".synthetic-cover-fixture").touch()
music=root/"Music"
def tone(path,seconds,freq,codec,tags=()):
    path.parent.mkdir(parents=True,exist_ok=True)
    metadata=[part for item in tags for part in ("-metadata",item)]
    subprocess.run(["ffmpeg","-v","error","-nostdin","-f","lavfi","-i",
                    f"sine=frequency={freq}:sample_rate=48000:duration={seconds}",
                    "-c:a",codec,*metadata,str(path)],check=True)
def art(path,color):
    im=Image.new("RGB",(480,480),color)
    ImageDraw.Draw(im).rectangle((20,20,90,90),fill=(255,255,255))
    im.save(path,"JPEG",quality=90)
parent=music/"Forest Band/Moss Songs"
other=music/"Other Artist/Untitled"
cyrillic=music/"Клён/Осень"
tone(parent/"CD 1/02 - File Name.mp3",2,440,"libmp3lame",
     ("title=Tagged Tone","artist=Forest Band","album=Moss Songs","album_artist=Forest Band"))
tone(other/"01 - Folder Tone.flac",1,500,"flac")
tone(other/"02 - Partial Filename.flac",4,550,"flac",("title=Partial Tag","genre=Test"))
tone(cyrillic/"03. Тест.wav",1,620,"pcm_s16le")
art(parent/"cover.JPG",(210,20,20))
art(parent/"folder.jpg",(20,20,210))
(parent/"CD 1/cover.jpg").write_bytes(b"fake jpg")
(other/"cover.jpg").write_bytes(b"fake jpg")
art(other/"a.JPEG",(20,180,30))
art(cyrillic/"front.jpeg",(220,180,20))
(music/"README.txt").write_text("synthetic original test signals only\n")
print(root)
