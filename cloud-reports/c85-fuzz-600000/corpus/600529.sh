x=a
(
  (
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      :
      case "$x$i" in
        a*)
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              (( n+=1 ))
              printf '<%s>\n' "69:$x:$1:$#"
              echo "err:$x" >&2
            }
            ! inner b
            echo "fn:$?:$x"
          }
          outer a b
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      if (( i == 2 )); then break; fi
    done
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
exit "$?"
