x='a/a.b'
n=2
set -- 'a b' '' ba
cat <(printf '%s:' "${x/#[ab]/$(((n > 1)))}" ${x%a*} "${#@}")
