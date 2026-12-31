a=('' 'a*' 'a:a')
x='a/a.b'
n=4
shopt -s nullglob
cat <(printf '[%s]' L"$(printf '[%s]' a"${a[$(($((${u:-3} % 3)) % 3))%3]}"_ "$((((${#x} + n) == n) + 1))" > >(cat))"_ ${a[$(($(printf %s $((n & 3))) * 2))%3]} d/${u:-.*}*)
