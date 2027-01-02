# Export checks over the real HTTP route, simulator only: python3 -I ilda_check.py target/debug/lasercube-control
# The .ild reader here is written from IDTF rev 011 alone, not from src/ilda.rs.
import os,json,struct,subprocess,sys,time,http.client,random,tempfile
BIN,PORT=sys.argv[1],int(os.environ.get('LC_VID_PORT','28815'))
def read_idtf(b):
    at=0;out=[]
    while True:
        h=b[at:at+32]; assert len(h)==32 and h[:4]==b'ILDA' and h[4:7]==b'\0\0\0' and h[31]==0,(at,h)
        fmt=h[7]; n,num,tot=struct.unpack('>HHH',h[24:30]); at+=32
        size={0:8,1:6,4:10,5:8}[fmt]
        assert all(32<=c<127 for c in h[8:24])
        if n==0: assert at==len(b); return out,h
        pts=[]
        for i in range(n):
            r=b[at:at+size]; at+=size
            x,y=struct.unpack('>hh',r[:4]); st=r[-4]; bl,g,re=r[-3:]
            assert st&0x3f==0 and bool(st&0x80)==(i==n-1)
            pts.append((x,y,re,g,bl,bool(st&0x40)))
        out.append((h[8:16],h[30],num,tot,fmt,pts))
p=subprocess.Popen([BIN,'serve','--port',str(PORT),'--osc-port',str(PORT+10),'--media-dir',tempfile.mkdtemp()],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
def req(m,path,body=None,raw=False,hdr=None):
    c=http.client.HTTPConnection('127.0.0.1',PORT,timeout=300)
    h={'Origin':f'http://127.0.0.1:{PORT}','Content-Type':'application/octet-stream' if raw else 'application/json'}
    h.update(hdr or {}); h={k:v for k,v in h.items() if v is not None}
    c.request(m,path,body if raw or isinstance(body,(bytes,type(None))) else json.dumps(body),h); r=c.getresponse(); return r.status,dict(r.getheaders()),r.read()
def rss(k='VmHWM'): return [l.split()[1] for l in open(f'/proc/{p.pid}/status') if l.startswith(k)][0]
try:
    for _ in range(100):
        try: req('GET','/api/state');break
        except OSError: time.sleep(.1)
    W,H=320,180
    def clip(frames,fps,secs):
        o=json.loads(req('POST','/api/video/open',{'name':'t.mp4','fps':fps,'start_us':0,'end_us':int(secs*1e6),'content':{'x':0,'y':0,'w':W,'h':H}})[2]); j=o['job']
        for a in range(0,len(frames),40): assert req('POST',f'/api/video/frames?job={j}&at={a}',b''.join(frames[a:a+40]),True)[0]==200
        rec={'width':320,'look':'Colour Outline','threshold':100,'blur':0.0,'detail':0.25,'clean':6,'stability':0.0,'colour':'source'}
        st=req('POST','/api/video/bake',{'job':j,'recipe':rec}); b=json.loads(st[2])['bake']
        got=[]
        while len(got)<len(frames): got+=json.loads(req('GET',f'/api/video/bake?job={j}&bake={b}&from={len(got)}')[2])['frames']
        return j,b,got
    def box(f,x0,y0,x1,y1,c):
        for y in range(y0,y1):
            for x in range(x0,x1): f[3*(y*W+x):3*(y*W+x)+3]=bytes(c)
    f=bytearray(W*H*3); box(f,20,15,70,50,(255,0,0)); box(f,240,120,300,165,(0,0,255))
    j,b,got=clip([bytes(f)]*10,10,1)
    ask=lambda j,b,**k:{'job':j,'bake':b,'name':'Orient','playback':'loop','format':'ild',**k}
    s,h,d=req('POST','/api/video/export',ask(j,b)); print(s,h,len(d)); fr,eof=read_idtf(d)
    for nm,t in (('red',lambda q:q[2]>128),('blue',lambda q:q[4]>128)):
        q=[q for q in fr[0][5] if not q[5] and t(q)]; print(nm,len(q),'x',min(a[0] for a in q),max(a[0] for a in q),'y',min(a[1] for a in q),max(a[1] for a in q))
    print('header',fr[3][:5],'eof',eof)
    for what,a in [('no origin',dict(hdr={'Origin':None})),('bad host',dict(hdr={'Host':'evil.example'})),('text',dict(hdr={'Content-Type':'text/plain'})),('octet',dict(hdr={'Content-Type':'application/octet-stream'})),('null origin',dict(hdr={'Origin':'null'}))]:
        print(what,req('POST','/api/video/export',ask(j,b),**a)[0])
    print('GET',req('GET','/api/video/export')[0],'path field',req('POST','/api/video/export',ask(j,b,path='/tmp/x'))[::2],'lone surrogate',req('POST','/api/video/export',ask(j,b,name='a\ud83d'))[::2],'../',req('POST','/api/video/export',ask(j,b,name='../../x'))[0])
    random.seed(1); big=[]
    for k in range(900):
        f=bytearray(W*H*3)
        for _ in range(60):
            x,y=random.randrange(300),random.randrange(165); box(f,x,y,x+14,y+10,[random.randrange(90,256) for _ in range(3)])
        big.append(bytes(f))
    t=time.time(); j,b,got=clip(big,30,30); print('bake',time.time()-t,'points',sum(len(g['points']) for g in got),'max',max(len(g['points']) for g in got),'HWM kB',rss(),'RSS',rss('VmRSS'))
    for fm in ('ild','llvclip'):
        t=time.time(); s,h,d=req('POST','/api/video/export',ask(j,b,format=fm)); print(fm,s,len(d),'s',round(time.time()-t,2),'HWM kB',rss())
        if fm=='ild': print('frames',len(read_idtf(d)[0]))
    st=json.loads(req('GET','/api/state')[2]); print(st['output_state'],st['active_cue'])
finally: p.terminate(); p.wait()
