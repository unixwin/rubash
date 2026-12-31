shopt -s dotglob
g='z*'
a=('a b' '' aba)
n=4
printf '[%s]' d/*/$(printf %s "$g").txt ${a[*]: 1:$(((${u:-4} < n) * 2))} > >(cat)
