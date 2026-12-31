a=('' 'a*' 'a:a')
n=2
x='abBA'
cat <(printf '%s:' "${a[*]//a/$(((${u:-4} < n) % 3))}" ${x#[aA]?})
