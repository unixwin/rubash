x='a  B'
r=x
shopt -s globstar
b=("${!r}" d/**/a*.* $((4 + 1)))
(( ${#b[@]} > $((5)) ))
