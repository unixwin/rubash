x='a:b:c'
n=2
set -- A 'ab c' a
printf '%s\n' "${x:+$(((n < $(printf %s $((n + 1)))) * 2))}" $* "${x^^[ab]}"
