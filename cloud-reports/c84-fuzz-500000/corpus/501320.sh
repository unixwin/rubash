a=('' 'a*' 'a:a')
s=$(printf '%s\n' L"${w:=d/a' '*}":$# "${a[*],,}")
printf '%s\n' "${s//a/_}"
