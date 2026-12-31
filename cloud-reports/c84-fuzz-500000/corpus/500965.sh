g='*'
n=4
set -- d/$g d/[ab]$((n % 2 + 1)).*
printf '%s\n' "$#" "$@"
