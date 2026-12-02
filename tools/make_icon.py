#!/usr/bin/env python3
"""Generates the ExamRaven app icon (assets/icon_1024.png, icon_256.png, icon.icns).
Run:  python3 tools/make_icon.py   (needs Pillow)"""
from PIL import Image, ImageDraw, ImageFilter
import math, os

S = 4096            # supersampled canvas
OUT = 1024

def bez(p0, p1, p2, p3, n=40):
    pts = []
    for i in range(n + 1):
        t = i / n
        u = 1 - t
        x = u**3*p0[0] + 3*u*u*t*p1[0] + 3*u*t*t*p2[0] + t**3*p3[0]
        y = u**3*p0[1] + 3*u*u*t*p1[1] + 3*u*t*t*p2[1] + t**3*p3[1]
        pts.append((x, y))
    return pts

def path(cmds):
    """cmds: ('M',(x,y)) ('L',(x,y)) ('C',(c1,c2,end))"""
    pts, cur = [], None
    for c, a in cmds:
        if c in 'ML':
            pts.append(a); cur = a
        else:
            pts += bez(cur, *a)[1:]; cur = a[2]
    return pts

def tf(pts, sc, ox, oy):
    return [(x*sc + ox, y*sc + oy) for x, y in pts]

# ---- raven, facing right (local 1000x1000 space) ----
BODY = path([
    ('M', (912, 372)),
    ('C', ((876, 350), (826, 318), (776, 274))),
    ('C', ((748, 244), (702, 224), (656, 228))),
    ('C', ((600, 234), (560, 276), (554, 326))),
    ('C', ((550, 356), (534, 376), (506, 396))),
    ('C', ((448, 436), (386, 456), (328, 506))),
    ('C', ((260, 566), (200, 656), (122, 806))),
    ('L', (64, 892)),
    ('L', (150, 872)),
    ('L', (194, 832)),
    ('L', (190, 892)),
    ('L', (276, 842)),
    ('C', ((352, 818), (418, 768), (470, 724))),
    ('C', ((548, 662), (626, 654), (678, 592))),
    ('C', ((722, 540), (738, 488), (732, 462))),
    ('L', (752, 452)),
    ('L', (738, 432)),
    ('L', (766, 438)),
    ('C', ((822, 430), (876, 406), (914, 374))),
])
WING = path([
    ('M', (600, 478)),
    ('C', ((520, 508), (410, 574), (292, 708))),
    ('L', (322, 722)),
    ('L', (338, 696)),
    ('L', (372, 716)),
    ('L', (392, 684)),
    ('L', (430, 700)),
    ('L', (452, 668)),
    ('C', ((530, 628), (580, 590), (606, 550))),
    ('C', ((618, 526), (616, 496), (600, 478))),
])
LEG1 = [(512, 700), (528, 700), (538, 880), (522, 880)]
LEG2 = [(580, 676), (596, 676), (606, 880), (590, 880)]

def lerp(a, b, t): return tuple(int(a[i] + (b[i]-a[i])*t) for i in range(3))

def gradient_square(size, c1, c2, angle_deg=62):
    img = Image.new('RGB', (size, size))
    px = img.load()
    a = math.radians(angle_deg)
    dx, dy = math.cos(a), math.sin(a)
    mn = min(0, dx*size, dy*size, dx*size+dy*size); mx = max(0, dx*size, dy*size, dx*size+dy*size)
    for y in range(0, size, 4):
        for x in range(0, size, 4):
            t = ((x*dx + y*dy) - mn) / (mx - mn)
            c = lerp(c1, c2, t)
            for j in range(4):
                for i in range(4):
                    if x+i < size and y+j < size:
                        px[x+i, y+j] = c
    return img

def vgrad_mask(w, h, a0, a1, stop=0.5):
    m = Image.new('L', (w, h), 0); px = m.load()
    for y in range(h):
        t = min(1.0, y / (h*stop))
        v = int(a0 + (a1-a0)*t)
        for x in range(w):
            px[x, y] = v
    return m

