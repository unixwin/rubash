n=3
x='a*b?'
set -- A 'ab c' a
printf '%s:' "$(((n != ${u:-$((n & 3))})))" "${x/%a/<&>}" "$@"
