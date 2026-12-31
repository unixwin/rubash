g='a*'
x='aba'
shopt -s globstar
cat <(printf '%s:' d/$(printf %s "$g") "$((${#x} * 2))" d/**/a*$((4 % 2 + 1)).txt)