def build():
    pad = int(S * 100/1024); body = S - 2*pad; r = int(S * 188/1024)
    bg = gradient_square(body, (126, 94, 255), (52, 26, 132), 64).convert('RGBA')
    glow = Image.new('RGBA', (body, body), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    cx, cy, rad = int(body*0.78), int(body*0.14), int(body*0.62)
    for i in range(30, 0, -1):
        k = i / 30
        gd.ellipse((cx-int(rad*k), cy-int(rad*k), cx+int(rad*k), cy+int(rad*k)), fill=(255, 92, 170, int(80*(1-k)**1.5)))
    bg = Image.alpha_composite(bg, glow)

    sc = 0.86 * body / 1024
    ox, oy = body/2 - 488*sc, body*0.50 - 560*sc
    d = ImageDraw.Draw(bg)

    # moon
    mx, my, mr = 585*sc+ox, 392*sc+oy, 300*sc
    moon = Image.new('RGBA', (body, body), (0, 0, 0, 0)); md = ImageDraw.Draw(moon)
    for i in range(60):
        k = i/59
        c = lerp((255, 244, 252), (232, 214, 255), k)
        rr = mr*(1-0.10*k)
        md.ellipse((mx-rr, my-rr*1.0, mx+rr, my+rr*1.0), fill=c+(255,))
    # moon halo
    halo = Image.new('RGBA', (body, body), (0, 0, 0, 0)); hd = ImageDraw.Draw(halo)
    for i in range(20, 0, -1):
        k = i/20; rr = mr*(1+0.35*k)
        hd.ellipse((mx-rr, my-rr, mx+rr, my+rr), fill=(255, 230, 250, int(46*(1-k)**1.4)))
    bg = Image.alpha_composite(bg, halo); bg = Image.alpha_composite(bg, moon)
    d = ImageDraw.Draw(bg)

    ink = (17, 11, 40, 255)
    rim = (150, 130, 255, 255)
    # branch + legs
    d.rounded_rectangle([*tf([(300, 876)], sc, ox, oy)[0], *tf([(790, 906)], sc, ox, oy)[0]], radius=int(15*sc), fill=ink)
    d.polygon(tf(LEG1, sc, ox, oy), fill=ink); d.polygon(tf(LEG2, sc, ox, oy), fill=ink)
    # rim light (body copy nudged up-left), then the ink body
    off = 4.5*sc
    d.polygon([(x-off, y-off) for x, y in tf(BODY, sc, ox, oy)], fill=rim)
    d.polygon(tf(BODY, sc, ox, oy), fill=ink)
    d.polygon(tf(WING, sc, ox, oy), fill=(44, 30, 96, 255))
    # eye: amber with dark pupil and glint
    ex, ey, er = 650*sc+ox, 292*sc+oy, 17*sc
    d.ellipse((ex-er, ey-er, ex+er, ey+er), fill=(255, 196, 94, 255))
    pr = 8*sc; d.ellipse((ex-pr+2*sc, ey-pr, ex+pr+2*sc, ey+pr), fill=(20, 10, 40, 255))
    gr = 3.4*sc; d.ellipse((ex-gr-4*sc, ey-gr-5*sc, ex+gr-4*sc, ey+gr-5*sc), fill=(255, 255, 255, 255))

    mask = Image.new('L', (body, body), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, body-1, body-1), radius=r, fill=255)
    tile = Image.new('RGBA', (body, body), (0, 0, 0, 0)); tile.paste(bg, (0, 0), mask)
    hl = Image.new('RGBA', (body, body), (255, 255, 255, 255))
    ha = vgrad_mask(body // 8, body // 8, 34, 0, 0.55).resize((body, body), Image.BILINEAR)
    from PIL import ImageChops
    ha = ImageChops.multiply(ha, mask)
    hl.putalpha(ha); tile = Image.alpha_composite(tile, hl)

    canvas = Image.new('RGBA', (S, S), (0, 0, 0, 0))
    sh = Image.new('RGBA', (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(sh).rounded_rectangle((pad, pad+int(S*0.012), pad+body, pad+body+int(S*0.012)), radius=r, fill=(0, 0, 0, 120))
    sh = sh.filter(ImageFilter.GaussianBlur(int(S*0.012)))
    canvas = Image.alpha_composite(canvas, sh)
    canvas.alpha_composite(tile, (pad, pad))
    return canvas.resize((OUT, OUT), Image.LANCZOS)

if __name__ == '__main__':
    here = os.path.dirname(os.path.abspath(__file__)); out = os.path.join(here, '..', 'assets')
    os.makedirs(out, exist_ok=True)
    img = build()
    img.save(os.path.join(out, 'icon_1024.png'))
    img.resize((256, 256), Image.LANCZOS).save(os.path.join(out, 'icon_256.png'))
    img.save(os.path.join(out, 'icon.icns'), sizes=[(16,16),(32,32),(64,64),(128,128),(256,256),(512,512),(1024,1024)])
    print('icon written')
