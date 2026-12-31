set -- 'n++' '++n'
n=7
first=$1 second=$2
trace='first*10+second'
printf '%s %s\n' "$((trace))" "$n"
