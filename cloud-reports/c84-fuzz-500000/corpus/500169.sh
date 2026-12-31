x='Az ab'
set -- a bb aba
n=2
s=$(printf '<%s>\n' pre"${x: 1:$(((${u:-4} + 2) + 1))}"R "${@: -2}" "$((((${#x}?${u:-1}:n) == (n & ${u:-4})) * 2))")
printf '%s\n' "${s//a/_}"
