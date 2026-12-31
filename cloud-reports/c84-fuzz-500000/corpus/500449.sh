a=('' 'a*' 'a:a')
shopt -s nocaseglob
shopt -s dotglob
p='?'
cat <(printf '[%s]' $(printf '<%s>\n' "${v:-${a[*]/%[ab]/<&>}}" d/a' '*.txt > >(cat)) "${a[$((${#a[1]} * 2))%3]}") <(printf '<%s>\n' "${a[1]: 1:2}" d/${u:-a' '*}.?xt "${a[@]//$p/${n:-Z}}")
