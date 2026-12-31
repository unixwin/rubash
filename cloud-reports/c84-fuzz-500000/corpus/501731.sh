n=4
a=(A 'b c' a)
shopt -s nullglob
x=''
cat <(printf '%s\n' "$(printf '%s:' "$((${u:-$(($(printf %s $((0 % 3))) * 2))}))" "$(((${u:-1} | n) + 1))")" ${a[1]/%[ab]/<&>} d/**) <(printf '%s\n' ${a[$((n))%3]} $((${#x} * 2)) ${a[$(((${u:-5} == 1)))%3]})
