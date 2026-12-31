a=('' 'a*' 'a:a')
x='a:b:c'
n=2
for i in d/${u:-*} ${a[$(((1?${#x}:n) & 3))%3]} $(($(printf %s $((${u:-4} + 1))) & 3)); do printf '<%s>\n' "$i"; done
