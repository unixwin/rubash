old=$(ulimit -Sn)
ulimit -Sn 149 && ulimit -n
ulimit -Sn "$old" && ulimit -Sn
