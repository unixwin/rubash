x=ab
case "$x" in
  a*|b*)
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    set -o pipefail
    {
      (( n+=1 ))
      printf '%s\n' "32:$?:$x"
      (( n % 2 ))
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
