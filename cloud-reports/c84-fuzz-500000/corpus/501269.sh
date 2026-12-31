shopt -s globstar
set -- A 'ab c' a
n=1
b=(d/**/?$(((${#@}?${u:-4}:5) % 2 + 1)).* "$((n * 2))")
printf '%s\n' "${#b[@]}" "${b[@]}"
