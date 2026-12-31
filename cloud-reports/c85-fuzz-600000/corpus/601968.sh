x=by
(
  (
    case "$x$i" in
      a*|b*)
        for i in 1 2 3; do
          if [[ $x = b* ]]; then continue; fi
          trap 'echo "EXIT:$?:$x" >&2' EXIT
          (( n+=1 ))
          printf '%s\n' "47:$x:$i:$j"
          echo "err:$x" >&2
          :
        done
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  ) &
  wait
  echo "wait:$?"
)
exit "$?"
