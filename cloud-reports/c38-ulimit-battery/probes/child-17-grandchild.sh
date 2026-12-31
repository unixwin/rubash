ulimit -Sn 202 && sh -c 'ulimit -n 109 && prlimit --nofile --raw --noheadings -o SOFT,HARD'
ulimit -Sn
