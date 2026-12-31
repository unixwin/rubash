x='aba'
a=(A 'b c' a)
set -- A 'ab c' a
r=x
cat <(printf '%s:' "${x/[ab]/}" "${a[@]/[ab]/}" $((${#@} + ${u:-1}))) <(printf '%s:' "${!r}" "${a[$(($(printf %s $((3 * 2))) * 2))%3]}")
