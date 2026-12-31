shopt -s nullglob
x='Az ab'
b=(d/[ab]$(((${#x}?4:${u:-2}) % 2 + 1)) ${x/#?/})
printf '%s\n' "${#b[@]}" "${b[@]}"
