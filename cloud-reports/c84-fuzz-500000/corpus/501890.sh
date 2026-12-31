g='z*'
x='a  B'
cat <(cat <(printf '[%s]' d/$(printf %s "$g") "${x^^}"))
