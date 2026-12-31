x='aba'
n=2
set -- a bb aba
printf '%s:' "${x: $(($(printf %s $((n & 3))) % 3)):$((${u:-$((${#x} + 1))}))}" "$*" "$((4))"
