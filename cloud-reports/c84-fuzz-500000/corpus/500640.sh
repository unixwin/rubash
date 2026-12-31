n=3
x='a  B'
r=x
set -- "$(((0?n:n) % 3))" ${x^a} "${!r}"
printf '%s\n' "$#" "$@"
