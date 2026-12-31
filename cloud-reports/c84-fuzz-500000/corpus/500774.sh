set -- 'a b' '' ba
shopt -s globstar
g='z*'
n=2
b=(d/[!b]*.* "${#@}" d/**/$(printf %s "$g").*)
(( ${#b[@]} > $((($(printf %s $((n))) != (n - ${u:-4})) + 1)) ))
