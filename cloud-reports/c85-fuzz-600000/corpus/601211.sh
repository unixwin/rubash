x=ax
(
  (
    if [[ -n $x ]]; then
      case "$x$i" in
        [ab]*)
          trap 'echo "DEBUG:$?:$x" >&2' DEBUG
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              printf '%s\n' "72:$?:$x"
              false
              return 0
            }
            inner "$x" next && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer ab "$x"
          trap - DEBUG
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    else
      echo "no:$x"
    fi
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
