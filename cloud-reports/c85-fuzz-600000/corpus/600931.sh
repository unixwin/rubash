x=ab
set -E
trap 'echo "ERR:$?:$x"' ERR
(
  (
    if [[ -n $x ]]; then
      {
        case "$x$1" in
          a*|b*)
            v=$(
              (( n+=1 ))
              printf '%s ' "5:$x:$1:$#"
              echo "err:$x" >&2
            )
            echo "sub:$?:$v"
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } >out 2>&1
      echo "fd:$?"
      cat out
    else
      echo "no:$x"
    fi
    exit 0
  ) &
  wait "$!"
  echo "wait:$?"
)
trap - ERR
exit "$?"
