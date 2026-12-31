set -- 'a b' '' ba
shopt -s globstar
g='*'
n=4
printf '[%s]' ${@:1:2} d/**/$g.* "$((n + 1))"
