g='?'
x='abBA'
n=2
shopt -s nullglob
printf '%s:' ${v:-$(cat <(printf '%s\n' d/*/$(printf %s "$g").txt "${x: $((${u:-2} & 3)):$((n + 1))}" "$((($((${u:-1} % 3)) * $(printf %s $((5 % 3)))) & 3))"))} d/*/?[12].txt d/*/a' '*.txt >&2
