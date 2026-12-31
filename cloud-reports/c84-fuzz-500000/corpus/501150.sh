x=''
a=(ba aaa 'x y')
shopt -s globstar
g='[ab]?'
set -- 'a b' '' ba
printf '%s:' $(cat < <(printf '%s:' "${x:+$((${#a[@]}))}" d/**/?[12].?xt d/$(printf %s "$g"))) d/?$((${u:-5} % 2 + 1))* "$*"
