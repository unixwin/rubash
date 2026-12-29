#!/usr/bin/env python3
"""Cluster benchmark over the shellbench hotloop corpus.
usage: SHELLBENCH_DIR=checkout-of-unixwin/shellbench bench-cluster.py OUT.json NAME=BIN... [--filter RX] [--reps N] [--ms T] [--cpus 1,2,3]
First NAME is the reference. Shells are interleaved rep by rep on one pinned CPU per
worker (one worker per physical core). cold = whole process running ONE iteration
(startup + first op). warm = (loop run - cold p50)/iters.
stdout+stderr+rc of a fixed 3-iteration run are compared with the reference, and every
timed run must exit with the status of the reference's 3-iteration run. A shell's
aggregates cover only the cases it passed on both counts; the others are listed, stay in
the JSON (same=false, failed=[...]) and make the script exit 1."""
import os; CWD=os.getcwd()
import sys,re,json,time,subprocess,tempfile,statistics as st,math,threading,queue,argparse
SB=os.path.expanduser(os.environ.get('SHELLBENCH_DIR','~/shellbench')); sys.path.insert(0,SB); os.chdir(SB)
from benchsuite.cli import load_cases
from benchsuite.compile import render_script
from benchsuite.fixtures import materialize
a=argparse.ArgumentParser(); a.add_argument('out'); a.add_argument('shells',nargs='+')
a.add_argument('--filter',default=r'declare|typeset|eval'); a.add_argument('--reps',type=int,default=11)
a.add_argument('--ms',type=float,default=15); a.add_argument('--cpus',default='1,2,3'); a=a.parse_args(); a.out=os.path.join(CWD,a.out)
sh=[(s.split('=',1)[0],os.path.join(CWD,s.split('=',1)[1])) for s in a.shells]; ref=sh[0][0]
cases=[c for c in load_cases() if any('hotloop' in t for t in c.tags) or 'hotloop' in c.id or 'hotloop' in c.title]
cases=[c for c in cases if c.kind=='loop' and re.search(a.filter,c.id+' '+c.title)]
p95=lambda v: sorted(v)[max(0,math.ceil(.95*len(v))-1)]
NULLR=open('/dev/null','rb')  # O_RDONLY: DEVNULL is O_RDWR, which trips the fd-table stall
root=tempfile.mkdtemp(prefix='cb-')
ENV={'PATH':'/usr/bin:/bin','HOME':root,'LC_ALL':'C','TERM':'dumb'}
def prep(c,n,tag):
    w=os.path.join(root,re.sub(r'\W','_',c.id)); os.makedirs(w,exist_ok=True)
    for r,t in c.files:
        d=os.path.join(w,r.replace('{work}',w))
        if not os.path.exists(d):
            os.makedirs(os.path.dirname(d),exist_ok=True); open(d,'w').write(materialize(t))
    p=os.path.join(w,tag+'.sh'); open(p,'w').write(render_script(c.with_iters(n)))
    e=dict(ENV); e.update({k:v.replace('{work}',w) for k,v in c.env}); return w,p,e
