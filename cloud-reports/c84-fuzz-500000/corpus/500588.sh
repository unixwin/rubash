set -- '' 'a*' 'x y'
n=3
x='a  B'
a=(ba aaa 'x y')
cat <(printf '%s\n' "$(cat < <(printf '[%s]' ${@:1:2} "$(((n - $(printf %s $((${#x} & 3)))) + 1))" d/a*.?xt))" "${a[1]: -1:2}")
