shopt -s dotglob
a=(A 'b c' a)
set -- 'a b' '' ba
printf '[%s]' d/*/${u:-a' '*}.txt "${a[@]/%[ab]/}" $((${#@} - ${#@}))
