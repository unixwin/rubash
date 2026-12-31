ulimit -Sn 309 -q 905 -l 133 && prlimit --nofile --msgqueue --memlock --raw --noheadings -o RESOURCE,SOFT,HARD
