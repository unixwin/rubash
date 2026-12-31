n=1
x='aba'
shopt -s dotglob
printf '%s:' ${v:-$(printf '%s:' $((${u:-$(((n != n) + 1))} + 1)) ${x: 1:$(((n * 0)))})} d/[ab]$((${u:-$((${u:-5} + 1))} % 2 + 1)).txt "${x/%[ab]/<&>}"
