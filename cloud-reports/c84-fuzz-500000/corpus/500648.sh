set -- A 'ab c' a
n=3
cat <(printf '%s:' "$((($(printf %s $((0 % 3)))?${#@}:n)))" "${@//a/B}")
