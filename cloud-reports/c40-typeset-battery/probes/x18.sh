# Export a local variable above an unexported global
season=fall
f() { declare -x season=spring; /usr/bin/printenv season; }
f
echo "$season"
/usr/bin/printenv season
