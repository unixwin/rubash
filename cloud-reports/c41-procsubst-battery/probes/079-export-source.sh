export src=<(printf ice)
/usr/bin/printenv src
test -p "$src"
