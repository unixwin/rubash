shopt -s globstar
g='[!x]*'
a=(A 'b c' a)
x='aba'
p='*a'
set -- "$(printf '%s:' "${u-d/**/$g*}" ${a[@]/%[ab]/$(((0 > ${u:-3}) & 3))} "${x/#$p/${n:-Z}}")" "${x@Q}"
printf '%s\n' "$#" "$@"
