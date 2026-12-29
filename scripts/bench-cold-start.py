"""bench-cold-start.py SCRIPT NAME=BIN... : cold-start wall time by stdin shape (60 launches each, interleaved)
Every launch must exit with the status the first NAME gives in an untimed launch; a shell with
any other exit gets no percentiles, and the script exits 1."""
import os,sys,time,subprocess,statistics as st,pty
E={'PATH':'/usr/bin:/bin','HOME':'/tmp','LC_ALL':'C','TERM':'dumb'}; N=60
m,s=pty.openpty(); shapes={'stdin=file(ro)':open('/dev/null','rb'),'stdin=terminal':s}
B=[a.split('=',1) for a in sys.argv[2:]]; bad=0
def launch(b,fd):
    t=time.perf_counter_ns(); p=subprocess.Popen([b,sys.argv[1]],env=E,stdin=fd,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    w=os.waitpid(p.pid,0)[1]; d=(time.perf_counter_ns()-t)/1e6; p.returncode=os.waitstatus_to_exitcode(w); return d,p.returncode
for sn,fd in shapes.items():
    want=launch(B[0][1],fd)[1]
    if want<0 or want in (126,127): sys.exit(f"{sn}: {B[0][0]} exits {want} on {sys.argv[1]}")
    v={n:[] for n,_ in B}
    for i in range(N):
        for n,b in (B if i%2 else B[::-1]): v[n].append(launch(b,fd))
    for n,_ in B:
        off=[rc for _,rc in v[n] if rc!=want]
        if off: bad=1; print(f"{sn:15} {n:8} FAILED {len(off)}/{N} launches: exit {sorted(set(off))}, expected {want}"); continue
        x=sorted(d for d,_ in v[n]); print(f"{sn:15} {n:8} p50 {st.median(x):7.2f}  p95 {x[int(N*.95)-1]:7.2f}  max {x[-1]:7.2f} ms")
sys.exit(bad)
