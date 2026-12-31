x='a:b:c'
p='?b*'
r=x
a=('' 'a*' 'a:a')
set -- a bb aba
cat <(printf '%s\n' pre${x//$p/}R ${!r} "${a[@]/[ab]/X}" $((${#@} - 5))) <(printf '[%s]' "${a[$((2 + 1))%3]}" "${a[@]: -1:1}" "${x^^}")
