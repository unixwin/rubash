v=hi; set -x; : "a$v"; x="b$v"; eval "o=v$v"; set +x
trap "echo D" DEBUG; : "a$v"; x="b$v"; trap - DEBUG; trap "echo E" ERR; false "c$v"; echo "$x"; trap - ERR
f() { echo "$1:$v"; }; v=2 f "a$v"; echo "v=$v"
eval "echo >"; echo rc=$?
set -u; (echo "x$nope$v"); echo $?
