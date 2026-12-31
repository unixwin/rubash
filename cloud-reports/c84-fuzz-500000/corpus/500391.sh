a=(A 'b c' a)
cat <(cat <(printf '[%s]' ${#a[@]} "$((${u:-4} & 3))"))
