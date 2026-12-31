x='a b a'
a=('a b' '' aba)
shopt -s globstar
cat <(cat <(printf '%s:' "$(cat <(printf '%s:' L${x:+${a[@]: 1:2}}R "${a[*]/a/$(((${u:-2} | 4) + 1))}"))" d/**/[!b]*.* ${a[*],,}))
