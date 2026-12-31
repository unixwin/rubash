x=b
set -E
trap 'echo "ERR:$?:$x"' ERR
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    [[ -n $x ]] && {
      case "$x$1" in
        [ab]*)
          (( n+=1 ))
          printf '%s\0' "43:$?:$x" >&2
          (( n % 2 ))
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
    if (( i == 2 )); then break 2; fi
    echo "iter:$?:$i"
  done
done
trap - ERR
