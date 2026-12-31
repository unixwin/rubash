# Observe export state across a subshell boundary
typeset -x stem=trunk
( declare +x stem; /usr/bin/printenv stem; echo "child=$?" )
/usr/bin/printenv stem
