x='aba'
r=x
a=(A 'b c' a)
set -- "${!r}" "${x/[ab]/<&>}" ${a[*]%*a} $((${#x} - $(printf %s $((0 + 1)))))
printf '%s\n' "$#" "$@"
