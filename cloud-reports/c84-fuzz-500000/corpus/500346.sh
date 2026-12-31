x='a:b:c'
set -- 'a b' '' ba
shopt -s globstar
n=2
b=(L${x: $((${u:-$((${#@}))} % 3)):$((1 + 1))}R d/**/${u:-z?}.?xt)
(( ${#b[@]} > $((n * 2)) ))
