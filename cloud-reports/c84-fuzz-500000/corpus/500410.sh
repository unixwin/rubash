a=('' 'a*' 'a:a')
p='?'
s=$(printf '<%s>\n' "${a[@]//$p/X}" $((${u:-2} & 3)))
printf '%s\n' "${s//a/_}"
