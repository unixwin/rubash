shopt -s globstar
g='?'
x='abBA'
cat < <(printf '%s\n' d/**/$(printf %s "$g").txt ${x/a/})
