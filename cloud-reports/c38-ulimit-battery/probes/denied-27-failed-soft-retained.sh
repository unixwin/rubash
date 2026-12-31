ulimit -n 314
ulimit -Sn 315
s=$?
ulimit -Sn
ulimit -Hn
exit "$s"
