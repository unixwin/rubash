x='a:b:c'
shopt -s dotglob
a=(ba aaa 'x y')
n=1
b=("$(((${u:-4} * ${#x}) + 1))" d/${u:-z?} "${a[$(($((n * 2)) & 3))%3]}")
printf '%s\n' "${#b[@]}" "${b[@]}"
