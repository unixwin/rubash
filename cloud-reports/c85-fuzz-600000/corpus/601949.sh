x=by
trap 'echo "ERR:$?:$x"' ERR
(
  (
    case "$x$1" in
      a*)
        if [[ -n $x ]]; then
          printf '%s ' "86:$x:$v"
          [[ $x = a* ]]
        else
          echo "no:$x"
        fi
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    exit "$?"
  ) &
  wait
  echo "wait:$?"
)
trap - ERR
