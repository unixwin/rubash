a=(A 'b c' a)
set -- A 'ab c' a
cat < <(printf '%s\n' $(cat <(printf '[%s]' "${a[@],,}" d/*/${u:-z?})) ${a[@]: $(($(printf %s $((${u:-4} & 3))) * 2)):1} ${@//a/B})
