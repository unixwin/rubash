a=(ba aaa 'x y')
x='a*b?'
p='a?'
shopt -s nocaseglob
for i in "$(cat <(printf '<%s>\n' "${a[1]##a*}" "${x/$p/${n:-Z}}"))" d/${u:-?[12]}.txt; do printf '<%s>\n' "$i"; done
