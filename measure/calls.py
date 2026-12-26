# strace's output counted: per loop, its opens, connects, stats and execs, and the files opened most.
import re,sys,collections,json
by=collections.defaultdict(collections.Counter); ex=collections.Counter(); op=collections.defaultdict(collections.Counter)
secs=float(sys.argv[2])
for l in open(sys.argv[1],errors="replace"):
    m=re.match(r"\s*(\d+)<([^>]*)>\s+(?:\d[\d.:]*\s+)?(\w+)\(",l)
    if not m: continue
    who,call=m[2],m[3]; by[who][call]+=1
    q=re.search(r'"([^"]*)"',l)
    if call=="execve" and q and " = 0" in l: ex[(who,q[1].split("/")[-1])]+=1
    if call in("openat","openat2") and q:
        p=re.sub(r"idle-b\d+","<box>",q[1]); p=re.sub(r"/proc/self/fd/\d+","<dir>",p); p=re.sub(r"/proc/\d+","/proc/<pid>",p); p=re.sub(r"skein-it-busy[^/]*","<home>",p); op[who][p]+=1
k=60/secs
print("CALLS",json.dumps({w:{c:round(n*k) for c,n in b.most_common(9)} for w,b in sorted(by.items(),key=lambda x:-sum(x[1].values()))[:22]}))
print("EXECS",json.dumps({f"{a} -> {b}":round(n*k,1) for (a,b),n in ex.most_common(30)}))
for w in sorted(op,key=lambda w:-sum(op[w].values()))[:8]:
    print("OPENS",w,json.dumps({p:round(n*k) for p,n in op[w].most_common(16)}))
