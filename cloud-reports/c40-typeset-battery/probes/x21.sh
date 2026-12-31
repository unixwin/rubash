# Override an exported value for one external command
declare -x tag=lasting
tag=temp /usr/bin/printenv tag
/usr/bin/printenv tag
