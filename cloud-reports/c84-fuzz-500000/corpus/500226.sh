x='a b a'
set -- A 'ab c' a
n=1
printf '%s\n' "${v:-$((($(printf %s $((${#x} & 3))) | (${u:-1} - 4)) % 3))}" $* "$(((${#x}?n:0) % 3))" > >(cat)
