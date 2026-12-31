shopt -s globstar
set -- A 'ab c' a
shopt -s nullglob
g='a*'
b=("${v:-${u-d/**/[!b]*.txt}}" $@ d/*/$(printf %s "$g").?xt)
printf '%s\n' "${#b[@]}" "${b[@]}"
