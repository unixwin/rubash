x=''
set -- a bb aba
a=('' 'a*' 'a:a')
p='*a'
shopt -s dotglob
printf '<%s>\n' "${x:-${v:-$(((2 & ${#@}) + 1))}}" ${a[@]#$p} d/?$((${u:-4} % 2 + 1))* > >(cat)
