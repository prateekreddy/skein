# CPU, reads and writes of each of the server's threads by name, while the pid file says so.
import os,sys,time,collections,json
f=sys.argv[1]
while not (os.path.exists(f) and open(f).read().strip()): time.sleep(.05)
pid=open(f).read().strip()
if pid=="done": sys.exit("no server")
t=f"/proc/{pid}/task"
last={}; cpu=collections.Counter(); rd=collections.Counter(); nrd=collections.Counter(); wr=collections.Counter()
began=time.time(); first=True; looks=0
def get(p):
    try: return open(p).read()
    except OSError: return None
while open(f).read().strip()!="done":
    looks+=1
    for tid in os.listdir(t):
        ss=get(f"{t}/{tid}/schedstat"); io=get(f"{t}/{tid}/io"); c=get(f"{t}/{tid}/comm")
        if not ss or not io or not c: continue
        i=dict(l.split(": ") for l in io.splitlines()); c=c.strip()
        now=(int(ss.split()[0]),int(i["rchar"]),int(i["syscr"]),int(i["wchar"]))
        was,wc=last.get(tid,(now if first else (0,0,0,0),c)); last[tid]=(now,c)
        # What was spent since the last look belongs to the name it had, or has, when only one is a loop's.
        who=c if not c.startswith("tokio-rt") else wc
        for k,j in ((cpu,0),(rd,1),(nrd,2),(wr,3)): k[who]+=now[j]-was[j]
    first=False; time.sleep(.004)
s=time.time()-began
print("LOOPS",json.dumps({"looks":looks,"secs":round(s,1),"loops":{k:{"cpu_pct":round(v/1e7/s,3),"read_kb_min":round(rd[k]/1024*60/s),"reads_min":round(nrd[k]*60/s),"wrote_kb_min":round(wr[k]/1024*60/s)} for k,v in cpu.most_common(30)}}))
