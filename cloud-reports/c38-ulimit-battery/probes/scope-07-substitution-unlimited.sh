v=$(ulimit -q 801 && ulimit -Sq unlimited && ulimit -q)
echo "$?/$v"
ulimit -q
