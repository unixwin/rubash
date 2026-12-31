a=('a b' '' aba)
p='a'
x='Az ab'
set -- a bb aba
for i in "$(cat <(printf '<%s>\n' ${a[@]/$p/X} ${x/#$p/${n:-Z}}))" ${@:1:2}; do printf '<%s>\n' "$i"; done
