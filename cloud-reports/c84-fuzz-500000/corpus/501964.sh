set -- 'a b' '' ba
x='abBA'
shopt -s nullglob
set -- "${w:=L"${@: -2}"_}" ${x##[aA]?} d/[ab]$(((${#@} == ${u:-3}) % 2 + 1))
printf '%s\n' "$#" "$@"
