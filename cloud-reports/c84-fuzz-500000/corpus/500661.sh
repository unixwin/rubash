a=(A 'b c' a)
p='a?'
cat <(printf '[%s]' "$((($(printf %s $((${u:-1}))) | 1) * 2))" d/*/${u:-[!b]*}.txt "${a[@]##$p}")
