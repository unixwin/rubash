shopt -s lastpipe
echo 217 | { read n; ulimit -Sn "$n"; }
ulimit -n
