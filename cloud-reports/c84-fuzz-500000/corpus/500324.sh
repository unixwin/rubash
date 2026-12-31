shopt -s nullglob
n=1
a=(A 'b c' a)
printf '<%s>\n' pre"$(cat <(printf '%s\n' d/z?.?xt $((n + 1))))"_ d/[!b]*.txt "${a[$((${u:-$((${u:-3} % 3))} * 2))%3]}"
