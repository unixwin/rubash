x=by
if (( $# == 0 )); then
  set -T
  trap 'echo "RETURN:$?:$x" >&2' RETURN
  case "$x" in
    [ab]*)
      i=0
      while (( i < 3 )); do
        (( ++i ))
        for j in a b; do
          if [[ $x = b* ]]; then continue 2; fi
          {
            read -r v
            x+=z
            printf '%s ' "53:$?:$x"
            false
          } &>out <<<"in-$x"
          echo "fd:$?"
          cat out
          echo "iter:$?:$i"
        done
      done
    ;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
  trap - RETURN
else
  echo "no:$x"
fi
exit "$?"
