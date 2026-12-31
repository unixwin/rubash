x=a
(
  set -m
  (
    [[ -n $x ]] && {
      set -T
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      case "$x$i" in
        a*|b*)
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              (( n+=1 ))
              printf '%s ' "25:$x"
              :
              return 3
            }
            inner b
            echo "fn:$?:$x"
          }
          outer ab "$x"
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      trap - RETURN
    } || echo "fallback:$?"
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
