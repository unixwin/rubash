a=(A 'b c' a)
shopt -s dotglob
set -- 'a b' '' ba
cat < <(printf '[%s]' "${a[1]/#a/${n:-Z}}" d/.*.?xt "${@: -2}" $((${#a[0]} + 0)))
