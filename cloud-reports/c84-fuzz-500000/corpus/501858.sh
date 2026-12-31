g='[ab]?'
cat <(printf '%s:' d/$(printf %s "$g") "$(((${u:-5} ^ $(printf %s $((${u:-5} + 1)))) & 3))")
