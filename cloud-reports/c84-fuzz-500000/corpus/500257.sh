x='a  B'
set -- A 'ab c' a
a=(ba aaa 'x y')
cat <(printf '%s:' "$(cat <(printf '%s\n' "$((2 & 3))" "${x//a/}" "${#@}"))" ${a[@]/a/X}) <(printf '<%s>\n' ${a[@]/%[ab]/$((${u:-$((${u:-5} * 2))} * 2))} "${a[@]}" "${a[@]/#?/${n:-Z}}")
