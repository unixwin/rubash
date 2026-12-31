x='abBA'
a=(ba aaa 'x y')
shopt -s nullglob
cat <(printf '%s\n' $(printf '[%s]' ${x^^[ab]} "${a[*],,}" > >(cat)) "${x/%a/${n:-Z}}" d/${u:-a*}.*)