def run(b,w,p,e,cpu,cap=False):
    # never pass timeout= on a timed run: subprocess then polls with sleeps up to 50 ms
    # and quantizes the result. The watchdog is timeout(1) on the untimed verify run.
    if cap:
        r=subprocess.run(['timeout','20','taskset','-c',str(cpu),b,p],cwd=w,env=e,stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        return 0,r
    t=time.perf_counter_ns()
    r=subprocess.Popen([b,p],cwd=w,env=e,stdin=NULLR,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    s=os.waitpid(r.pid,0)[1]; d=time.perf_counter_ns()-t; r.returncode=os.waitstatus_to_exitcode(s)
    return d,r
def one(c,cpu):
    w,p3,e=prep(c,3,'v'); outs={n:run(b,w,p3,e,cpu,True)[1] for n,b in sh}
    key=lambda r:(r.stdout,r.stderr,r.returncode)
    same={n:key(outs[n])==key(outs[ref]) for n,_ in sh}
    want=outs[ref].returncode; failed={n:[] for n,_ in sh}
    if want<0 or want in (124,126,127): raise RuntimeError(f'reference exits {want}')
    def timed(n,b,p,phase):
        d,r=run(b,w,p,e,cpu)
        if r.returncode!=want: failed[n].append([phase,r.returncode])
        return d
    _,p1,e=prep(c,1,'c'); cold={n:[] for n,_ in sh}
    for i in range(a.reps):
        for n,b in sh[i%len(sh):]+sh[:i%len(sh)]: cold[n].append(timed(n,b,p1,'cold'))
    _,pp,e=prep(c,200,'p'); d=min(timed(ref,sh[0][1],pp,'probe') for _ in range(2))-st.median(cold[ref])
    n_it=int(max(50,min(20000,a.ms*1e6/max(d/200,300))))
    _,pw,e=prep(c,n_it,'w'); warm={n:[] for n,_ in sh}
    for i in range(a.reps):
        for n,b in sh[i%len(sh):]+sh[:i%len(sh)]: warm[n].append((timed(n,b,pw,'warm')-st.median(cold[n]))/n_it)
    return dict(id=c.id,title=c.title,iters=n_it,rc=want,same=same,failed=failed,
      s={n:dict(cold_p50=st.median(cold[n]),cold_p95=p95(cold[n]),warm_p50=st.median(warm[n]),warm_p95=p95(warm[n])) for n,_ in sh})
q=queue.Queue(); [q.put(c) for c in cases]; res=[]
def work(cpu):
    os.sched_setaffinity(0,{cpu})  # per-thread; children inherit
    while True:
        try: c=q.get_nowait()
        except queue.Empty: return
        try: res.append(one(c,cpu))
        except Exception as x: res.append(dict(id=c.id,error=repr(x)))
t0=time.time(); th=[threading.Thread(target=work,args=(int(k),)) for k in a.cpus.split(',')]
[t.start() for t in th]; [t.join() for t in th]
res.sort(key=lambda r:r['id']); json.dump(res,open(a.out,'w'),indent=1)
ok=[r for r in res if 's' in r]
gm=lambda v: math.exp(sum(math.log(max(x,1e-9)) for x in v)/len(v))
print(f'cases={len(ok)} errors={len(res)-len(ok)} wall={time.time()-t0:.0f}s load={os.getloadavg()[0]:.2f}')
R={r['id']:r['s'][ref] for r in ok}
print(f"{'shell':10} {'cold p50 ms':>12} {'cold p95 ms':>12} {'warm p50 us':>12} {'warm p95 us':>12} {'med x/ref':>10} {'geo x/ref':>10} ahead valid same")
for n,_ in sh:
    good=[r for r in ok if r['same'][n] and not r['failed'][n] and not r['failed'][ref]]
    same=f"{sum(r['same'][n] for r in ok)}/{len(ok)}"
    if not good: print(f"{n:10} no valid case, same {same}"); continue
    g=lambda k:st.median(r['s'][n][k] for r in good)
    x=[r['s'][n]['warm_p50']/max(R[r['id']]['warm_p50'],1) for r in good]
    print(f"{n:10} {g('cold_p50')/1e6:12.2f} {g('cold_p95')/1e6:12.2f} {g('warm_p50')/1e3:12.2f} {g('warm_p95')/1e3:12.2f} {st.median(x):10.2f} {gm(x):10.2f} {sum(v<1 for v in x):5} {len(good)}/{len(ok)} {same}")
for r in res:
    if 'error' in r: print('ERROR',r['id'],r['error']); continue
    for n,_ in sh:
        if not r['same'][n]: print('EXCLUDED',n,r['id'],'output differs from the reference')
        if r['failed'][n]: print('EXCLUDED',n,r['id'],f"exit status, expected {r['rc']}:",r['failed'][n][:3])
sys.exit(any('error' in r or any(r['failed'].values()) or not all(r['same'].values()) for r in res))
