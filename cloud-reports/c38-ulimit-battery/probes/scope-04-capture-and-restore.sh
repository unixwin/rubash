ulimit -Sc 1
v=$(ulimit -Sc 11; ulimit -Sc)
echo "$v"
ulimit -Sc
