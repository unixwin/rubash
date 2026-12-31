# Export embedded newline and equals bytes without quoting changes
declare -x message=$'x=y\nz=  '
/usr/bin/printenv message
