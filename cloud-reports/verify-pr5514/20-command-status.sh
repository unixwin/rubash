shopt -s extdebug
trap ':' DEBUG
f() { (exit 2); echo command=$?; echo tail; }
f
echo f=$?
