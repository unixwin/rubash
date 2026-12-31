a=('' 'a*' 'a:a')
n=1
shopt -s globstar
cat <(cat <(printf '%s:' Ld/*/${u:-a' '*}.*_ ${a[$((${u:-$((n + 1))} * 2))%3]} d/**/[ab]$((n % 2 + 1))))
