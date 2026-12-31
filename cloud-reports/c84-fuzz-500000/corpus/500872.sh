x='a:b:c'
set -- A 'ab c' a
n=1
printf '%s\n' "${x//[ab]/$((2 % 3))}" "${2:-x}" "$((($(printf %s $((${u:-2} * 2))) | $((n % 3))) & 3))"
