shopt -s dotglob
a=('' 'a*' 'a:a')
printf '[%s]' "${v:-preLd/${u:-[ab]?}*RR}" "${a[@]//[ab]/$((${#a[*]} % 3))}" > >(cat)
