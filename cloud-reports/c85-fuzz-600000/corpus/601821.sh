x=b
(
  (
    i=0
    while (( i < 2 )); do
      (( ++i ))
      case "$x$i" in
        a|b?)
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              if (( $# == 0 )); then
                printf '%s\n' "85:$x:$i:$j" >&2
                false
              else
                echo "no:$x"
              fi
              return 3
            }
            inner "$@" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer ab "$x"
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      if (( i == 2 )); then continue; fi
      echo "iter:$?:$i"
    done
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
exit "$?"
