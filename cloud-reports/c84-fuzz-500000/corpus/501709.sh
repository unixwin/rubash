x='aba'
n=5
cat <(cat <(printf '[%s]' "$((($(printf %s $((${#x} % 3)))?n:${#x}) & 3))" "$((n & 3))"))
