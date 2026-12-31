shopt -s nullglob
n=5
b=(${v:-$(((${u:-1} + ${u:-3}) * 2))} d/a*$(($(printf %s $((n & 3))) % 2 + 1)).txt)
printf '%s\n' "${#b[@]}" "${b[@]}"
