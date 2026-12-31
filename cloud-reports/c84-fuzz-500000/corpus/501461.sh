x='aba'
r=x
n=1
set -- '' 'a*' 'x y'
cat <(printf '%s:' "$(cat < <(printf '%s:' "${!r}" "$((((n?${#@}:n)?n:${u:-2}) + 1))"))" ${2:-x})
