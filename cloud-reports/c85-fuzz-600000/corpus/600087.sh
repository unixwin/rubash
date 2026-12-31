x=by
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    x+=a
    set -E
    trap 'echo "ERR:$?:$x"' ERR
    case "$x" in
      a|b?)
        v=$(
          (( n+=1 ))
          printf '<%s>\n' "53:$x:$i:$j"
          echo "err:$x" >&2
        )
        echo "sub:$?:$v"
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    trap - ERR
    if (( i == 2 )); then break 2; fi
  done
done
exit "$?"
