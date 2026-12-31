set -- 'a b' '' ba
shopt -s dotglob
s=$(printf '%s:' $((($((${#@})) == $((5 & 3))) + 1)) d/z?.*)
printf '%s\n' "${s//a/_}"
