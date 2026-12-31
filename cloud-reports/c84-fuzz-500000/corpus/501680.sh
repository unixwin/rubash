a=('' 'a*' 'a:a')
g='a?'
printf '<%s>\n' ${a[$(($(printf %s $((${#a[@]} & 3)))))%3]} d/$(printf %s "$g").* d/*/${u:-?[12]}.txt
