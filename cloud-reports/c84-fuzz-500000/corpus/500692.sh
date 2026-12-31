x='a:b:c'
shopt -s globstar
n=1
a=(A 'b c' a)
shopt -s nocaseglob
g='a?'
cat <(printf '<%s>\n' L"${x:+d/**/*.txt}":$# "$(((0 < $((n + 1))) % 3))" "${#a[*]}") <(printf '<%s>\n' d/$(printf %s "$g").txt ${a[$(((n < 3) + 1))%3]} $((3 & 3)))
