x='a:b:c'
s=$(printf '%s\n' ad/*/z?:$# ${x/[ab]/${n:-Z}} $((5 % 3)))
printf '%s\n' "${s//a/_}"
