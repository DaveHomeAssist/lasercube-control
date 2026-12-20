"""Make owned, deterministic, silent logo and figure loops for simulator review."""
import math
from pathlib import Path
import subprocess
import sys

W, H = 320, 180


def stroke(image, a, b, colour, width=5):
    x,y = a
    u,v = b
    steps = max(1, round(max(abs(x-u),abs(y-v))))
    for i in range(steps+1):
        cx,cy = round(x+(u-x)*i/steps),round(y+(v-y)*i/steps)
        for row in range(max(0,cy-width),min(H,cy+width+1)):
            lo,hi = max(0,cx-width),min(W,cx+width+1)
            image[(row*W+lo)*3:(row*W+hi)*3] = colour*(hi-lo)


def synthetic(kind, index):
    image = bytearray(W*H*3)
    t = index*math.tau/50
    x = W/2+24*math.sin(t)
    y = H/2+5*math.cos(2*t)
    mint = bytes((40,255,180))
    amber = bytes((255,160,60))
    if kind == "logo":
        for i,colour in enumerate((mint,amber)):
            a = x-55+i*64
            stroke(image,(a,y-42),(a,y+42),colour)
            stroke(image,(a,y+42),(a+38,y+42),colour)
    else:
        stroke(image,(x,y-57),(x,y-55),amber,10)
        stroke(image,(x,y-35),(x,y+12),mint,8)
        for d in (-1,1):
            shoulder = (x,y-32)
            elbow = (x+d*31,y-22+d*15*math.cos(t))
            hand = (x+d*50,y-36+d*25*math.sin(t))
            knee = (x+d*17,y+36+d*10*math.sin(t))
            foot = (x+d*30+14*math.sin(t),y+68)
            for a,b in [(shoulder,elbow),(elbow,hand),((x,y+12),knee),(knee,foot)]:
                stroke(image,a,b,mint)
    return bytes(image)


if __name__ == "__main__":
    destination = Path(sys.argv[1])
    destination.mkdir(parents=True, exist_ok=True)
    for kind in ("logo","figure"):
        subprocess.run(["ffmpeg","-n","-v","error","-f","rawvideo","-pix_fmt","rgb24",
                        "-s","320x180","-r","25","-i","pipe:0","-threads","2",
                        "-pix_fmt","yuv420p","-c:v","libx264",str(destination/(kind+".mp4"))],
                       input=b"".join(synthetic(kind,i) for i in range(50)),check=True)
