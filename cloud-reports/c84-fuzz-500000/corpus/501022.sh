a=(ba aaa 'x y')
x='a b a'
shopt -s nocaseglob
g='[!x]*'
cat <(cat <(printf '<%s>\n' L"${a[$(((${#x} ^ 2) + 1))%3]}"R d/$(printf %s "$g").?xt))
