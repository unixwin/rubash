shopt -s globstar
x='a  B'
r=x
set -- A 'ab c' a
printf '[%s]' d/**/** ${!r} $((${#@} - 4))
