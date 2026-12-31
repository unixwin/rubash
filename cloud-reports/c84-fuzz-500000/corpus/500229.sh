a=('' 'a*' 'a:a')
x='a b a'
set -- 'a b' '' ba
for i in "$(cat <(printf '%s\n' "${a[@]/#?/<&>}" "${x/[ab]/<&>}" "${a[@]: -1:$((${u:-5} % 3))}"))" "${a[@]/?/}" "$@"; do printf '<%s>\n' "$i"; done
