import sys
from PIL import Image
S,R=sys.argv[1:3]; A=R+'/crates/tg-hydra-app/assets/'
L=Image.LANCZOS
o=lambda n:Image.open(f'{S}/{n}.png').convert('RGBA').crop((0,0,1024,1024))
big,small=o('big'),o('small'); print(big.getbbox(),small.getbbox())
def fit(im):
    b=im.getbbox(); w=max(b[2]-b[0],b[3]-b[1]); cx,cy=(b[0]+b[2])//2,(b[1]+b[3])//2; h=w//2+8
    q=Image.new('RGBA',(2*h,2*h)); q.paste(im,(h-cx,h-cy)); return q.resize((1024,1024),L)
big,small=fit(big),fit(small)
# macOS puts icons without a plate on a grey one and shrinks them, so the bundle brings its own.
from PIL import ImageDraw
m=Image.new('L',(2048,2048)); ImageDraw.Draw(m).rounded_rectangle((200,200,1847,1847),372,fill=255); m=m.resize((1024,1024),L)
ramp=Image.new('RGBA',(1,1024)); [ramp.putpixel((0,y),tuple(int(p+(q-p)*y/1023) for p,q in zip((255,255,255),(226,231,240)))+(255,)) for y in range(1024)]
mac=Image.new('RGBA',(1024,1024)); mac.paste(ramp.resize((1024,1024)),(0,0),m); mac.alpha_composite(big.resize((780,780),L),(122,116)); mac.save(R+'/packaging/macos/icon-1024.png',optimize=True)
dock=Image.new('RGBA',(512,512)); dock.alpha_composite(big.resize((480,480),L),(16,16)); dock.save(A+'dock.png',optimize=True)
big.resize((256,256),L).save(A+'icon.png',optimize=True)
fit(Image.open(f'{S}/crab.png').convert('RGBA')).resize((128,128),L).save(A+'mark.png',optimize=True)
small.resize((44,44),L).save(A+'tray.png',optimize=True)
fr=[(small if s<=32 else big).resize((s,s),L) for s in(16,32,48,64,128,256)]
fr[-1].save(A+'icon.ico',sizes=[f.size for f in fr],append_images=fr[:-1])
W=Image.new('RGBA',(1300,640),'#F4F5F7'); W.paste((24,25,30,255),(0,320,1300,640))
for y in(10,330):
    x=20
    for im in(big.resize((300,300),L),small.resize((300,300),L),big.resize((128,128),L),small.resize((64,64),L),small.resize((44,44),L),fr[1],fr[0]): W.alpha_composite(im,(x,y)); x+=im.width+24
W.save(S+'/check.png')
