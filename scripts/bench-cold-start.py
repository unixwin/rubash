"""bench-cold-start.py SCRIPT NAME=BIN... : cold-start wall time by stdin shape (60 launches each, interleaved)"""
import os,sys,time,subprocess,statistics as st,pty
E={'PATH':'/usr/bin:/bin','HOME':'/tmp','LC_ALL':'C','TERM':'dumb'}; N=60
m,s=pty.openpty(); shapes={'stdin=file(ro)':open('/dev/null','rb'),'stdin=terminal':s}
B=[a.split('=',1) for a in sys.argv[2:]]
for sn,fd in shapes.items():
    v={n:[] for n,_ in B}
    for i in range(N):
        for n,b in (B if i%2 else B[::-1]):
            t=time.perf_counter_ns(); p=subprocess.Popen([b,sys.argv[1]],env=E,stdin=fd,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
            os.waitpid(p.pid,0); p.returncode=0; v[n].append((time.perf_counter_ns()-t)/1e6)
    for n,_ in B: x=sorted(v[n]); print(f"{sn:15} {n:8} p50 {st.median(x):7.2f}  p95 {x[int(N*.95)-1]:7.2f}  max {x[-1]:7.2f} ms")
