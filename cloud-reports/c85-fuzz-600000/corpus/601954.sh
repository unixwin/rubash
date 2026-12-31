x=ab
for ((i=1;i<=3;i++)); do
  for j in a b; do
    x+=a
    case "$x$1" in
      [ab]*)
        [[ $x = a* ]] && {
          set -T
          trap 'echo "DEBUG:$?:$x"' DEBUG
          printf '%s\0' "96:$x:$1:$#" >&2
          (( n % 2 ))
          trap - DEBUG
        } || echo "fallback:$?"
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    if (( i == 2 )); then continue 2; fi
  done
done
exit "$?"
