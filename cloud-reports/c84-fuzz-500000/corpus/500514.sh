shopt -s globstar
shopt -s dotglob
g='a?'
a=('' 'a*' 'a:a')
n=1
b=("$(cat <(printf '[%s]' "${v:-d/**/${u:-[ab]?}.*}" d/$g.txt))" d/$g.* ${a[$((${#a[0]}))%3]})
(( ${#b[@]} > $(((n < (n ^ n)) * 2)) ))
