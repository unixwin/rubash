g='a?'
x='a:b:c'
shopt -s dotglob
n=4
shopt -s nullglob
cat < <(printf '[%s]' "$(printf '%s:' d/$(printf %s "$g").txt "${x/[ab]/}" > >(cat))" d/?$(((n & n) % 2 + 1)) d/?[12]*)
