# Inspect keys formed from quoted positional parameters
set -- fig ripe pear green
typeset -A labels=("$@")
declare -p labels
